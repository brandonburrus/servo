use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::Notify;

use super::*;
use crate::protocol::GrantDecision;
use crate::testing::FakeSession;

/// One that says what it was asked, and waits for `go` when it is told to.
#[derive(Default)]
struct Screen {
    waits: bool,
    go: Notify,
    started: Notify,
    run: AtomicU64,
    cancelled: AtomicU64,
}

#[async_trait]
impl BrowserSurface for Screen {
    async fn run(&self, run: RunBrowser) -> Result<BrowserDone> {
        self.run.store(run.run, Ordering::SeqCst);
        self.started.notify_one();
        if self.waits {
            self.go.notified().await;
        }
        Ok(BrowserDone::new(0, run.args.join(" "), run.cwd))
    }

    fn cancel(&self, run: u64) {
        self.cancelled.store(run, Ordering::SeqCst);
    }
}

fn session() -> Arc<dyn SessionOps> {
    Arc::new(FakeSession::new(|_| {
        unreachable!("nothing asks for a snapshot")
    }))
}

async fn open(link: &BrowserLink, cancel: &CancellationToken) -> Result<BrowserDone> {
    let args = vec!["open".to_owned()];
    link.run(session(), None, args, "/work", cancel.clone())
        .await
}

#[tokio::test]
async fn the_last_browser_to_come_is_used_until_it_goes() {
    let link = BrowserLink::offered();
    let cancel = CancellationToken::new();
    let error = open(&link, &cancel).await.expect_err("there is none yet");
    assert!(error.to_string().contains("not running"), "{error}");

    let (first, second) = (Arc::new(Screen::default()), Arc::new(Screen::default()));
    let first_held = link.attach(first.clone());
    let held = link.attach(second.clone());
    let done = open(&link, &cancel).await.expect("it runs");
    assert_eq!(done, BrowserDone::new(0, "open", "/work"));
    assert_eq!(first.run.load(Ordering::SeqCst), 0);

    drop(held);
    assert!(link.is_offered(), "the other one is still there");
    open(&link, &cancel).await.expect("it runs");
    assert_ne!(first.run.load(Ordering::SeqCst), 0);
    assert_eq!(first.cancelled.load(Ordering::SeqCst), 0, "it was over");
    drop(first_held);
    assert!(!link.is_offered(), "gone with the last");
}

#[tokio::test]
async fn a_command_that_is_stopped_is_cancelled_in_the_browser() {
    let link = BrowserLink::default();
    let screen = Arc::new(Screen {
        waits: true,
        ..Screen::default()
    });
    assert!(!link.is_offered());
    let _held = link.attach(screen.clone());
    assert!(link.is_offered());
    let cancel = CancellationToken::new();
    let (done, ()) = tokio::join!(open(&link, &cancel), async {
        screen.started.notified().await;
        cancel.cancel();
    });
    assert!(done.is_err());
    let run = screen.run.load(Ordering::SeqCst);
    assert_eq!(screen.cancelled.load(Ordering::SeqCst), run);
}

#[tokio::test]
async fn only_the_browser_that_runs_a_command_can_ask_for_it() {
    let link = BrowserLink::offered();
    let other = link.attach(Arc::new(Screen::default()));
    let screen = Arc::new(Screen {
        waits: true,
        ..Screen::default()
    });
    let held = link.attach(screen.clone());
    let cancel = CancellationToken::new();
    let wants = GrantRequest::site("example.com", "https://example.com/");
    let (done, ()) = tokio::join!(open(&link, &cancel), async {
        screen.started.notified().await;
        let run = screen.run.load(Ordering::SeqCst);
        let not_its = other.ask(run, wants.clone()).await;
        assert!(not_its.unwrap_err().to_string().contains("not at work"));
        // It reaches the session, which here has nobody to ask.
        let asked = held.ask(run, wants.clone()).await.expect_err("no owner");
        assert!(asked.to_string().contains("cannot use a browser"));
        screen.go.notify_one();
    });
    done.expect("it runs");
    let run = screen.run.load(Ordering::SeqCst);
    let over = held.ask(run, wants).await.expect_err("it is over");
    assert!(over.to_string().contains("not at work"), "{over}");
}

#[test]
fn another_process_is_told_only_that_one_is_offered() {
    let told = serde_json::to_string(&BrowserLink::offered()).expect("it serializes");
    assert_eq!(told, "true");
    let heard: BrowserLink = serde_json::from_str(&told).expect("it reads");
    assert!(heard.is_offered());
    assert_eq!(format!("{heard:?}"), "BrowserLink(true)");
}

#[test]
fn what_is_asked_each_time_has_no_lasting_answer() {
    let site = GrantRequest::site("a.example", "https://a.example/");
    let script = GrantRequest::script("a.example", "alert(1)");
    let upload = GrantRequest::upload("a.example", vec!["/a".to_owned(), "/b".to_owned()]);
    assert_eq!(site.choices().len(), 4);
    for each in [&script, &upload] {
        assert_eq!(each.choices(), [GrantDecision::Deny, GrantDecision::Once]);
    }
    assert_eq!(site.question(), "Open a.example in the browser?");
    assert_eq!(
        script.question(),
        "Run this script in the page of a.example?"
    );
    assert_eq!(upload.question(), "Give these files to a.example?");
    assert_eq!(upload.detail().as_deref(), Some("/a, /b"));
    assert_eq!(site.wanted(), "opening a.example");
    assert_eq!(script.wanted(), "running a script on a.example");
    assert_eq!(upload.wanted(), "giving files to a.example");
    let hidden = script.redacted(|text| text.replace("alert", "***"));
    assert_eq!(hidden.detail().as_deref(), Some("***(1)"));
    let hidden = upload.redacted(|text| text.replace('/', "~"));
    assert_eq!(hidden.detail().as_deref(), Some("~a, ~b"));
}

#[tokio::test(start_paused = true)]
async fn an_app_that_runs_is_waited_for_by_a_session_that_had_one() {
    let link = BrowserLink::default();
    let runs = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let lent = Arc::clone(&runs);
    link.lent_by(move || lent.load(Ordering::SeqCst));
    let cancel = CancellationToken::new();
    assert!(!link.is_offered(), "no app ever had this one");
    let error = open(&link, &cancel).await.expect_err("nothing to wait for");
    assert!(error.to_string().contains("not running"), "{error}");

    let first = link.attach(Arc::new(Screen::default()));
    drop(first);
    assert!(link.is_offered() && !link.is_wanted());
    let (waits, comes) = tokio::join!(open(&link, &cancel), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(link.is_wanted());
        link.attach(Arc::new(Screen::default()))
    });
    assert_eq!(waits.expect("it runs").stdout, "open");
    assert!(!link.is_wanted());
    drop(comes);

    let error = open(&link, &cancel).await.expect_err("nobody opens it");
    assert!(error.to_string().contains("did not open"), "{error}");
    let (stopped, ()) = tokio::join!(open(&link, &cancel), async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        cancel.cancel();
    });
    assert!(
        stopped
            .expect_err("stopped")
            .to_string()
            .contains("stopped")
    );
    assert!(!link.is_wanted());

    runs.store(false, Ordering::SeqCst);
    assert!(!link.is_offered(), "it is gone with the app");
}

#[test]
fn a_session_of_an_app_has_it_before_it_was_open_there() {
    let link = BrowserLink::default();
    link.lent_by(|| true);
    assert!(!link.is_offered());
    link.is_apps();
    assert!(link.is_offered());
}
