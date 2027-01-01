use async_trait::async_trait;
use std::path::PathBuf;

use servo_agent_plugin_sdk::EventPayload;

use super::*;
use crate::checkouts::{Checkouts, has_project_skill};

pub(crate) mod moving;
mod off_loop;
mod startup;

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
pub(crate) struct Named(pub(crate) SessionId);

use servo_agent_plugin_sdk::{
    ChildSpec, EventStream, ModelInfo, SessionDriver, SessionOps, SessionRef, Spawned, TurnOutcome,
};
use servo_agent_plugin_sdk::{SessionSnapshot, TurnId};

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
}

#[async_trait]
impl SessionDriver for Named {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("a named session answers nothing".to_owned()))
    }

    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        Err(Error::Invalid("a named session takes no turns".to_owned()))
    }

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
        unsaved: Vec::new(),
    };
    let listing = listing(listed, LIST_LIMIT);
    assert!(
        listing.entries.is_empty(),
        "a skipped session is not an entry"
    );
    assert_eq!(listing.warnings.len(), 1, "one line per skipped session");
    assert!(
        listing.warnings[0].message.contains(id.as_str()),
        "the diagnostic names it: {}",
        listing.warnings[0].message
    );
    assert_eq!(listing.unread.len(), 1);
    assert_eq!(listing.unread[0].id, id);
}

fn meta(id: &str, updated_at: &str) -> servo_agent_plugin_sdk::SessionMeta {
    servo_agent_plugin_sdk::SessionMeta::new(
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
        servo_agent_plugin_sdk::SessionStatus::Idle,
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
        unsaved: Vec::new(),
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
            unsaved: Vec::new(),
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
        unsaved: Vec::new(),
    };

    let limited = listing(listed, 1);
    let named: Vec<&str> = limited
        .entries
        .iter()
        .map(|meta| meta.id.as_str())
        .collect();
    assert_eq!(named, vec!["01JR0000000000000000000CHILD"]);
}

/// A caller that asks whether a directory is in use needs all of them.
#[test]
fn a_listing_keeps_unsaved_sessions_apart_and_does_not_limit_them() {
    let listed = servo_agent_core::Listed {
        entries: vec![meta(
            "01JR00000000000000000SAVED",
            "2026-12-09T11:00:00.000Z",
        )],
        skipped: Vec::new(),
        unsaved: vec![
            meta("01JR000000000000000000UNSA", "2026-12-09T13:00:00.000Z"),
            meta("01JR000000000000000000UNSB", "2026-12-09T12:00:00.000Z"),
        ],
    };

    let listing = listing(listed, 1);
    let ids = |of: &[servo_agent_plugin_sdk::SessionMeta]| {
        of.iter()
            .map(|meta| meta.id.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&listing.entries), ["01JR00000000000000000SAVED"]);
    assert_eq!(
        ids(&listing.unsaved),
        ["01JR000000000000000000UNSA", "01JR000000000000000000UNSB"]
    );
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
    let sessions = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let panicked = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _held = sessions.inner.open.lock().expect("the registry");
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
    let sessions = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let settled = Settled {
        store,
        left: crate::run::LeftRunning::nothing(),
        descendants: Vec::new(),
        warnings: vec![Warning::new("a plugin had something to say", "review it")],
        deferred: None,
        open: OpenOptions::default(),
        first: First::default(),
        notes: Vec::new(),
        before: None,
    };

    let opened = sessions
        .build(
            settled,
            prepared(dir.path()),
            (open, Default::default()),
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
            .any(|warning| warning.message.contains("a plugin had something to say")),
        "what was already owed is still reported: {:?}",
        opened.warnings
    );

    // A command that removes its own worktree and the surface showing the
    // session can both close it: neither fails, and one does the closing.
    let (first, second) = tokio::join!(
        sessions.close(opened.session.clone(), EndReason::Completed),
        sessions.close(opened.session.clone(), EndReason::Completed),
    );
    first.expect("the session this manager opened");
    second.expect("closing it at the same time waits");
    sessions
        .close(opened.session.clone(), EndReason::Completed)
        .await
        .expect("closing it again does nothing");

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
            left: crate::run::LeftRunning::nothing(),
            descendants: Vec::new(),
            warnings: vec![Warning::new(owed, "review it")],
            deferred: None,
            open: OpenOptions::default(),
            first: First::default(),
            notes: Vec::new(),
            before: None,
        };
        opened.push(
            sessions
                .build(
                    settled,
                    prepared_with(dir.path(), config),
                    (open, Default::default()),
                    dir.path().to_string_lossy().into_owned(),
                    false,
                )
                .await
                .expect("a session"),
        );
    }

    let ignored = |warning: &Warning| warning.message.contains("reasoning_effort is ignored");
    let budget = |warning: &Warning| {
        warning
            .message
            .contains("over budgets.system_prompt_warn_limit")
    };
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
            session
                .warnings
                .iter()
                .any(|warning| warning.message == owed),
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
        .list(ListFilter::in_dir(tempdir()))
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
        matches!(&error, Error::Hinted { problem, hint }
                if problem.contains("no session 01NOSUCHSESSIONFORKZZZZZZZ")
                    && hint.contains("servo session ls")),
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

/// A run that is not saved can end, and be deleted, after a caller listed it.
#[tokio::test]
async fn nobody_holds_a_session_that_is_no_longer_stored() {
    let gone = SessionId::from("01JR000000000000000000GONE".to_owned());
    assert_eq!(manager().holder(&gone).await.expect("an answer"), None);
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
    let open = store.create(crate::assemble::tests::new_session(cwd));
    published(open.expect("a session"))
}

/// `open` once its first event is in its log.
fn published(
    open: OpenSession,
) -> (
    SessionId,
    Arc<OpenSession>,
    Arc<dyn servo_agent_core::EventSink>,
) {
    let open = Arc::new(open);
    let events = open.sink(Arc::new(DiscardEvents));
    // The first committed event writes the index a listing reads.
    events
        .write(servo_agent_plugin_sdk::Event::committed(
            1,
            "2026-12-18T10:00:00.000Z",
            servo_agent_plugin_sdk::CommittedPayload::UserMessage {
                keyed: Vec::new(),
                typed: None,
                drafted: false,
                msg_id: servo_agent_plugin_sdk::MsgId::from("msg_1"),
                content: vec![servo_agent_plugin_sdk::ContentPart::Text {
                    text: "hello".to_owned(),
                }],
                steered: false,
                queue_id: None,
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

/// No list shows a run that is not saved, and it works in its worktree like any
/// other: removing that worktree would take the ground from under it.
#[test]
fn a_session_of_a_run_that_is_not_saved_holds_the_worktree_it_works_in() {
    let temp = tempfile::tempdir().expect("temp");
    let store = SessionStore::new(temp.path().join("store"));
    let new = crate::assemble::tests::new_session("/trees/proj/fix");
    let (id, open, events) = published(store.create_unsaved(new).expect("a session"));

    assert_eq!(
        holder_of(&store, &[], Path::new("/trees/proj/fix")).expect("probed"),
        Some((id, std::process::id()))
    );
    assert_eq!(
        holder_of(&store, &[], Path::new("/trees/proj/other")).expect("probed"),
        None
    );

    drop((open, events));
    assert_eq!(
        holder_of(&store, &[], Path::new("/trees/proj/fix")).expect("probed"),
        None,
        "one a crash left behind holds nothing"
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
    let auto = crate::assemble::tests::CONFIG.replacen('{', r#"{"worktree": {"auto": true},"#, 1);
    let mut automatic = crate::assemble::tests::prepared_with(&dir, &auto);
    automatic.cwd = dir.clone();
    let (prepared, deferred, notes, _) = arranged(
        automatic,
        WorktreeChoice::Auto,
        None,
        false,
        &OpenOptions::default(),
        |_| panic!("nothing is prepared again"),
    )
    .expect("arranged");
    assert_eq!(prepared.cwd, dir);
    assert_eq!(deferred.expect("deferred").source, dir);
    assert_eq!(notes, Vec::<String>::new());

    let (prepared, deferred, notes, _) = arranged(
        prepared_in(&dir, &dir),
        WorktreeChoice::Off,
        None,
        false,
        &OpenOptions::default(),
        |_| panic!("nothing is prepared again"),
    )
    .expect("arranged");
    assert_eq!(prepared.cwd, dir);
    assert!(deferred.is_none());
    assert_eq!(notes, Vec::<String>::new());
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

    let (prepared, deferred, notes, _) = arranged(
        prepared_in(&config, &repo),
        WorktreeChoice::New(Some("fix".to_owned())),
        None,
        false,
        &OpenOptions::default(),
        |path| Ok(prepared_in(&config, Path::new(path))),
    )
    .expect("arranged");
    assert_eq!(prepared.cwd, config.join("home/worktrees/proj/agents/fix"));
    assert!(deferred.is_none());
    assert!(notes.join("\n").contains("agents/fix"), "{notes:?}");
}

/// A worktree that cannot be made is the create's failure, with git's reason.
#[test]
fn new_outside_a_checkout_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let fail = arranged(
        prepared_in(&dir, &dir),
        WorktreeChoice::New(None),
        None,
        false,
        &OpenOptions::default(),
        |_| panic!("nothing is prepared again"),
    )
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
        None,
        false,
        &OpenOptions::default(),
        |_| Err(Fail::new("rejected config", "fix it")),
    )
    .expect_err("prepare_in failed");
    assert!(fail.to_string().contains("rejected config"), "{fail}");
    let made = dir.join("config/home/worktrees/proj/agents/fix");
    assert!(
        !made.exists(),
        "the worktree was discarded, not left behind"
    );
    assert!(
        crate::worktree::testing::git_in(&repo, &["branch", "--list", "agents/fix"]).is_empty(),
        "its branch went with it"
    );
}

fn reasoning(effort: Option<&str>) -> ReasoningInfo {
    ReasoningInfo::default()
        .with_effort(effort.map(str::to_owned))
        .with_supported(vec!["low".to_owned(), "high".to_owned()])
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

/// A session that is kept, where `worktree` says.
pub(crate) fn fresh(worktree: WorktreeChoice) -> Fresh {
    Fresh {
        worktree,
        unsaved: false,
        chat: None,
        before: None,
        first: First::default(),
    }
}

/// A manager with nothing open, on no directory of its own.
fn manager() -> Manager {
    Manager::with_policy(ProjectConfigPolicy::RequireTrust)
}

/// A session `sessions` opened in `dir`, with its first prompt deferred as
/// given; the store lives under `dir` too.
async fn open_in(sessions: &Manager, dir: &Path, deferred: Option<Deferred>) -> Opened {
    use crate::assemble::tests::prepared;
    open_with(sessions, dir, deferred, prepared(dir)).await
}

/// A session `sessions` opened in `dir` from a prepared composition.
async fn open_with(
    sessions: &Manager,
    dir: &Path,
    deferred: Option<Deferred>,
    prepared: crate::app::Prepared,
) -> Opened {
    use crate::assemble::tests::new_session;

    let workspace = dir.to_string_lossy().into_owned();
    let store = SessionStore::new(dir.join("store"));
    let open = Arc::new(store.create(new_session(&workspace)).expect("a session"));
    let settled = Settled {
        store,
        left: crate::run::LeftRunning::nothing(),
        descendants: Vec::new(),
        warnings: Vec::new(),
        deferred,
        open: OpenOptions::default(),
        first: First::default(),
        notes: Vec::new(),
        before: None,
    };
    sessions
        .build(
            settled,
            prepared,
            (open, Default::default()),
            workspace,
            false,
        )
        .await
        .expect("a session")
        .into()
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
        first: First::default(),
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
        open: OpenOptions::default(),
        unsaved: false,
    }
}

/// The same for a session that was opened with `open`.
fn deferred_as(open: &OpenOptions, unsaved: bool) -> Deferred {
    Deferred {
        open: open.clone(),
        unsaved,
        ..deferred(Path::new("/proj"), Path::new("/trees"), true)
    }
}

fn kept(placed: Result<servo_agent_plugin_sdk::Placed>) -> Option<String> {
    match placed.expect("placed") {
        servo_agent_plugin_sdk::Placed::Kept { note } => note,
        servo_agent_plugin_sdk::Placed::Moved { note, .. } => panic!("moved: {note}"),
        _ => panic!("unrecognized placement"),
    }
}

/// The first message of a session that moves is read as the person who typed it saw the
/// checkout, so what its replacement is told is of the session it takes the place of.
#[tokio::test]
async fn a_replacement_is_told_where_its_first_message_was_typed() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let sessions = manager();
    let session = opened_session(&sessions, &dir).await;
    let source = dir.join("proj");

    let first = sessions.first_names(&session, &source);

    assert_eq!(first.folder, source);
    let posture = session.sandbox().expect("a live session");
    // A machine that cannot sandbox protects nothing.
    assert_eq!(first.protected.is_empty(), !posture.sandboxed);
    assert_eq!(first.protected, posture.protected_paths);
    let commands = sessions.slash_commands(&session).expect("its own");
    assert!(!commands.is_empty());
    assert_eq!(first.commands.len(), commands.len());
    let same = |(a, b): (&Arc<_>, &Arc<_>)| Arc::ptr_eq(a, b);
    assert!(first.commands.iter().zip(&commands).all(same));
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

/// A hook that blocks automatic placement stops the first send with its
/// reason, makes no worktree, and leaves the deferral for the next send.
#[tokio::test]
async fn an_auto_placement_blocked_by_a_hook_keeps_its_deferral_and_names_the_reason() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let repo = dir.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let root = dir.join("trees");
    let marker = dir.join("invoked");
    let config = serde_json::json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.example.test/v1",
                "api_key_env": "PATH"
            }
        },
        "hooks": {
            "handlers": [{
                "event": "worktree_create",
                "type": "command",
                "command": "/bin/sh",
                "args": [
                    "-c",
                    "touch \"$1\"; echo 'no auto tree' >&2; exit 2",
                    "sh",
                    marker.to_string_lossy()
                ],
                "matcher": "^auto$",
                "timeout_s": 5
            }]
        }
    })
    .to_string();
    let sessions = manager();
    let prepared = crate::assemble::tests::prepared_with(&repo, &config);
    let opened = open_with(
        &sessions,
        &repo,
        Some(deferred(&repo, &root, true)),
        prepared,
    )
    .await;

    for attempt in 0..2 {
        let error = sessions
            .before_first_send(&opened.session)
            .await
            .expect_err("the hook blocked placement");
        assert!(marker.exists(), "attempt {attempt}: the handler ran");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("no auto tree")),
            "attempt {attempt}: {error:?}"
        );
        assert!(
            !root.exists(),
            "attempt {attempt}: nothing was made while blocked"
        );
    }
    sessions
        .close(opened.session, EndReason::Completed)
        .await
        .expect("closed");
}

/// A run knows its prompt, so its worktree is made before a session exists:
/// nothing is stored for the source directory, and the `worktree_create` hook,
/// which is asked about a session already open, is not asked.
#[tokio::test]
async fn a_manager_placing_at_once_stores_only_the_session_in_the_worktree() {
    use crate::assemble::tests::prepared_with;

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let repo = dir.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let config_dir = dir.join("config");
    std::fs::create_dir_all(&config_dir).expect("a config directory");
    let marker = dir.join("invoked");
    let config = serde_json::json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.example.test/v1",
                "api_key_env": "PATH"
            }
        },
        "worktree": {"auto": true, "root": dir.join("trees")},
        "hooks": {
            "handlers": [{
                "event": "worktree_create",
                "type": "command",
                "command": "/bin/sh",
                "args": ["-c", "touch \"$1\"; exit 2", "sh", marker.to_string_lossy()],
                "timeout_s": 5
            }]
        }
    })
    .to_string();
    let prepared_at = {
        let config_dir = config_dir.clone();
        move |cwd: &Path| {
            let mut prepared = prepared_with(&config_dir, &config);
            prepared.cwd = cwd.to_path_buf();
            prepared
        }
    };
    let store = SessionStore::new(dir.join("store"));
    let sessions = manager().placing_at_once();
    let prepared = prepared_at(&repo);

    let opened = sessions
        .create_prepared(
            opening_in(store.clone(), &repo, None),
            prepared,
            fresh(WorktreeChoice::Auto),
            OpenOptions::headless(),
            move |path| Ok(prepared_at(Path::new(path))),
        )
        .await
        .expect("a session");

    assert!(!marker.exists(), "no hook is asked about a run's worktree");
    let listed = store.list(None).expect("a listing").entries;
    assert!(
        listed
            .iter()
            .all(|meta| Path::new(&meta.cwd).starts_with(dir.join("trees"))),
        "only the worktree's session is stored: {listed:?}"
    );
    assert!(
        opened
            .session
            .cwd()
            .expect("a directory")
            .starts_with(dir.join("trees")),
        "the session works in the worktree"
    );
    assert!(
        matches!(
            sessions.before_first_send(&opened.session).await,
            Ok(Placed::Kept { note: None })
        ),
        "nothing is left to place"
    );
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

/// What `Manager::create` and `resume` open before they build, over a store
/// under `dir` rather than the person's own.
fn opening_in(
    store: SessionStore,
    dir: &Path,
    locked: Option<servo_agent_core::LockedDir>,
) -> Opening {
    Opening {
        store,
        cwd: dir.to_string_lossy().into_owned(),
        locked,
        left: crate::run::LeftRunning::nothing(),
        recovery: Vec::new(),
        skipped: Vec::new(),
        descendants: Vec::new(),
    }
}

/// The events forwarded beyond the log.
#[derive(Default)]
struct Recorded(Mutex<Vec<EventPayload>>);

impl servo_agent_core::EventSink for Recorded {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        self.0.lock().expect("the record").push(event.payload);
        Ok(())
    }
}

impl Recorded {
    fn saw(&self, wanted: impl Fn(&EventPayload) -> bool) -> bool {
        self.0.lock().expect("the record").iter().any(wanted)
    }
}

/// An endpoint that refuses one request for good and hands back the body it was
/// sent, so a turn ends at once and what it asked with can be read.
fn refusing_endpoint() -> (String, std::sync::mpsc::Receiver<serde_json::Value>) {
    use std::io::{BufRead as _, Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}/v1", listener.local_addr().expect("an address"));
    let (send, sent) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a request");
        let mut reader = std::io::BufReader::new(stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("a header");
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().expect("a length");
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).expect("the body");
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .expect("a refusal");
        let _ = send.send(serde_json::from_slice(&body).expect("a JSON body"));
    });
    (url, sent)
}

/// The system prompt a session stored, which is its only blob before a turn.
fn stored_prompt(session: &Arc<dyn SessionHandle>) -> String {
    let blobs = session
        .dir()
        .expect("a stored session")
        .join(servo_agent_core::BLOBS_DIR);
    let entry = std::fs::read_dir(blobs)
        .expect("the blobs")
        .next()
        .expect("the prompt")
        .expect("an entry");
    std::fs::read_to_string(entry.path()).expect("text")
}

fn high() -> servo_agent_plugin_sdk::ReasoningEffort {
    servo_agent_plugin_sdk::ReasoningEffort::parse("high").expect("a level")
}

/// A caller with nobody to ask opens its session that way, and the turn it
/// sends carries what it asked for.
#[tokio::test]
async fn a_new_session_is_opened_as_its_options_say() {
    use crate::assemble::tests::{LEVELS, prepared_with};

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let (endpoint, sent) = refusing_endpoint();
    // The endpoint answers one request, and a title's would race the turn's for it.
    let config = LEVELS
        .replace("https://api.example.test/v1", &endpoint)
        .replacen('{', r#"{"session": {"auto_title": false},"#, 1);
    let forwarded = Arc::new(Recorded::default());
    let params = serde_json::json!({ "servo_probe": 7 });
    let open = OpenOptions::headless()
        .with_approval(servo_agent_plugin_sdk::ApprovalPolicy::Always)
        .with_effort(high())
        .with_params(params.as_object().cloned().expect("an object"))
        .with_forward(forwarded.clone());

    let sessions = manager();
    let opened = sessions
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &dir, None),
            prepared_with(&dir, &config),
            fresh(WorktreeChoice::Off),
            open,
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect("a session");

    let approval = opened.session.approval_report().expect("approvals");
    assert!(!approval.asks, "nobody is asked");
    assert_eq!(
        approval.headless,
        servo_agent_plugin_sdk::ApprovalPolicy::Always
    );
    assert_eq!(opened.session.reasoning().effort.as_deref(), Some("high"));
    let prompt = stored_prompt(&opened.session);
    assert!(!prompt.contains("ask-user"), "nobody to question: {prompt}");

    opened
        .session
        .send(servo_agent_plugin_sdk::Input::new("hello"))
        .await
        .expect("sent");
    opened.session.wait_idle().await.expect("the turn ended");
    let body = sent
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the request");
    assert_eq!(body["servo_probe"], 7, "{body}");
    assert!(
        forwarded.saw(|event| matches!(event, EventPayload::UserMessage { .. })),
        "the turn's events are forwarded"
    );
}

/// The default is a surface with a person at it.
#[tokio::test]
async fn a_session_opened_without_options_asks_a_person() {
    use crate::assemble::tests::{LEVELS, prepared_with};

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let sessions = manager();
    let opened = sessions
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &dir, None),
            prepared_with(&dir, LEVELS),
            fresh(WorktreeChoice::Off),
            OpenOptions::default(),
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect("a session");

    assert!(opened.session.approval_report().expect("approvals").asks);
    assert_eq!(opened.session.reasoning().effort.as_deref(), Some("medium"));
    assert!(stored_prompt(&opened.session).contains("ask-user"));
}

/// A level the model does not declare is refused, as a flag's is.
#[tokio::test]
async fn a_new_session_refuses_an_effort_its_model_does_not_declare() {
    use crate::assemble::tests::{LEVELS, prepared_with};

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let config = LEVELS.replace("high", "highest");
    let error = manager()
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &dir, None),
            prepared_with(&dir, &config),
            fresh(WorktreeChoice::Off),
            OpenOptions::interactive().with_effort(high()),
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect_err("another level is declared");
    let error = Error::from(error);
    assert!(
        error
            .to_string()
            .contains("does not support reasoning effort high"),
        "{error}"
    );
}

/// A resumed session is opened the way the caller asked, not the way the one
/// that stored it was.
#[tokio::test]
async fn a_resumed_session_is_opened_as_its_options_say() {
    use crate::assemble::tests::{LEVELS, prepared_with, stored_in};

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let work = dir.to_str().expect("utf8");
    let (store, id) = stored_in(work, &dir, LEVELS, None).await;
    let locked = store.lock_only(&id).expect("the lock");
    let forwarded = Arc::new(Recorded::default());
    let open = OpenOptions::headless()
        .with_effort(high())
        .with_forward(forwarded.clone());

    let prepared_dir = dir.clone();
    let opened = manager()
        .resume_opened(
            opening_in(store, &dir, Some(locked)),
            open,
            First::default(),
            None,
            move |_| Ok(prepared_with(&prepared_dir, LEVELS)),
        )
        .await
        .expect("a resumed session");

    assert_eq!(opened.session.id(), id);
    assert!(!opened.session.approval_report().expect("approvals").asks);
    assert_eq!(opened.session.reasoning().effort.as_deref(), Some("high"));
    assert!(
        forwarded.saw(|event| matches!(event, EventPayload::SessionResumed { .. })),
        "the resume is forwarded"
    );
}

/// A model declared to take text and images, and no PDF.
fn without_pdf() -> String {
    crate::assemble::tests::LEVELS.replace(
        r#""capabilities": {"#,
        r#""capabilities": {"parts": ["text", "image"], "#,
    )
}

fn file(name: &str, bytes: &[u8]) -> OpenOptions {
    OpenOptions::default().with_attachments(vec![servo_agent_core::Attachment::new(
        name,
        bytes.to_vec(),
    )])
}

fn pdf() -> OpenOptions {
    file("spec.pdf", b"%PDF-1.7\n")
}

/// The session directories under `store`'s home, started or not.
fn stored_sessions(home: &Path) -> usize {
    std::fs::read_dir(home.join("sessions")).map_or(0, Iterator::count)
}

/// A file the model cannot be sent is refused while there is still nothing
/// stored for it.
#[tokio::test]
async fn an_attachment_the_model_does_not_take_is_refused_before_a_session_is_stored() {
    use crate::assemble::tests::prepared_with;

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    for (open, expected) in [
        (pdf(), "declared not to accept pdf input"),
        (file("blob.bin", &[0, 159, 146, 150]), "blob.bin"),
    ] {
        let error = manager()
            .create_prepared(
                opening_in(SessionStore::new(dir.join("store")), &dir, None),
                prepared_with(&dir, &without_pdf()),
                fresh(WorktreeChoice::Off),
                open,
                |_| panic!("nothing is prepared again"),
            )
            .await
            .expect_err("refused");
        let error = Error::from(error);
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains(expected)),
            "{error:?}"
        );
        assert_eq!(stored_sessions(&dir.join("store")), 0, "nothing was stored");
    }
}

/// A kind the model takes opens the session.
#[tokio::test]
async fn an_attachment_the_model_takes_opens_the_session() {
    use crate::assemble::tests::prepared_with;

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    manager()
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &dir, None),
            prepared_with(&dir, &without_pdf()),
            fresh(WorktreeChoice::Off),
            file("shot.png", b"\x89PNG\r\n\x1a\n"),
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect("a session");
}

/// The worktree's own config decides what its session takes, and a worktree
/// made for a session that is refused does not stay behind.
#[tokio::test]
async fn a_worktree_made_for_a_refused_attachment_is_discarded() {
    use crate::assemble::tests::prepared_with;

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let repo = dir.join("proj");
    crate::worktree::testing::repository(&repo, false);
    let config = dir.join("config");
    std::fs::create_dir_all(&config).expect("config dir");

    let there = config.clone();
    let error = manager()
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &repo, None),
            prepared_in(&config, &repo),
            fresh(WorktreeChoice::New(Some("fix".to_owned()))),
            pdf(),
            move |path| {
                let mut prepared = prepared_with(&there, &without_pdf());
                prepared.cwd = PathBuf::from(path);
                Ok(prepared)
            },
        )
        .await
        .expect_err("the worktree's model takes no PDF");

    let error = Error::from(error);
    assert!(error.to_string().contains("pdf input"), "{error}");
    assert!(!config.join("home/worktrees/proj/agents/fix").exists());
    assert_eq!(stored_sessions(&dir.join("store")), 0);
}

/// A resume is refused too, with nothing written to the session's log.
#[tokio::test]
async fn a_resume_with_an_attachment_the_model_does_not_take_writes_nothing() {
    use crate::assemble::tests::{prepared_with, stored_in};

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let work = dir.to_str().expect("utf8");
    let (store, id) = stored_in(work, &dir, &without_pdf(), None).await;
    let locked = store.lock_only(&id).expect("the lock");
    let log = locked.dir().join(servo_agent_core::EVENTS_FILE);
    let before = std::fs::read_to_string(&log).expect("the log");

    let prepared_dir = dir.clone();
    let error = manager()
        .resume_opened(
            opening_in(store, &dir, Some(locked)),
            pdf(),
            First::default(),
            None,
            move |_| Ok(prepared_with(&prepared_dir, &without_pdf())),
        )
        .await
        .expect_err("refused");

    let error = Error::from(error);
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("pdf input")),
        "{error:?}"
    );
    assert_eq!(std::fs::read_to_string(&log).expect("the log"), before);
}

/// What a caller with nobody to ask opens with, every knob set.
fn every_option(forward: Arc<Recorded>) -> OpenOptions {
    OpenOptions::headless()
        .with_approval(servo_agent_plugin_sdk::ApprovalPolicy::Always)
        .with_effort(high())
        .with_params(
            serde_json::json!({ "servo_probe": 7 })
                .as_object()
                .cloned()
                .expect("an object"),
        )
        .with_attachments(vec![servo_agent_core::Attachment::new(
            "shot.png",
            b"\x89PNG\r\n\x1a\n".to_vec(),
        )])
        .with_forward(forward)
}

/// Every option but the forward sink, which is compared by identity.
fn assert_opened_alike(open: &OpenOptions, asked: &OpenOptions) {
    assert_eq!(open.asks, asked.asks);
    assert_eq!(open.owner_questions, asked.owner_questions);
    assert_eq!(open.approval, asked.approval);
    assert_eq!(open.params, asked.params);
    assert_eq!(open.effort, asked.effort);
    assert_eq!(open.attachments, asked.attachments);
    let (Some(forward), Some(wanted)) = (&open.forward, &asked.forward) else {
        panic!("the forward sink is not carried");
    };
    assert!(Arc::ptr_eq(forward, wanted), "the same sink");
}

/// A session that may still move into a worktree remembers how it was opened.
#[tokio::test]
async fn a_session_that_may_move_remembers_how_it_was_opened() {
    use crate::assemble::tests::{LEVELS, prepared_with};

    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let asked = every_option(Arc::default());
    let auto = LEVELS.replacen('{', r#"{"worktree": {"auto": true},"#, 1);
    let sessions = manager();
    let opened = sessions
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &dir, None),
            prepared_with(&dir, &auto),
            fresh(WorktreeChoice::Auto),
            asked.clone(),
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect("a session");

    let deferred = sessions
        .take_deferred(&opened.session)
        .expect("the registry")
        .expect("deferred");
    assert_opened_alike(&deferred.open, &asked);
    assert!(!deferred.unsaved);
}

/// Its replacement is opened the same way, in the worktree, on the model it
/// asks now.
#[test]
fn the_replacement_in_a_worktree_is_opened_like_the_session_it_replaces() {
    let asked = every_option(Arc::default());

    let opts = replacement(
        &deferred_as(&asked, false),
        Path::new("/trees/proj/fix"),
        "openai/gpt-5".to_owned(),
        Some("high"),
    );

    assert_eq!(opts.cwd.as_deref(), Some(Path::new("/trees/proj/fix")));
    assert_eq!(opts.model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(opts.worktree, WorktreeChoice::Off);
    assert!(!opts.unsaved);
    assert_opened_alike(&opts.open, &asked);
}

/// One that is not kept is not kept in the worktree either.
#[test]
fn the_replacement_of_an_unsaved_session_is_unsaved() {
    let deferred = deferred_as(&OpenOptions::default(), true);
    let opts = replacement(&deferred, Path::new("/trees/x"), String::new(), None);
    assert!(opts.unsaved);
}

/// A model switched before the first prompt may not take the level the session
/// was opened with, so the replacement does not insist on it: the level in
/// force is carried over once it is open.
#[test]
fn a_replacement_does_not_insist_on_an_effort_no_longer_in_force() {
    let asked = every_option(Arc::default());
    for in_force in [Some("low"), None] {
        let deferred = deferred_as(&asked, false);
        let opts = replacement(&deferred, Path::new("/trees/x"), String::new(), in_force);
        assert_eq!(opts.open.effort, None, "{in_force:?}");
        assert_eq!(opts.model, None, "a session that names no model asks none");
        assert_eq!(opts.open.params, asked.params);
    }
}

/// Each manager reads config under the command line it was given: nothing in
/// the process holds one for all of them.
#[test]
fn each_manager_reads_config_under_its_own_overrides() {
    let temp = tempfile::tempdir().expect("temp");
    let under = |level: &str| {
        let item = servo_agent_core::ConfigOverride::parse(&format!("tui.bash_verbosity={level}"))
            .expect("a well-formed override");
        Manager::new(ProjectConfigPolicy::RequireTrust, vec![item].into())
    };

    // Neither is the default level.
    let output = under("output");
    let description = under("description");

    assert_eq!(
        output.presentation(temp.path()).commands,
        servo_agent_plugin_sdk::CommandLevel::Output
    );
    assert_eq!(
        description.presentation(temp.path()).commands,
        servo_agent_plugin_sdk::CommandLevel::Description
    );
}

/// A session opened in a directory of its own, on a model nobody is asked.
async fn opened_session(sessions: &Manager, dir: &Path) -> Arc<dyn SessionHandle> {
    sessions
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), dir, None),
            crate::assemble::tests::prepared(dir),
            fresh(WorktreeChoice::Off),
            OpenOptions::headless(),
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect("a session")
        .session
}

/// A hint is a line of its own on a command line, so it is not folded into the
/// problem before the command line has had it.
#[tokio::test]
async fn a_refused_session_keeps_its_hint_apart_for_the_command_line() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let unopened = manager()
        .create_prepared(
            opening_in(SessionStore::new(dir.join("store")), &dir, None),
            crate::assemble::tests::prepared_with(&dir, &without_pdf()),
            fresh(WorktreeChoice::Off),
            pdf(),
            |_| panic!("nothing is prepared again"),
        )
        .await
        .expect_err("refused");

    let fail = unopened.into_fail();
    assert_eq!(
        fail.to_string(),
        "provider openai model gpt-5 is declared not to accept pdf input"
    );
    assert!(
        fail.message()
            .contains(servo_agent_core::PARTS_CAPABILITIES_HINT),
        "{fail:?}"
    );
}

/// The person can turn the setting on before the first prompt, so the deferral
/// is kept; it says the setting is off, which is why no hook is asked.
#[test]
fn auto_with_the_setting_off_is_deferred_as_off() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");

    let (_, deferred, _, _) = arranged(
        prepared_in(&dir, &dir),
        WorktreeChoice::Auto,
        None,
        false,
        &OpenOptions::default(),
        |_| panic!("nothing is prepared again"),
    )
    .expect("arranged");

    assert!(!deferred.expect("deferred").worktrees.auto());
}

/// Turning `worktree.auto` on or off before the first prompt decides where that
/// prompt goes; another setting reads nothing again.
#[tokio::test]
async fn a_worktree_setting_written_before_the_first_send_decides_it() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    for (now, was, key, moves) in [
        ("true", false, "worktree.auto", true),
        ("false", true, "worktree.auto", false),
        ("false", true, "worktree", false),
        ("false", true, "theme", true),
    ] {
        // An override beats every config file, so what is read again is this.
        let auto = servo_agent_core::ConfigOverride::parse(&format!("worktree.auto={now}"))
            .expect("an override");
        let sessions = Manager::new(ProjectConfigPolicy::RequireTrust, vec![auto].into());
        let opened = open_in(
            &sessions,
            &dir,
            Some(deferred(&dir, &dir.join("trees"), was)),
        )
        .await;

        sessions.resettle(&opened.session, key).expect("read again");

        let note = kept(sessions.before_first_send(&opened.session).await);
        // Outside a checkout, a session automatic placement applies to says why
        // it stays.
        assert_eq!(note.is_some(), moves, "{now} {was} {key}: {note:?}");
        sessions
            .close(opened.session, EndReason::Completed)
            .await
            .expect("closed");
    }
}

#[tokio::test]
async fn an_owner_reads_what_its_session_is_drawn_with_and_holds_its_background() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let sessions = manager();
    let session = opened_session(&sessions, &dir).await;
    let foreign: Arc<dyn SessionHandle> = Arc::new(Named(session.id()));

    let (_, tui) = sessions.style(&session).expect("built here");
    assert_eq!(tui.shown, Presentation::default());
    assert!(sessions.background(&session).is_some());
    assert!(sessions.log_failure(&session).is_none());

    assert!(
        sessions.style(&foreign).is_none(),
        "the same name is not the same session"
    );
    assert!(sessions.background(&foreign).is_none());
}

#[tokio::test]
async fn an_owner_ends_its_session_once_and_hears_how() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let sessions = manager();
    let session = opened_session(&sessions, &dir).await;

    let (stopping, unwritten) = sessions.end(&session, EndReason::Completed, None).await;
    assert_eq!(stopping, None);
    assert!(unwritten.is_none(), "{unwritten:?}");

    // It is over, whichever way it is ended again.
    let (stopping, unwritten) = sessions.end(&session, EndReason::Completed, None).await;
    assert!(stopping.is_none() && unwritten.is_none(), "{stopping:?}");
    assert_eq!(sessions.close(session, EndReason::Completed).await, Ok(()));
}

#[tokio::test]
async fn an_owner_waits_for_the_catalog_fetches_its_sessions_started() {
    let sessions = manager();
    let fetched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = fetched.clone();
    sessions.keep_refresh(tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        done.store(true, std::sync::atomic::Ordering::SeqCst);
    }));

    sessions.settle_refreshes().await;

    assert!(fetched.load(std::sync::atomic::Ordering::SeqCst));
}

/// A torn record is said when it is read, to whoever has somewhere to say it,
/// and not said a second time with the rest.
#[tokio::test]
async fn a_torn_log_is_told_to_an_owner_as_it_is_read() {
    use std::io::Write as _;
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    fn say(warning: &Warning) {
        SAID.lock()
            .expect("the lines")
            .push(warning.message.to_owned());
    }
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path().canonicalize().expect("canonical");
    let work = dir.to_str().expect("utf8");
    let (store, id) =
        crate::assemble::tests::stored_in(work, &dir, crate::assemble::tests::LEVELS, None).await;
    let log = dir
        .join("store/sessions")
        .join(id.to_string())
        .join("events.jsonl");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .expect("the log")
        .write_all(b"{\"seq\":")
        .expect("a torn record");
    let locked = store.lock_only(&id).expect("the lock");
    let prepared_dir = dir.clone();

    let opened = manager()
        .resume_opened(
            opening_in(store, &dir, Some(locked)),
            OpenOptions::headless(),
            First::default(),
            Some(say),
            move |_| {
                Ok(crate::assemble::tests::prepared_with(
                    &prepared_dir,
                    crate::assemble::tests::LEVELS,
                ))
            },
        )
        .await
        .expect("a resumed session");

    let said = SAID.lock().expect("the lines").clone();
    assert!(
        said.len() == 1 && said[0].contains("were dropped"),
        "{said:?}"
    );
    assert!(
        !opened
            .warnings
            .iter()
            .any(|line| line.message.contains("were dropped")),
        "{:?}",
        opened.warnings
    );
}

/// A manager holding what startup loaded for `dir`.
fn holding_a_load(dir: &std::path::Path) -> Manager {
    let sources = servo_agent_core::Sources::new(dir);
    let config = servo_agent_core::LoadedConfig::read(&sources).expect("a config");
    let manager = for_surface(None);
    manager
        .start_from(config, None)
        .expect("the plugins register");
    manager
}

#[test]
fn the_startup_load_is_handed_out_once() {
    let dir = tempfile::tempdir().expect("temp");
    let sessions = holding_a_load(dir.path());

    assert!(sessions.take_startup().is_some());
    assert!(
        sessions.take_startup().is_none(),
        "what follows reads the files"
    );
}

#[test]
fn a_config_edit_drops_the_startup_load() {
    let dir = tempfile::tempdir().expect("temp");
    let sessions = holding_a_load(dir.path());

    let refused = sessions.write_config(None, |_, _| Err(Fail::new("no", "no")));

    assert!(refused.is_err());
    assert!(sessions.take_startup().is_none());
}

#[test]
fn a_plugin_toggle_drops_the_startup_load() {
    let dir = tempfile::tempdir().expect("temp");
    let sessions = holding_a_load(dir.path());

    let refused = sessions.toggle(None, "no-such-plugin", false);

    assert!(refused.is_err());
    assert!(sessions.take_startup().is_none());
}

#[test]
fn a_toggle_of_a_trusted_project_walks_it_once() {
    crate::checkouts::toggled(
        "manager::tests::a_toggle_of_a_trusted_project_walks_it_once",
        0,
        || manager().toggle(None, "btw", false),
        |toggled| {
            assert!(toggled.result.expect("toggled").changed);
            assert_eq!(toggled.btw, Some(serde_json::json!({ "disabled": true })));
            assert_eq!(toggled.walks, 1);
        },
    );
}

#[test]
fn a_toggle_is_refused_when_the_project_changes_before_it_is_checked() {
    crate::checkouts::toggled(
        "manager::tests::a_toggle_is_refused_when_the_project_changes_before_it_is_checked",
        1,
        || manager().toggle(None, "btw", false),
        |toggled| {
            let refused = toggled.result.expect_err("the project changed");
            assert!(refused.message().contains("is not trusted"), "{refused}");
            assert_eq!(toggled.btw, None, "nothing was written");
        },
    );
}

#[test]
fn a_toggle_does_not_load_a_project_that_changed_after_it_was_checked() {
    crate::checkouts::toggled(
        "manager::tests::a_toggle_does_not_load_a_project_that_changed_after_it_was_checked",
        2,
        || manager().toggle(None, "btw", false),
        |toggled| {
            let refused = toggled.result.expect_err("the project changed");
            let message = refused.message();
            assert!(message.contains("is not trusted"), "{message}");
            assert!(message.contains("did not load again"), "{message}");
            let written = serde_json::json!({ "disabled": true });
            assert_eq!(toggled.btw, Some(written), "the check had passed");
        },
    );
}

/// A manager for a surface that brings back `resume`, if anything.
fn for_surface(resume: Option<ResumeTarget>) -> Manager {
    let frontend = "tui".to_owned();
    Manager::for_surface(Launch { frontend, resume }, Given::default())
}

/// A manager for a surface in the main checkout of `checkouts`, which has to ask.
fn asking(checkouts: &Checkouts) -> Manager {
    let manager = for_surface(None);
    let step = manager
        .settle_project(&checkouts.sources(&checkouts.main()))
        .expect("inspected");
    assert!(matches!(step, StartupStep::Ask(_)), "{step:?}");
    manager
}

/// The commands an answer hands the surface name the project's skill only when the plugins
/// were registered for a trusted project.
#[tokio::test]
async fn an_answer_takes_effect_in_the_same_start() {
    for (accept, walks) in [(true, 2), (false, 1)] {
        let checkouts = Checkouts::untrusted();
        let manager = asking(&checkouts);
        let before = checkouts.walked();

        let answer = manager.answer_startup(accept).await.expect("answered");

        let commands = answer
            .commands
            .expect("the commands of the plugins left on");
        assert!(answer.proceed);
        assert_eq!(
            commands
                .iter()
                .any(|command| command.name() == "from-project"),
            accept
        );
        assert_eq!(checkouts.walked().0 - before.0, walks, "accept: {accept}");
        let startup = manager
            .take_startup()
            .expect("what the first session opens with");
        assert!(has_project_skill(&startup.plugins) == accept);
        assert_eq!(startup.config.skipped().is_empty(), accept);
    }
}

#[tokio::test]
async fn an_answer_about_a_project_that_has_changed_is_refused() {
    let checkouts = Checkouts::untrusted();
    let manager = asking(&checkouts);

    checkouts.add_skill();
    let refused = manager.answer_startup(true).await.expect_err("changed");

    assert!(refused.to_string().contains("changed"), "{refused}");
    assert!(checkouts.store().roots().expect("roots").is_empty());
    let asked_with = manager.take_startup().expect("what the question waited on");
    assert!(!has_project_skill(&asked_with.plugins));
    assert!(!asked_with.config.skipped().is_empty());
    assert_eq!(manager.policy(), ProjectConfigPolicy::IgnoreUntrusted);
}
