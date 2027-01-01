use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_plugin_sdk::testing::{FakeManager, FakeSession};
use servo_agent_plugin_sdk::{
    Event, SessionRef, SessionSnapshot, SwitchTo, Switched, Transcript, TrimmedSession,
};

use super::*;

const OLD: &str = "01K3TA0000000000000000000A";
const KEPT: &str = "01K3TA0000000000000000000B";

fn fold(events: Vec<Event>) -> SessionSnapshot {
    Transcript::from_events(events).into_snapshot()
}

/// A host that says what it was asked.
#[derive(Default)]
struct Host {
    report: StorageReport,
    trimmed: TrimReport,
    refuses: Option<&'static str>,
    asked: Mutex<Vec<String>>,
}

impl Host {
    fn asked(&self, what: String) -> Result<()> {
        self.asked.lock().expect("a record").push(what);
        match self.refuses {
            Some(why) => Err(Error::Invalid(why.to_owned())),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl StorageAdmin for Host {
    async fn storage(&self) -> Result<StorageReport> {
        Ok(self.report.clone())
    }

    async fn trim(&self, request: TrimRequest) -> Result<TrimReport> {
        let (kinds, days) = (request.kinds.join("+"), request.older_than_days);
        let which = request.session.map(|id| id.to_string());
        let how = if request.preview { "preview" } else { "trim" };
        self.asked(format!("{how} [{kinds}] {days:?} {which:?}"))?;
        for id in request.delete {
            self.asked(format!("delete {id}"))?;
        }
        Ok(self.trimmed.clone())
    }

    async fn keep(&self, session: &SessionId, kept: bool) -> Result<bool> {
        self.asked(format!("keep {session} {kept}"))?;
        Ok(true)
    }
}

/// A surface where the person takes `picks` one after the other, then backs out.
#[derive(Default)]
struct Surface {
    host: Option<Arc<Host>>,
    picks: Mutex<VecDeque<usize>>,
    offered: Mutex<Vec<(String, Vec<PickItem>)>>,
    said: Mutex<Vec<String>>,
    done: AtomicBool,
}

impl Surface {
    fn picking(host: Host, picks: impl IntoIterator<Item = usize>) -> Self {
        Self {
            host: Some(Arc::new(host)),
            picks: Mutex::new(picks.into_iter().collect()),
            ..Self::default()
        }
    }

    async fn run(&self, line: &str) -> Result<()> {
        self.run_in(Arc::new(FakeSession::new(fold)), line).await
    }

    async fn run_in(&self, session: Arc<FakeSession>, line: &str) -> Result<()> {
        let (name, args) = first_word(line);
        assert_eq!(name, "storage");
        Storage.run(args, self, session).await
    }

    fn asked(&self) -> Vec<String> {
        let host = self.host.as_ref().expect("a host");
        host.asked.lock().expect("a record").clone()
    }

    fn offered(&self) -> Vec<(String, Vec<PickItem>)> {
        self.offered.lock().expect("a record").clone()
    }

    fn said(&self) -> String {
        self.said.lock().expect("a record").join("\n")
    }
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.said
            .lock()
            .expect("a record")
            .push(markdown.to_owned());
    }

    fn warn(&self, warning: &Warning) {
        self.print(&format!(
            "Warning: {}\nHint: {}",
            warning.message, warning.hint
        ));
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        let mut offered = self.offered.lock().expect("a record");
        offered.push((title.to_owned(), items));
        Ok(self.picks.lock().expect("the picks").pop_front())
    }

    fn sessions(&self) -> Arc<dyn servo_agent_plugin_sdk::Sessions> {
        Arc::new(FakeManager::new(fold))
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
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

fn stored(id: &str, title: &str) -> StoredSize {
    StoredSize::new(SessionId::from(id), 900 << 20, "2026-01-02T10:00:00.000Z")
        .with_title(Some(title.to_owned()))
        .with_removable(700 << 20)
}

fn host() -> Host {
    let old = stored(OLD, "fix the | parser");
    let kept = stored(KEPT, "keep me").with_kept(true);
    Host {
        report: StorageReport::new()
            .with_total(2 << 30)
            .with_limit(Some(16 << 30))
            .with_parts(vec![
                StoragePart::new("checkpoints", Some(1 << 30)).with_note("2 sessions".to_owned()),
            ])
            .with_outside(vec![StoragePart::new("logs", None)])
            .with_memory(vec![StoragePart::new("this terminal", Some(30 << 20))])
            .with_largest(vec![old, kept])
            .with_next("Next trim: nothing to remove".to_owned()),
        trimmed: TrimReport::new(1 << 30).with_freed(vec![TrimmedSession::new(
            SessionId::from(OLD),
            Some("fix the | parser".to_owned()),
            vec![("checkpoints".to_owned(), 700 << 20)],
        )]),
        ..Host::default()
    }
}

#[tokio::test]
async fn storage_only_prints_the_report() {
    let surface = Surface::picking(host(), []);
    surface.run("storage").await.expect("shown");

    let said = surface.said();
    for line in [
        "**Stored sessions: 2.0 GiB of 16 GiB**",
        "| checkpoints | 1.0 GiB | 50% | 2 sessions |",
        "| logs | ? |  |",
        "**Memory in use**",
        "| this terminal | 30 MiB |  |",
        "Next trim: nothing to remove",
        "`/storage sessions`",
        "`/storage trim`",
    ] {
        assert!(said.contains(line), "{line}:\n{said}");
    }
    assert!(surface.offered().is_empty(), "nothing to dismiss");
    assert!(surface.asked().is_empty(), "looking changes nothing");
}

#[tokio::test]
async fn storage_sessions_lists_the_largest_and_prints_nothing() {
    let surface = Surface::picking(host(), []);
    surface.run("storage sessions").await.expect("listed");

    assert_eq!(surface.said(), "");
    let [(_, rows)] = &surface.offered()[..] else {
        panic!("one list");
    };
    assert_eq!(rows[0].label, "fix the | parser");
    let detail = rows[0].detail.as_deref().expect("a detail");
    assert!(
        detail.starts_with("900 MiB · 700 MiB can be removed · 2026-01-02"),
        "{detail}"
    );
    let detail = rows[1].detail.as_deref().expect("a detail");
    assert!(
        detail.starts_with("900 MiB · kept · 2026-01-02"),
        "{detail}"
    );
    assert!(surface.asked().is_empty(), "looking changes nothing");
}

/// The first row keeps it, the second trims it, and trimming asks once more.
#[tokio::test]
async fn a_session_in_the_list_can_be_kept_or_trimmed() {
    let surface = Surface::picking(host(), [0, 0]);
    surface.run("storage sessions").await.expect("kept");
    assert_eq!(surface.asked(), [format!("keep {OLD} true")]);

    let surface = Surface::picking(host(), [0, 1, 1]);
    surface.run("storage sessions").await.expect("trimmed");
    let one = format!("[] None Some({OLD:?})");
    assert_eq!(
        surface.asked(),
        [format!("preview {one}"), format!("trim {one}")]
    );
    let said = surface.said();
    assert!(
        said.contains("| fix the \\| parser | 700 MiB | checkpoints |"),
        "{said}"
    );
    assert!(
        said.contains("Freed 700 MiB from 1 session; stored sessions take 1.0 GiB"),
        "{said}"
    );
}

#[tokio::test]
async fn a_kept_session_and_the_one_on_screen_cannot_be_trimmed_from_the_list() {
    let here = Arc::new(FakeSession::new(fold));
    let mut open = host();
    open.report.largest[0].id = here.id();
    let surface = Surface::picking(open, [0]);
    surface
        .run_in(here, "storage sessions")
        .await
        .expect("offered");
    let (_, acts) = &surface.offered()[1];
    assert_eq!(acts.len(), 1, "{acts:?}");

    let surface = Surface::picking(host(), [1, 0]);
    surface.run("storage sessions").await.expect("let go");
    let (_, acts) = &surface.offered()[1];
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert_eq!(surface.asked(), [format!("keep {KEPT} false")]);
}

/// Backing out of the question and its first row both remove nothing.
#[tokio::test]
async fn a_trim_removes_nothing_until_the_person_says_so() {
    for picks in [vec![], vec![0]] {
        let surface = Surface::picking(host(), picks);
        surface
            .run("storage trim --older-than 7 checkpoints jobs")
            .await
            .expect("asked");
        assert_eq!(surface.asked(), ["preview [checkpoints+jobs] Some(7) None"]);
        assert!(surface.said().contains("Nothing was removed"));
    }
    let mut empty = host();
    empty.trimmed = TrimReport::new(0);
    let surface = Surface::picking(empty, [1]);
    surface.run("storage trim").await.expect("said");
    assert_eq!(surface.said(), "Nothing to trim");
    assert!(surface.offered().is_empty());
}

#[tokio::test]
async fn a_list_of_no_sessions_says_so() {
    let surface = Surface::picking(Host::default(), [0]);
    surface.run("storage sessions").await.expect("said");
    assert_eq!(surface.said(), "No sessions are stored yet");
    assert!(surface.offered().is_empty());
}

#[tokio::test]
async fn a_long_trim_names_the_largest_and_counts_the_rest() {
    let freed = |at: u64| {
        let kinds = vec![("jobs".to_owned(), at << 20)];
        TrimmedSession::new(SessionId::from(OLD), Some(format!("session {at}")), kinds)
    };
    let would = TrimReport::new(0).with_freed((1..=12).map(freed).collect());
    let text = going(&would);
    assert!(text.contains("| session 12 | 12 MiB | jobs |"), "{text}");
    assert!(!text.contains("| session 2 |"), "{text}");
    assert!(
        text.ends_with("and 3.0 MiB from 2 more sessions\n"),
        "{text}"
    );
}

#[tokio::test]
async fn what_does_not_read_changes_nothing_and_says_what_does() {
    for (line, form) in [
        ("storage clean", "/storage trim"),
        ("storage sessions all", "/storage sessions"),
        ("storage trim --older-than", "/storage trim"),
        ("storage trim --older-than soon", "/storage trim"),
        ("storage trim --yes", "/storage trim"),
    ] {
        let surface = Surface::picking(host(), [1, 1, 1]);
        surface.run(line).await.expect("said");
        assert!(surface.asked().is_empty(), "{line}");
        assert!(!surface.done.load(Ordering::SeqCst), "{line}");
        assert!(surface.said().contains(form), "{line}: {}", surface.said());
    }
}

#[tokio::test]
async fn a_refusal_is_a_warning_with_something_to_do() {
    let mut refusing = host();
    refusing.refuses = Some("the session is open");
    let surface = Surface::picking(refusing, [1]);
    surface.run("storage trim").await.expect("said");
    let said = surface.said();
    assert!(
        said.contains("the session is open") && said.contains("Hint: "),
        "{said}"
    );
    assert!(Surface::default().run("storage").await.is_err(), "no host");
}

/// Each session that is deleted is named before the person agrees, and only those go.
#[tokio::test]
async fn whole_sessions_are_named_and_agreed_to() {
    let gone = |bytes| {
        let what = vec![("the whole session".to_owned(), bytes)];
        TrimmedSession::new(SessionId::from(OLD), Some("old talk".to_owned()), what)
    };
    let mut both = host();
    both.trimmed = both
        .trimmed
        .with_deleted(vec![gone(3 << 20)])
        .with_holding(vec![(SessionId::from(OLD), "its worktree".to_owned())]);
    let surface = Surface::picking(both, [1]);
    surface.run("storage trim").await.expect("done");
    let said = surface.said();
    for words in [
        "| old talk | 3.0 MiB | the whole session |",
        "and deleted 1 session with its conversation (3.0 MiB)",
        "was not deleted because it holds work: its worktree",
    ] {
        assert!(said.contains(words), "{words}:\n{said}");
    }
    assert_eq!(surface.asked().last(), Some(&format!("delete {OLD}")));
}

#[tokio::test]
async fn sessions_that_fail_alike_share_a_warning() {
    let id = |id: &str| SessionId::from(id.to_owned());
    let mut some = host();
    some.trimmed = some
        .trimmed
        .with_failed(vec![
            (id("01A"), "it is read-only".to_owned()),
            (id("01B"), "it is gone".to_owned()),
            (id("01C"), "it is read-only".to_owned()),
        ])
        .with_holding(vec![
            (id("01D"), "its worktree".to_owned()),
            (id("01E"), "a branch".to_owned()),
        ]);
    let surface = Surface::picking(some, [1]);
    surface.run("storage trim").await.expect("done");
    let said = surface.said();
    for words in [
        "sessions 01A and 01C could not be trimmed: it is read-only",
        "session 01B could not be trimmed: it is gone",
        "2 sessions were not deleted because they hold work: 01D: its worktree; 01E: a branch",
    ] {
        assert!(said.contains(words), "{words}:\n{said}");
    }
}
