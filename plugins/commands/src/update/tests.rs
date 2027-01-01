use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_plugin_sdk::testing::{FakeManager, FakeSession};
use servo_agent_plugin_sdk::{
    AutoUpdates, Event, PickItem, SessionSnapshot, SwitchTo, Switched, Transcript,
};

use super::*;

fn fold(events: Vec<Event>) -> SessionSnapshot {
    Transcript::from_events(events).into_snapshot()
}

/// A host that says what it was asked.
struct Host {
    check: UpdateCheck,
    auto: AutoUpdates,
    fails: bool,
    asked: Mutex<Vec<String>>,
}

impl Host {
    fn with(check: UpdateCheck, auto: AutoUpdates) -> Self {
        Self {
            check,
            auto,
            fails: false,
            asked: Mutex::default(),
        }
    }

    fn asked(&self, what: String) -> Result<()> {
        self.asked.lock().expect("a record").push(what);
        match self.fails {
            true => Err(Error::Other("GitHub answered 502".to_owned())),
            false => Ok(()),
        }
    }
}

#[async_trait]
impl UpdateAdmin for Host {
    async fn check(&self) -> Result<UpdateCheck> {
        Ok(self.check.clone())
    }

    async fn install(&self, version: &str) -> Result<()> {
        self.asked(format!("install {version}"))
    }

    async fn auto(&self) -> Result<AutoUpdates> {
        Ok(self.auto.clone())
    }

    async fn set_auto(&self, on: bool) -> Result<()> {
        self.asked(format!("auto {on}"))
    }
}

struct Surface {
    host: Option<Arc<Host>>,
    said: Mutex<Vec<String>>,
    done: AtomicBool,
}

impl Surface {
    fn of(host: Host) -> Self {
        Self {
            host: Some(Arc::new(host)),
            said: Mutex::default(),
            done: AtomicBool::new(false),
        }
    }

    async fn run(&self, args: &str) -> Result<()> {
        let session = Arc::new(FakeSession::new(fold));
        Update.run(args, self, session).await
    }

    fn asked(&self) -> Vec<String> {
        let host = self.host.as_ref().expect("a host");
        host.asked.lock().expect("a record").clone()
    }

    fn said(&self) -> Vec<String> {
        self.said.lock().expect("a record").clone()
    }

    fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        let mut said = self.said.lock().expect("a record");
        said.push(markdown.to_owned());
    }

    fn warn(&self, warning: &Warning) {
        self.print(&format!("Warning: {} | {}", warning.message, warning.hint));
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn servo_agent_plugin_sdk::Sessions> {
        Arc::new(FakeManager::new(fold))
    }

    fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        Some(self.host.clone()?)
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("nothing here opens a session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

fn newer() -> UpdateCheck {
    UpdateCheck::Newer {
        current: "0.21.0".to_owned(),
        latest: "0.22.0".to_owned(),
    }
}

#[tokio::test]
async fn an_update_installs_what_the_check_found() {
    let surface = Surface::of(Host::with(newer(), AutoUpdates::new(false)));
    surface.run("").await.expect("an update");
    assert_eq!(surface.asked(), ["install 0.22.0"]);
    assert_eq!(
        surface.said().last().map(String::as_str),
        Some("Updated Servo 0.21.0 to 0.22.0. Start servo again to use it")
    );
    assert!(surface.is_done());
}

#[tokio::test]
async fn an_update_that_fails_says_so_and_is_not_done() {
    let mut host = Host::with(newer(), AutoUpdates::new(false));
    host.fails = true;
    let surface = Surface::of(host);
    let error = surface.run("").await.expect_err("it failed");
    assert!(error.to_string().contains("502"));
    assert!(!surface.is_done());
}

#[tokio::test]
async fn nothing_is_installed_when_there_is_nothing_to_install() {
    let why = "Servo 0.21.0 is the newest version";
    let check = UpdateCheck::Current(why.to_owned());
    let surface = Surface::of(Host::with(check, AutoUpdates::new(false)));
    surface.run("").await.expect("an answer");
    assert_eq!(surface.said().last().map(String::as_str), Some(why));
    assert!(surface.asked().is_empty() && surface.is_done());

    let how = "Update with cargo install servo-agent --locked";
    let check = UpdateCheck::ByHand(how.to_owned());
    let surface = Surface::of(Host::with(check, AutoUpdates::new(false)));
    surface.run("").await.expect("an answer");
    assert_eq!(surface.said().last().map(String::as_str), Some(how));
    assert!(surface.asked().is_empty() && !surface.is_done());
}

#[tokio::test]
async fn automatic_updates_are_shown_and_switched() {
    for (on, args, asked, said) in [
        (false, "auto", None, "are off. Turn them on"),
        (true, "auto", None, "are on. Turn them off"),
        (false, "auto on", Some("auto true"), "are on. Servo looks"),
        (true, " auto  off ", Some("auto false"), "are off. Install"),
    ] {
        let surface = Surface::of(Host::with(newer(), AutoUpdates::new(on)));
        surface.run(args).await.expect("an answer");
        assert_eq!(surface.asked(), asked.into_iter().collect::<Vec<_>>());
        assert!(surface.said()[0].contains(said), "{:?}", surface.said());
        assert!(surface.is_done());
    }
}

#[tokio::test]
async fn what_cannot_update_itself_is_not_told_to() {
    let cannot = Warning::new("Servo was installed with cargo", "use cargo");
    let auto = || AutoUpdates::new(true).with_cannot(Some(cannot.clone()));
    for args in ["auto", "auto on"] {
        let surface = Surface::of(Host::with(newer(), auto()));
        surface.run(args).await.expect("an answer");
        assert_eq!(
            surface.said(),
            ["Warning: Servo was installed with cargo | use cargo"]
        );
        assert!(surface.asked().is_empty() && !surface.is_done());
    }
    let surface = Surface::of(Host::with(newer(), auto()));
    surface.run("auto off").await.expect("an answer");
    assert_eq!(surface.asked(), ["auto false"]);
}

#[tokio::test]
async fn anything_else_names_what_it_takes() {
    for args in ["now", "auto maybe", "auto on now"] {
        let surface = Surface::of(Host::with(newer(), AutoUpdates::new(false)));
        surface.run(args).await.expect("a refusal");
        assert!(surface.said()[0].contains(&format!("does not take {args} | use /update")));
        assert!(surface.asked().is_empty() && !surface.is_done());
    }
    let mut surface = Surface::of(Host::with(newer(), AutoUpdates::new(false)));
    surface.host = None;
    assert!(surface.run("").await.is_err());
}

#[tokio::test]
async fn completion_offers_auto_and_what_follows_it() {
    let surface = Surface::of(Host::with(newer(), AutoUpdates::new(false)));
    let offered = async |args: &str| -> Vec<String> {
        let session = Arc::new(FakeSession::new(fold));
        let offered = Update.completions(args, &surface, session).await;
        offered.into_iter().map(|found| found.value).collect()
    };
    assert_eq!(offered("").await, ["auto"]);
    assert_eq!(offered("au").await, ["auto"]);
    assert_eq!(offered("auto ").await, ["auto on", "auto off"]);
    assert_eq!(offered("auto of").await, ["auto off"]);
    assert!(offered("now").await.is_empty());
}
