use async_trait::async_trait;
use std::path::PathBuf;

use super::*;

fn tempdir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "servo-manager-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

/// A handle that names a session, and nothing else: the identity a close is
/// decided on is the allocation, so the rest of the trait is not reached.
struct Named(SessionId);

use servo_agent_sdk::{
    ChildSpec, EventStream, ModelInfo, SessionDriver, SessionOps, SessionRef, Spawned, TurnOutcome,
};
use servo_agent_sdk::{SessionSnapshot, TurnId};

#[async_trait]
impl SessionRef for Named {
    fn id(&self) -> SessionId {
        self.0.clone()
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Named {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid(
            "a named session starts no children".to_owned(),
        ))
    }

    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("a named session answers nothing".to_owned()))
    }

    async fn send(&self, _input: &str) -> Result<TurnId> {
        Err(Error::Invalid("a named session takes no turns".to_owned()))
    }
}

#[async_trait]
impl SessionDriver for Named {
    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(Error::Invalid("a named session has no events".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(Error::Invalid("a named session has no log".to_owned()))
    }

    async fn interrupt(&self) -> Result<()> {
        Err(Error::Invalid("a named session runs nothing".to_owned()))
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("a named session ends no turn".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("a named session has no model".to_owned()))
    }
}

/// A resume reuses the id of the session it continues, so the handle a
/// caller kept from the session that ended reports the same name as the one
/// that replaced it. Closing by name would end a session nobody opened.
#[test]
fn a_handle_from_an_ended_session_does_not_close_its_replacement() {
    let id = SessionId::from("01JR0000000000000000000TEST".to_owned());
    let before: Arc<dyn SessionHandle> = Arc::new(Named(id.clone()));
    let after: Arc<dyn SessionHandle> = Arc::new(Named(id));
    let opened = Arc::downgrade(&after);
    assert!(
        holds(&opened, &after),
        "the handle the entry was opened for is the one it closes"
    );
    assert!(
        !holds(&opened, &before),
        "a handle from the session that ended names the one that replaced it only by id"
    );
}

/// The store records the directory it was handed, so a listing filtered by a
/// relative path would match nothing it ever wrote.
#[test]
fn a_relative_directory_is_recorded_absolute() {
    let recorded = workspace(Path::new(".")).expect("a usable directory");
    assert!(
        Path::new(&recorded).is_absolute(),
        "the recorded directory is absolute: {recorded}"
    );
    assert_eq!(
        Path::new(&recorded)
            .canonicalize()
            .expect("a usable directory"),
        std::env::current_dir()
            .expect("a working directory")
            .canonicalize()
            .expect("a usable directory"),
        "it names the directory it was asked about"
    );
}

/// One session that cannot be read is one diagnostic the frontend can show,
/// not a session that quietly left the history while the listing succeeded.
#[test]
fn a_listing_names_the_session_it_could_not_read() {
    let id = SessionId::from("01JR000000000000000000SKIP".to_owned());
    let listed = servo_agent_core::Listed {
        entries: Vec::new(),
        skipped: vec![servo_agent_core::Skipped {
            id: id.clone(),
            error: servo_agent_core::StoreError::NotInitialized(id.clone()),
        }],
    };
    let listing = listing(listed, LIST_LIMIT);
    assert!(
        listing.entries.is_empty(),
        "a skipped session is not an entry"
    );
    assert_eq!(listing.warnings.len(), 1, "one line per skipped session");
    assert!(
        listing.warnings[0].contains(id.as_str()),
        "the diagnostic names it: {}",
        listing.warnings[0]
    );
}

fn meta(id: &str, updated_at: &str) -> servo_agent_sdk::SessionMeta {
    servo_agent_sdk::SessionMeta::new(
        SessionId::from(id.to_owned()),
        "/work".to_owned(),
        None,
        "2026-12-09T10:00:00.000Z".to_owned(),
        updated_at.to_owned(),
        "gpt-5".to_owned(),
        "openai".to_owned(),
        "chat_completions".to_owned(),
        None,
        0,
        None,
        servo_agent_sdk::SessionStatus::Idle,
        "0.1.0".to_owned(),
    )
}

/// The store hands the listing newest first and the limit is applied after:
/// a limit of one names the newest session listed.
#[test]
fn a_listing_stops_at_the_limit_in_the_order_the_store_returned() {
    let listed = servo_agent_core::Listed {
        entries: vec![
            meta("01JR000000000000000000NEWEST", "2026-12-09T13:00:00.000Z"),
            meta("01JR0000000000000000000MILD", "2026-12-09T11:00:00.000Z"),
            meta("01JR0000000000000000000OLD", "2026-12-09T10:00:00.000Z"),
        ],
        skipped: Vec::new(),
    };

    let limited = listing(listed, 2);
    let named: Vec<&str> = limited
        .entries
        .iter()
        .map(|meta| meta.id.as_str())
        .collect();
    assert_eq!(
        named,
        vec![
            "01JR000000000000000000NEWEST",
            "01JR0000000000000000000MILD"
        ],
        "the limit keeps the newest, not the first the cache happened to sort"
    );

    let everything = listing(
        servo_agent_core::Listed {
            entries: vec![
                meta("01JR000000000000000000NEWEST", "2026-12-09T13:00:00.000Z"),
                meta("01JR0000000000000000000OLD", "2026-12-09T10:00:00.000Z"),
            ],
            skipped: Vec::new(),
        },
        LIST_LIMIT,
    );
    assert_eq!(
        everything.entries.len(),
        2,
        "a limit above the number stored keeps them all"
    );
}

/// A resume of the latest passes over a child, so a listing is the only place
/// one is found without its id: it has to show it in the store's newest-first
/// order like any other session, even under a limit of one.
#[test]
fn a_listing_shows_a_child_that_a_resume_of_the_latest_passes_over() {
    let mut child = meta("01JR0000000000000000000CHILD", "2026-12-09T13:00:00.000Z");
    child.parent_id = Some(SessionId::from("01JR000000000000000000PARENT".to_owned()));
    child.depth = 1;
    let listed = servo_agent_core::Listed {
        entries: vec![
            child,
            meta("01JR000000000000000000PARENT", "2026-12-09T11:00:00.000Z"),
        ],
        skipped: Vec::new(),
    };

    let limited = listing(listed, 1);
    let named: Vec<&str> = limited
        .entries
        .iter()
        .map(|meta| meta.id.as_str())
        .collect();
    assert_eq!(named, vec!["01JR0000000000000000000CHILD"]);
}

/// `canonicalize` succeeds for a regular file, and a session recorded under
/// one is a session no turn can ever run in.
#[test]
fn a_file_is_not_a_directory_this_process_can_use() {
    let file = tempdir().join("a-file");
    std::fs::write(&file, "not a directory").expect("a file");

    let error = named(Some(&file)).expect_err("a file is not a workspace");
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("is not a directory this process can use")),
        "{error:?}"
    );
}

/// A frontend that panicked while it held the registry leaves the lock
/// poisoned; the manager says so rather than handing a broken lock out.
#[test]
fn a_registry_a_panic_left_behind_is_reported_rather_than_used() {
    let sessions = Manager {
        open: Mutex::new(BTreeMap::new()),
        catalogue: Mutex::new(None),
        telemetry: crate::telemetry::TelemetryCell::new(),
        logging: crate::logging::LoggingCell::new(),
        policy: Mutex::new(ProjectConfigPolicy::RequireTrust),
        startup: Mutex::new(None),
        cwd: None,
        frontend: None,
        announced: Mutex::new(BTreeSet::new()),
    };
    let panicked = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _held = sessions.open.lock().expect("the registry");
                panic!("a frontend panicked with the registry held");
            })
            .join()
    });
    assert!(panicked.is_err(), "the thread panicked as scripted");

    let error = sessions.registry().err().expect("the registry is poisoned");
    assert!(
        matches!(&error, Error::Other(message) if message.contains("poisoned")),
        "{error:?}"
    );
}

/// The session a manager builds is the one its registry holds, and a handle
/// it did open ends rather than being refused by name.
#[tokio::test]
async fn a_session_the_manager_builds_is_closed_by_the_handle_it_opened() {
    use crate::assemble::tests::{new_session, prepared};

    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let open = Arc::new(store.create(new_session("/work")).expect("a session"));
    let id = open.meta().id.clone();
    let sessions = Manager {
        open: Mutex::new(BTreeMap::new()),
        catalogue: Mutex::new(None),
        telemetry: crate::telemetry::TelemetryCell::new(),
        logging: crate::logging::LoggingCell::new(),
        policy: Mutex::new(ProjectConfigPolicy::RequireTrust),
        startup: Mutex::new(None),
        cwd: None,
        frontend: None,
        announced: Mutex::new(BTreeSet::new()),
    };
    let settled = Settled {
        store,
        left_behind: Vec::new(),
        rewrite: true,
        unsettled: false,
        descendants: Vec::new(),
        warnings: vec!["a plugin had something to say".to_owned()],
        deferred: None,
    };

    let opened = sessions
        .build(
            settled,
            prepared(dir.path()),
            open,
            dir.path().to_string_lossy().into_owned(),
            false,
        )
        .await
        .expect("a session");

    assert_eq!(opened.session.id(), id);
    assert!(
        opened
            .warnings
            .iter()
            .any(|warning| warning.contains("a plugin had something to say")),
        "what was already owed is still reported: {:?}",
        opened.warnings
    );

    sessions
        .close(opened.session.clone(), EndReason::Completed)
        .await
        .expect("the session this manager opened");

    let stranger: Arc<dyn SessionHandle> = Arc::new(Named(id.clone()));
    let error = sessions
        .close(stranger, EndReason::Completed)
        .await
        .expect_err("a session this manager did not open");
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("is not one this manager opened")),
        "{error:?}"
    );
}

/// What the config and the plugins have to say is about the process, so a warning
/// is said once and the next session does not repeat it, but one the earlier
/// sessions did not have is news: a resume into another project loads other
/// skills and config. What a session settled is its own, and every session says it.
#[tokio::test]
async fn a_process_wide_warning_is_said_once_and_a_new_one_when_it_appears() {
    use crate::assemble::tests::{LEVELS, new_session, prepared_with};

    let dir = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(dir.path().join("store"));
    let ignored = LEVELS.replace(
        r#""api_key_env": "PATH","#,
        r#""api_key_env": "PATH", "extra_body": {"reasoning_effort": "high"},"#,
    );
    // The same config again, and then one that is over the prompt's budget too.
    let over_budget = ignored.replace(
        r#""model": {"#,
        r#""budgets": {"system_prompt_warn_limit": 1}, "model": {"#,
    );
    let sessions = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let mut opened = Vec::new();
    for (config, owed) in [
        (&ignored, "left one behind"),
        (&ignored, "left another behind"),
        (&over_budget, "left a third behind"),
    ] {
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let settled = Settled {
            store: store.clone(),
            left_behind: Vec::new(),
            rewrite: true,
            unsettled: false,
            descendants: Vec::new(),
            warnings: vec![owed.to_owned()],
            deferred: None,
        };
        opened.push(
            sessions
                .build(
                    settled,
                    prepared_with(dir.path(), config),
                    open,
                    dir.path().to_string_lossy().into_owned(),
                    false,
                )
                .await
                .expect("a session"),
        );
    }

    let ignored = |warning: &String| warning.contains("reasoning_effort is ignored");
    let budget = |warning: &String| warning.contains("over budgets.system_prompt_warn_limit");
    assert!(
        opened[0].warnings.iter().any(ignored),
        "the first session says what the config says: {:?}",
        opened[0].warnings
    );
    assert!(
        !opened[1].warnings.iter().any(ignored),
        "the second does not say it again: {:?}",
        opened[1].warnings
    );
    assert!(
        opened[2].warnings.iter().any(budget),
        "a warning no session has reported is reported: {:?}",
        opened[2].warnings
    );
    assert!(
        !opened[2].warnings.iter().any(ignored),
        "and the one that was said is still not repeated: {:?}",
        opened[2].warnings
    );
    for (session, owed) in opened.iter().zip([
        "left one behind",
        "left another behind",
        "left a third behind",
    ]) {
        assert!(
            session.warnings.iter().any(|warning| warning == owed),
            "what a session settled is its own to say: {:?}",
            session.warnings
        );
    }
}

/// A listing is the store's answer for one directory, not a manager inventing
/// a session of its own.
#[tokio::test]
async fn a_listing_is_the_sessions_stored_for_the_directory_asked_about() {
    // No assertion on `models()` here: the catalogue is read from whatever
    // config this directory has, and a machine without one legitimately has
    // none, so a count would assert the developer's setup rather than the
    // listing this test is about.
    let sessions = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let listed = sessions
        .list(ListFilter {
            cwd: Some(tempdir()),
            limit: None,
        })
        .await
        .expect("a directory no session was ever started in");
    assert!(listed.entries.is_empty(), "{:?}", listed.entries);
}

/// A fork goes through the same store a listing reads, and its refusal is
/// the store's, carried with the hint a person acts on.
#[tokio::test]
async fn a_fork_of_a_session_that_is_not_stored_is_refused() {
    let sessions = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let error = sessions
        .fork(ForkOpts::new("01NOSUCHSESSIONFORKZZZZZZZ").at(1))
        .await
        .expect_err("nothing is stored under that id");
    assert!(
        matches!(&error, Error::Other(message)
                if message.contains("no session 01NOSUCHSESSIONFORKZZZZZZZ")
                    && message.contains("servo session ls")),
        "{error:?}"
    );
}

/// A resume that names no session it can find has no workspace to hand a
/// surface, and saying nothing is the whole of its answer: the resume that
/// follows reports the failure itself, with more to say about it.
#[test]
fn a_resume_that_names_no_session_has_no_workspace_to_settle() {
    let settled = settle_leftovers(&ResumeTarget::Id("nosuchsess".to_owned()));
    assert_eq!(settled, None, "nothing was stored under that name");
}

/// Folding an unreadable path into `None` would silently drop the filter and
/// list every workspace instead of the one asked for.
#[test]
fn a_directory_that_is_not_there_is_refused_rather_than_dropped() {
    let missing = tempdir().join("gone");
    assert!(
        matches!(named(Some(&missing)), Err(Error::Invalid(_))),
        "a directory that is not there cannot be listed"
    );
    assert!(named(None).expect("no directory filters nothing").is_none());
}

/// An id that is not a plain name is refused rather than joined onto the
/// store's root, and the refusal reaches the caller as an error.
#[tokio::test]
async fn the_holder_of_an_id_that_names_no_session_is_an_error() {
    let error = manager()
        .holder(&SessionId::from("../escape".to_owned()))
        .await
        .expect_err("not a session id");
    assert!(!error.to_string().is_empty());
}

/// A stored session working in `cwd`, open in this process until the
/// returned guards are dropped.
fn stored_in(
    store: &SessionStore,
    cwd: &str,
) -> (
    SessionId,
    Arc<OpenSession>,
    Arc<dyn servo_agent_core::EventSink>,
) {
    let open = Arc::new(
        store
            .create(crate::assemble::tests::new_session(cwd))
            .expect("a session"),
    );
    let events = open.sink(Arc::new(DiscardEvents));
    // The first committed event writes the index a listing reads.
    events
        .write(servo_agent_sdk::Event::committed(
            1,
            "2026-12-18T10:00:00.000Z",
            servo_agent_sdk::CommittedPayload::UserMessage {
                msg_id: servo_agent_sdk::MsgId::from("msg_1"),
                content: vec![servo_agent_sdk::ContentPart::Text {
                    text: "hello".to_owned(),
                }],
                steered: false,
            },
        ))
        .expect("publish the index");
    (open.meta().id.clone(), open, events)
}

/// A session another process could be running is found by its lock, and
/// named with the process that holds it.
#[test]
fn a_stored_session_open_in_the_worktree_holds_it() {
    let temp = tempfile::tempdir().expect("temp");
    let store = SessionStore::new(temp.path().join("store"));
    let (id, _open, _events) = stored_in(&store, "/trees/proj/fix/src");

    assert_eq!(
        holder_of(&store, &[], Path::new("/trees/proj/fix")).expect("probed"),
        Some((id, std::process::id()))
    );
}

/// A session that has closed holds nothing, and a sibling whose name only
/// starts the same is another directory.
#[test]
fn a_closed_session_or_one_in_a_sibling_holds_nothing() {
    let temp = tempfile::tempdir().expect("temp");
    let store = SessionStore::new(temp.path().join("store"));
    let (_, open, events) = stored_in(&store, "/trees/proj/fix");
    drop((open, events));
    let (_sibling, _open, _events) = stored_in(&store, "/trees/proj/fix2");

    assert_eq!(
        holder_of(&store, &[], Path::new("/trees/proj/fix")).expect("probed"),
        None
    );
}

/// A session this manager opened that has not sent a prompt is in no
/// listing yet, and it still holds the worktree it works in.
#[test]
fn a_session_this_manager_has_open_holds_it_before_it_is_stored() {
    let temp = tempfile::tempdir().expect("temp");
    let store = SessionStore::new(temp.path().join("store"));
    let id = SessionId::from("01JLIVE".to_owned());

    assert_eq!(
        holder_of(
            &store,
            &[(id.clone(), PathBuf::from("/trees/proj/fix"))],
            Path::new("/trees/proj/fix"),
        )
        .expect("probed"),
        Some((id, std::process::id()))
    );
}

/// A test session's preparation, working in `cwd`, with its config and home
/// under `config`.
fn prepared_in(config: &Path, cwd: &Path) -> app::Prepared {
    let mut prepared = crate::assemble::tests::prepared(config);
    prepared.cwd = cwd.to_path_buf();
    prepared
}

/// `Auto` builds where it was asked and remembers that place for the first
/// send; `Off` remembers nothing; neither prepares the session again.
#[test]
fn auto_is_deferred_to_the_first_send_and_off_is_not() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let (prepared, deferred) = arranged(prepared_in(&dir, &dir), WorktreeChoice::Auto, |_| {
        panic!("nothing is prepared again")
    })
    .expect("arranged");
    assert_eq!(prepared.cwd, dir);
    assert_eq!(deferred.expect("deferred").source, dir);

    let (prepared, deferred) = arranged(prepared_in(&dir, &dir), WorktreeChoice::Off, |_| {
        panic!("nothing is prepared again")
    })
    .expect("arranged");
    assert_eq!(prepared.cwd, dir);
    assert!(deferred.is_none());
}

/// `New` makes the worktree now and the session is prepared in it, with
/// nothing left to decide on its first send.
#[test]
fn new_makes_the_worktree_now_and_prepares_the_session_there() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let repo = dir.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let config = dir.join("config");
    std::fs::create_dir_all(&config).expect("config dir");

    let (prepared, deferred) = arranged(
        prepared_in(&config, &repo),
        WorktreeChoice::New(Some("fix".to_owned())),
        |path| Ok(prepared_in(&config, Path::new(path))),
    )
    .expect("arranged");
    assert_eq!(prepared.cwd, config.join("home/worktrees/proj/fix"));
    assert!(deferred.is_none());
}

/// A worktree that cannot be made is the create's failure, with git's reason.
#[test]
fn new_outside_a_checkout_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let fail = arranged(prepared_in(&dir, &dir), WorktreeChoice::New(None), |_| {
        panic!("nothing is prepared again")
    })
    .expect_err("not a checkout");
    assert!(
        fail.to_string().contains("is not in a git checkout"),
        "{fail}"
    );
}

/// A worktree `arranged` makes for `New` is discarded, not left orphaned,
/// when preparing the session there fails afterward.
#[test]
fn new_discards_the_worktree_when_preparing_the_session_there_fails() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let repo = dir.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let config = dir.join("config");
    std::fs::create_dir_all(&config).expect("config dir");

    let fail = arranged(
        prepared_in(&config, &repo),
        WorktreeChoice::New(Some("fix".to_owned())),
        |_| Err(Fail::new("rejected config", "fix it")),
    )
    .expect_err("prepare_in failed");
    assert!(fail.to_string().contains("rejected config"), "{fail}");
    let made = dir.join("config/home/worktrees/proj/fix");
    assert!(
        !made.exists(),
        "the worktree was discarded, not left behind"
    );
    assert!(
        crate::worktree::testing::git_in(&repo, &["branch", "--list", "servo/fix"]).is_empty(),
        "its branch went with it"
    );
}

fn reasoning(effort: Option<&str>) -> ReasoningInfo {
    ReasoningInfo {
        effort: effort.map(str::to_owned),
        supported: vec!["low".to_owned(), "high".to_owned()],
    }
}

/// An effort the person chose before the first prompt goes with the session
/// into its worktree.
#[test]
fn a_reasoning_override_is_carried_into_the_replacement() {
    assert_eq!(
        carried_effort(&reasoning(Some("high")), &reasoning(Some("low"))).as_deref(),
        Some("high")
    );
    assert_eq!(
        carried_effort(&reasoning(Some("high")), &reasoning(None)).as_deref(),
        Some("high"),
        "a model with no default still takes the chosen effort"
    );
}

/// The model's own default is already the replacement's, and a session
/// with no effort at all has nothing to carry.
#[test]
fn the_models_default_is_not_carried_as_an_override() {
    assert_eq!(
        carried_effort(&reasoning(Some("low")), &reasoning(Some("low"))),
        None
    );
    assert_eq!(carried_effort(&reasoning(None), &reasoning(None)), None);
}

/// A manager with nothing open, on no directory of its own.
fn manager() -> Manager {
    Manager {
        open: Mutex::new(BTreeMap::new()),
        catalogue: Mutex::new(None),
        telemetry: crate::telemetry::TelemetryCell::new(),
        logging: crate::logging::LoggingCell::new(),
        policy: Mutex::new(ProjectConfigPolicy::RequireTrust),
        startup: Mutex::new(None),
        cwd: None,
        frontend: None,
        announced: Mutex::new(BTreeSet::new()),
    }
}

/// A session `sessions` opened in `dir`, with its first prompt deferred as
/// given; the store lives under `dir` too.
async fn open_in(sessions: &Manager, dir: &Path, deferred: Option<Deferred>) -> Opened {
    use crate::assemble::tests::{new_session, prepared};

    let workspace = dir.to_string_lossy().into_owned();
    let store = SessionStore::new(dir.join("store"));
    let open = Arc::new(store.create(new_session(&workspace)).expect("a session"));
    let settled = Settled {
        store,
        left_behind: Vec::new(),
        rewrite: true,
        unsettled: false,
        descendants: Vec::new(),
        warnings: Vec::new(),
        deferred,
    };
    sessions
        .build(settled, prepared(dir), open, workspace, false)
        .await
        .expect("a session")
}

/// The record `Manager::create` keeps for a session created with
/// `WorktreeChoice::Auto` in `source`, with worktrees under `root`.
fn deferred(source: &Path, root: &Path, auto: bool) -> Deferred {
    let entry = serde_json::json!({ "auto": auto, "root": root.to_string_lossy() });
    let settings = servo_agent_core::PluginSettings::from([(
        "worktree".to_owned(),
        entry.as_object().cloned().expect("an object"),
    )]);
    Deferred {
        source: source.to_path_buf(),
        // Servo's home sits beside the root, so a root a test blocks with a
        // file leaves the trust store readable.
        worktrees: Worktrees::read(
            &settings,
            true,
            &BTreeMap::new(),
            root.parent().map(|parent| parent.join("home")),
        )
        .expect("settings"),
    }
}

fn kept(placed: Result<servo_agent_sdk::Placed>) -> Option<String> {
    match placed.expect("placed") {
        servo_agent_sdk::Placed::Kept { note } => note,
        servo_agent_sdk::Placed::Moved { note, .. } => panic!("moved: {note}"),
        _ => panic!("unrecognized placement"),
    }
}

/// Only the first send can move a session: the answer and its note come
/// once, and the sends after it go where the session already is.
#[tokio::test]
async fn a_deferred_session_is_placed_on_its_first_send_only() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let sessions = manager();
    let opened = open_in(
        &sessions,
        &dir,
        Some(deferred(&dir, &dir.join("trees"), true)),
    )
    .await;

    let note = kept(sessions.before_first_send(&opened.session).await).expect("a note");
    assert!(note.contains("not in a git checkout"), "{note}");
    assert_eq!(
        kept(sessions.before_first_send(&opened.session).await),
        None
    );

    sessions
        .close(opened.session, EndReason::Completed)
        .await
        .expect("closed");
}

/// With `worktree.auto` off, a deferred session in a repository stays put
/// and nothing is said or made.
#[tokio::test]
async fn a_deferred_session_with_auto_off_stays_without_a_word() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    crate::worktree::testing::repository(&dir.join("proj"), false);
    let sessions = manager();
    let opened = open_in(
        &sessions,
        &dir.join("proj"),
        Some(deferred(&dir.join("proj"), &dir.join("trees"), false)),
    )
    .await;

    assert_eq!(
        kept(sessions.before_first_send(&opened.session).await),
        None
    );
    assert!(!dir.join("trees").exists(), "nothing was made");
    sessions
        .close(opened.session, EndReason::Completed)
        .await
        .expect("closed");
}

/// A session built without a deferral (`Off`, `New`, or a resume), and a
/// handle this manager never opened, stay where they are.
#[tokio::test]
async fn a_session_with_nothing_deferred_stays_where_it_is() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let sessions = manager();
    let opened = open_in(&sessions, &dir, None).await;
    assert_eq!(
        kept(sessions.before_first_send(&opened.session).await),
        None
    );
    sessions
        .close(opened.session, EndReason::Completed)
        .await
        .expect("closed");

    // A handle under the same id is not the session that was deferred, and
    // asking about it leaves that session's first send its own answer.
    let deferred_session = open_in(
        &sessions,
        &dir,
        Some(deferred(&dir, &dir.join("trees"), true)),
    )
    .await;
    let stranger: Arc<dyn SessionHandle> = Arc::new(Named(deferred_session.session.id()));
    assert_eq!(kept(sessions.before_first_send(&stranger).await), None);
    assert!(
        kept(sessions.before_first_send(&deferred_session.session).await).is_some(),
        "the deferred session still gets its note"
    );
    sessions
        .close(deferred_session.session, EndReason::Completed)
        .await
        .expect("closed");
}

/// git failing is not a decision about where the session belongs, so the
/// next send asks again rather than quietly running in the main checkout.
#[tokio::test]
async fn a_placement_git_could_not_make_is_tried_again_on_the_next_send() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let repo = dir.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let blocked = dir.join("trees");
    std::fs::write(&blocked, "a file where the root should be").expect("block the root");
    let sessions = manager();
    let opened = open_in(&sessions, &repo, Some(deferred(&repo, &blocked, true))).await;

    for attempt in 0..2 {
        let error = sessions
            .before_first_send(&opened.session)
            .await
            .expect_err("git could not create the worktree");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("could not create")),
            "attempt {attempt}: {error:?}"
        );
    }
    sessions
        .close(opened.session, EndReason::Completed)
        .await
        .expect("closed");
}
