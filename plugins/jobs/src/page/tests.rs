use std::fs;
use std::sync::Mutex;

use servo_agent_plugin_sdk::{
    BackgroundProcesses as _, BackgroundState, BackgroundStatus, ExitStatus, PageContent,
    SessionOps,
};
use tokio::sync::{mpsc, watch};

use super::*;
use crate::manager::tests::FakeBackground;
use crate::stubs::StubSession;

const NOW: u64 = 10_000_000;

fn redact(text: &str) -> String {
    text.replace("secret", "[redacted]")
}

fn job(id: &str, status: JobStatus, exit_code: Option<i32>) -> Listed {
    Listed {
        record: Record {
            id: id.to_owned(),
            name: Some("build".to_owned()),
            argv: vec!["npm".to_owned(), "run".to_owned(), "build".to_owned()],
            started_at_ms: NOW - 120_000,
            ended_at_ms: (!status.is_running()).then_some(NOW - 60_000),
            status,
            truncated: false,
            exit_code,
            signal: None,
            unverified: None,
            listen: Vec::new(),
            reason: None,
        },
        log_bytes: 0,
        log: None,
    }
}

fn logging(text: &str) -> (Listed, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("1.log");
    fs::write(&path, text).unwrap();
    let mut job = job("1", JobStatus::Running, None);
    job.log = Some(path);
    (job, temp)
}

/// The fields and texts of `parts`, one to a line.
fn read(parts: &[PagePart]) -> String {
    let lines = parts.iter().map(|part| match part {
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        PagePart::Command { text } => format!("$ {text}"),
        PagePart::Heading { text, .. } => format!("# {text}"),
        PagePart::Text { text, .. } | PagePart::Output { text } | PagePart::Note { text } => {
            text.clone()
        }
        other => panic!("an unexpected part: {other:?}"),
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn what_runs_comes_first_and_the_newest_before_the_rest() {
    let mut unknown = job("4", JobStatus::Exited, Some(0));
    unknown.record.unverified = Some("no answer".to_owned());
    let jobs = vec![
        job("1", JobStatus::Running, None),
        job("2", JobStatus::Exited, Some(0)),
        job("3", JobStatus::Running, None),
        unknown,
        job("10", JobStatus::Killed, None),
    ];
    let ids: Vec<String> = in_order(jobs)
        .into_iter()
        .map(|job| job.record.id)
        .collect();
    assert_eq!(ids, ["4", "3", "1", "10", "2"]);
}

#[test]
fn each_way_a_job_stands_has_its_sign_and_words() {
    let mut signalled = job("1", JobStatus::Exited, None);
    signalled.record.signal = Some(11);
    for (job, mark, says) in [
        (job("1", JobStatus::Running, None), "●", "Running"),
        (job("1", JobStatus::Exited, Some(0)), "✓", "Finished"),
        (
            job("1", JobStatus::Exited, Some(2)),
            "✗",
            "Failed with exit code 2",
        ),
        (signalled, "✗", "Ended by signal 11"),
        (job("1", JobStatus::Exited, None), "✗", "Failed"),
        (job("1", JobStatus::Killed, None), "–", "Stopped"),
    ] {
        assert_eq!(row(&job, NOW, &redact).mark.text, mark);
        let details = read(&details(&job, NOW, &redact));
        assert!(details.contains(&format!("State: {says}\n")), "{details}");
    }
}

#[test]
fn a_job_that_cannot_be_checked_says_why() {
    let mut job = job("1", JobStatus::Running, None);
    job.record.unverified = Some("the secret guard is left".to_owned());
    let details = read(&details(&job, NOW, &redact));
    assert!(
        details.contains("State: Unknown\nWhy: the [redacted] guard is left"),
        "{details}"
    );
}

#[test]
fn the_details_end_with_the_last_lines_of_the_log() {
    let (job, _temp) = logging("1\n2\n3\n4\n5\n6\n7 secret\n");
    assert_eq!(
        read(&details(&job, NOW, &redact)),
        "$ npm run build\n\nState: Running\nStarted: 2m ago\n# Last lines\n2\n3\n4\n5\n6\n7 [redacted]"
    );
}

#[test]
fn a_job_with_no_name_is_called_by_its_command() {
    let mut job = job("1", JobStatus::Running, None);
    job.record.name = Some(" ".to_owned());
    assert_eq!(row(&job, NOW, &redact).text, "npm run build");
}

#[test]
fn an_empty_log_says_whether_there_may_be_more() {
    let running = job("1", JobStatus::Running, None);
    assert!(read(&log(&running, &redact)).ends_with("It has not printed anything yet."));
    let ended = job("1", JobStatus::Exited, Some(0));
    assert!(read(&log(&ended, &redact)).ends_with("It printed nothing."));
}

#[test]
fn a_long_log_opens_at_its_end_and_says_how_to_read_the_rest() {
    let text: String = (0..=OPEN_LINES)
        .map(|line| format!("line {line}\n"))
        .collect();
    let (mut job, _temp) = logging(&text);
    job.record.truncated = true;
    let opened = read(&log(&job, &redact));
    assert!(opened.contains("/jobs logs 1 --from 0"), "{opened}");
    assert!(!opened.contains("line 0\n"));
    assert!(opened.contains(&format!("line {OPEN_LINES}\n")));
    assert!(opened.ends_with("so later output was not kept."));
}

/// A log with hardly a newline in it is not read whole for the lines at its end.
#[test]
fn a_log_of_one_long_line_is_bounded_in_bytes() {
    let size = usize::try_from(OPEN_BYTES).unwrap() * 2;
    let (job, _temp) = logging(&"x".repeat(size));
    let opened = read(&log(&job, &redact));
    assert!(opened.len() < size * 3 / 4, "{}", opened.len());
    assert!(opened.contains("This is only the end of the log."));
    assert!(read(&details(&job, NOW, &redact)).len() < 64 * 1024);
}

#[test]
fn a_short_log_is_all_there() {
    let (job, _temp) = logging("one\n\ntwo\n");
    assert_eq!(
        read(&log(&job, &redact)),
        "$ npm run build\n\nState: Running\n\none\n\ntwo"
    );
}

#[test]
fn a_search_reads_the_name_the_command_and_the_log() {
    let (job, _temp) = logging("Server READY\nsecret\n");
    for text in ["build", "npm run", "ready"] {
        assert!(says(&job, text, &redact), "{text}");
    }
    assert!(!says(&job, "secret", &redact));
}

fn jobs(listed: Vec<Listed>, now: u64) -> Jobs {
    Jobs::new(listed, None, now, Arc::new(redact))
}

/// The rows of `page`, each with its mark, and `#` before a heading.
fn rows(page: &Page) -> Vec<String> {
    let PageContent::Browser { browser, .. } = &page.content else {
        panic!("rows to look through");
    };
    let said = browser.rows.iter().map(|row| match row.kind {
        BrowserRowKind::Label => format!("# {}", row.text),
        _ => {
            let stops = row.actions.iter().any(|action| action.id == STOP);
            let stops = if stops { " x" } else { "" };
            format!("{} {} {}{stops}", row.mark.text, row.id, row.text)
        }
    });
    said.collect()
}

#[test]
fn the_page_has_a_heading_for_each_group_that_has_any() {
    let running = job("2", JobStatus::Running, None);
    let ended = job("1", JobStatus::Exited, Some(0));
    assert_eq!(
        rows(&jobs(vec![ended.clone(), running], NOW).page()),
        ["# Running", "● 2 build x", "# Ended", "✓ 1 build"]
    );
    assert_eq!(
        rows(&jobs(vec![ended], NOW).page()),
        ["# Ended", "✓ 1 build"]
    );
    assert!(rows(&jobs(Vec::new(), NOW).page()).is_empty());
}

#[test]
fn a_row_answers_with_its_details_and_with_its_log() {
    let (job, _temp) = logging("1\n2\n3\n4\n5\n6\n7\n");
    let jobs = jobs(vec![job], NOW);
    assert!(jobs.read(0, Sheet::Details).is_empty(), "a heading");
    assert!(read(&jobs.read(1, Sheet::Details)).contains("State: Running"));
    assert!(read(&jobs.read(1, Sheet::Whole)).contains("\n1\n2\n"));
    assert_eq!(jobs.find("NPM"), [1]);
    assert!(jobs.find("nothing").is_empty());
}

/// The clock counts once it makes an age say something else.
#[test]
fn the_page_is_shown_anew_only_when_it_says_something_else() {
    let listed = vec![job("1", JobStatus::Exited, Some(0))];
    let now = jobs(listed.clone(), NOW);
    assert!(!now.differs(&jobs(listed.clone(), NOW + 1_000)));
    assert!(now.differs(&jobs(listed.clone(), NOW + 60_000)));
    let mut grown = listed;
    grown[0].log_bytes = 9;
    assert!(now.differs(&jobs(grown, NOW)));
}

/// A page whose person does what a test says.
struct Person {
    acts: tokio::sync::Mutex<mpsc::UnboundedReceiver<PageAct>>,
    answer: Option<PageAnswer>,
    asked: Arc<Mutex<Vec<String>>>,
    shown: watch::Sender<Vec<String>>,
    said: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl OpenPage for Person {
    async fn next(&self) -> Option<PageAct> {
        self.acts.lock().await.recv().await
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        assert_eq!(question.start, 0, "it starts on keeping the job");
        self.asked.lock().unwrap().push(question.title);
        self.answer.clone()
    }

    fn show(&self, page: Page) {
        self.shown.send_replace(rows(&page));
    }

    fn say(&self, text: &str) {
        self.said.lock().unwrap().push(text.to_owned());
    }
}

/// `/jobs` over a session with one job, whose person answers `answer`.
struct Desk {
    fake: Arc<FakeBackground>,
    acts: mpsc::UnboundedSender<PageAct>,
    asked: Arc<Mutex<Vec<String>>>,
    shown: watch::Receiver<Vec<String>>,
    said: Arc<Mutex<Vec<String>>>,
    up: tokio::task::JoinHandle<()>,
    _temp: tempfile::TempDir,
}

async fn desk(answer: Option<PageAnswer>) -> Desk {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let host = Host::for_session(&*session as &dyn SessionOps);
    let argv = ["serve".to_owned()];
    manager::start(
        &host,
        &argv,
        Some("web"),
        temp.path(),
        crate::manager::Asked::default(),
        1 << 20,
    )
    .await
    .unwrap();
    let jobs = Jobs::read(&host, Arc::new(redact)).await.unwrap();
    let (acts, taken) = mpsc::unbounded_channel();
    let (shows, shown) = watch::channel(rows(&jobs.page()));
    let (asked, said) = (Arc::default(), Arc::default());
    let page = Box::new(Person {
        acts: tokio::sync::Mutex::new(taken),
        answer,
        asked: Arc::clone(&asked),
        shown: shows,
        said: Arc::clone(&said),
    });
    let up = tokio::spawn(async move { attend(page, &host, jobs).await });
    Desk {
        fake,
        acts,
        asked,
        shown,
        said,
        up,
        _temp: temp,
    }
}

impl Desk {
    /// Press `x` on the job, and close the page.
    async fn stop(self) -> (Vec<String>, Vec<String>, Vec<String>) {
        self.acts
            .send(PageAct::new(STOP, vec!["1".to_owned()]))
            .unwrap();
        drop(self.acts);
        self.up.await.unwrap();
        let said = self.said.lock().unwrap().clone();
        let asked = self.asked.lock().unwrap().clone();
        let killed = self.fake.killed.lock().unwrap().clone();
        (asked, said, killed)
    }
}

#[tokio::test]
async fn stopping_a_job_asks_first_and_says_that_it_did() {
    let desk = desk(Some(PageAnswer::Chosen(1))).await;
    let shown = desk.shown.clone();
    let (asked, said, killed) = desk.stop().await;
    assert_eq!(asked, ["Stop web?"]);
    assert_eq!(said, ["Stopping web", "Stopped web"]);
    assert_eq!(killed, ["1"]);
    assert_eq!(*shown.borrow(), ["# Ended", "– 1 web"]);
}

#[test]
fn a_timed_wake_stands_among_what_runs_and_says_when() {
    let timer = WakeTimer::new(Duration::from_secs(600), NOW - 90_000);
    let with = |listed| Jobs::new(listed, Some(timer), NOW, Arc::new(redact));
    let alone = with(vec![job("1", JobStatus::Exited, Some(0))]);
    assert_eq!(
        rows(&alone.page()),
        ["# Running", "○ wake Timed wake x", "# Ended", "✓ 1 build"]
    );
    let details = read(&alone.read(1, Sheet::Details));
    assert!(details.contains("Wakes in: 9m"), "{details}");
    assert_eq!(alone.find("timed"), [1]);
    let later = Jobs::new(
        alone.listed.clone(),
        Some(timer),
        NOW + 60_000,
        alone.redact.clone(),
    );
    assert!(alone.differs(&later));
}

#[tokio::test]
async fn a_timed_wake_stops_without_a_question() {
    let desk = desk(None).await;
    *desk.fake.timer.lock().unwrap() = Some(WakeTimer::new(Duration::from_secs(600), now_ms()));
    for _ in 0..2 {
        let stop = PageAct::new(STOP, vec![timer::ID.to_owned()]);
        desk.acts.send(stop).unwrap();
    }
    drop(desk.acts);
    desk.up.await.unwrap();
    assert!(desk.asked.lock().unwrap().is_empty());
    assert_eq!(
        *desk.said.lock().unwrap(),
        ["Stopped the timed wake", "The timed wake has fired already"]
    );
}

#[tokio::test]
async fn a_job_that_is_kept_runs_on() {
    for answer in [None, Some(PageAnswer::Chosen(0))] {
        let (asked, said, killed) = desk(answer).await.stop().await;
        assert_eq!(asked.len(), 1);
        assert!(said.is_empty() && killed.is_empty());
    }
}

#[tokio::test]
async fn the_page_says_that_a_job_ended_while_it_is_up() {
    let mut desk = desk(None).await;
    assert_eq!(*desk.shown.borrow(), ["# Running", "● 1 web x"]);
    let log = desk.fake.status("1").await.unwrap().log;
    let ended = BackgroundState::Exited(ExitStatus::new(Some(3), None));
    desk.fake.put(BackgroundStatus::new(ended, log, 200));
    let ends = desk.shown.wait_for(|rows| rows[0] == "# Ended");
    let rows = tokio::time::timeout(Duration::from_secs(20), ends).await;
    assert_eq!(rows.unwrap().unwrap()[1], "✗ 1 web");
    drop(desk.acts);
    desk.up.await.unwrap();
}
