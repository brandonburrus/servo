use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::testing::{FakeManager, FakeSession};
use servo_agent_sdk::{
    CommittedPayload, ConfigAdmin, ConfigApply, ConfigChange, ConfigEntry, Error, FrontendHost,
    PermissionAnswer, PermissionCause, PermissionItem, PermissionMode, PermissionModeSource,
    PermissionPattern, PermissionReport, PermissionVerdict, ProjectMode, Result, SessionDriver,
    SessionHandle, SessionRef, SessionSnapshot, StreamItem, ThemeAdmin, ThemeList, Transcript,
};

use super::super::*;
use crate::app::Block;
use crate::frontend::tests::switch;
use crate::history::History;

/// How a write to the config file goes.
enum Write {
    Works,
    /// The write of this key fails.
    Fails(&'static str),
    /// Every write waits here first.
    Waits(Arc<tokio::sync::Notify>),
    Panics,
}

struct Config {
    write: Write,
    written: Mutex<Vec<(String, String)>>,
}

impl Config {
    fn new(write: Write) -> Arc<Self> {
        Arc::new(Self {
            write,
            written: Mutex::default(),
        })
    }

    fn written(&self) -> Vec<(String, String)> {
        self.written.lock().expect("not poisoned").clone()
    }
}

#[async_trait]
impl ThemeAdmin for Config {
    async fn themes(&self) -> Result<ThemeList> {
        Ok(ThemeList::default())
    }

    async fn theme(&self, name: &str) -> Result<Theme> {
        Err(Error::Invalid(format!("no theme is named {name}")))
    }
}

#[async_trait]
impl ConfigAdmin for Config {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Ok(Vec::new())
    }

    async fn config_get(&self, _: &str) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }

    async fn config_set(&self, _: &str, _: &str) -> Result<ConfigChange> {
        Err(Error::Invalid(
            "an answer is written for its session".into(),
        ))
    }

    async fn config_unset(&self, _: &str) -> Result<ConfigChange> {
        Err(Error::Invalid("nothing is unset".into()))
    }

    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        match &self.write {
            Write::Works => {}
            Write::Fails(bad) if key == *bad => {
                return Err(Error::Other("the file is not valid JSON".into()));
            }
            Write::Fails(_) => {}
            Write::Waits(gate) => gate.notified().await,
            Write::Panics => panic!("the writer fell over"),
        }
        self.written
            .lock()
            .expect("not poisoned")
            .push((key.to_owned(), value.to_owned()));
        Ok(ConfigChange::new(key, ConfigApply::Reload).with_changed(true))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        _: &str,
    ) -> Result<ConfigChange> {
        Err(Error::Invalid("nothing is unset".into()))
    }
}

fn fold(events: Vec<servo_agent_sdk::Event>) -> SessionSnapshot {
    Transcript::from_events(events).into_snapshot()
}

fn host(config: Option<Arc<Config>>) -> FrontendHost {
    let host = FrontendHost::new(Arc::new(FakeManager::new(fold)));
    match config {
        Some(config) => host.with_config(config),
        None => host,
    }
}

fn shared(config: Option<Arc<Config>>) -> Shared {
    Shared::detached_with(
        App::new("a/model".to_owned(), History::at(None)),
        host(config),
    )
}

/// The surface as the loop holds it, over a session a test keeps a hand on.
async fn attended<'a>(
    session: &'a mut Arc<dyn SessionHandle>,
    config: Option<Arc<Config>>,
) -> Attended<'a> {
    let stream = session.subscribe(None).await.expect("a stream");
    Attended {
        shared: Arc::new(shared(config.clone())),
        caps: Capabilities::of(&host(config)),
        signals: Arc::new(Signals::raised()),
        stream,
        over: false,
        followed: false,
        reaching: Default::default(),
        said_of_it: None,
        gives_up: false,
        fell: None,
        chosen: None,
        monitor: Monitor::default(),
        running: None,
        reply: Reply::default(),
        agents: crate::agents::Watch::default(),
        cost: crate::cost::Watch::default(),
        usage: crate::usage::Watch::default(),
        diff: crate::diff::Watch::default(),
        upkeep: Default::default(),
        choosing: crate::sessions::Watch::default(),
        offers: Offers::default(),
        reading: super::super::Reading::default(),
        files: Asking::default(),
        numbers: Asking::default(),
        resolving: None,
        elsewhere: Elsewhere::default(),
        contributed: Contributed::default(),
        branch: crate::frontend::BranchRead::default(),
        leaving: None,
        parting: None,
        pressed: None,
        refused: None,
        stopped: false,
        enter_again: false,
        listening: Listening::default(),
        telling: Telling::default(),
        dirty: false,
        arrived: false,
        resized: false,
        session,
    }
}

/// A session with one question waiting, about `suggested` globs.
fn asking(suggested: &[&str]) -> Arc<FakeSession> {
    let session = FakeSession::new(fold);
    let cause = PermissionCause::mode(PermissionMode::Manual, None);
    session.commit(CommittedPayload::PermissionRequested {
        permission_id: "perm_1".into(),
        call_id: None,
        line: "x".to_owned(),
        items: suggested
            .iter()
            .map(|glob| {
                PermissionItem::command(
                    glob.split(' ').map(|word| Some(word.to_owned())).collect(),
                    PermissionVerdict::Ask,
                    cause.clone(),
                )
                .suggesting(*glob)
            })
            .collect(),
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
    });
    Arc::new(session)
}

fn patterns(globs: &[&str]) -> Vec<PermissionPattern> {
    globs
        .iter()
        .map(|glob| PermissionPattern::command(*glob))
        .collect()
}

fn always(globs: &[&str]) -> Action {
    Action::ResolvePermission("perm_1".into(), PermissionAnswer::Always(patterns(globs)))
}

/// What went wrong and what to do about it, as the transcript shows it.
fn said(shared: &Shared) -> Vec<(String, String)> {
    shared
        .app()
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Warning { message, hint } => Some((message.clone(), hint.clone())),
            Block::Failure { problem, hint } => Some((problem.clone(), hint.clone())),
            _ => None,
        })
        .collect()
}

/// Wait for every write, taking each in as the loop does.
async fn saved(attended: &mut Attended<'_>) {
    while let Some(landed) = attended.monitor.calls.next().await {
        attended.land(landed);
    }
}

#[tokio::test]
async fn an_answer_reaches_the_question_it_is_for() {
    let fake = asking(&["git push"]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    attended
        .act(Action::ResolvePermission(
            "perm_1".into(),
            PermissionAnswer::Once,
        ))
        .await
        .expect("answered");
    assert_eq!(
        fake.resolved_permissions(),
        [("perm_1".into(), PermissionAnswer::Once)]
    );
    assert!(said(&attended.shared).is_empty());
    assert!(attended.dirty);
}

#[tokio::test]
async fn an_answer_nobody_waits_for_is_reported() {
    let fake = asking(&["git push"]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    attended
        .act(Action::ResolvePermission(
            "perm_0".into(),
            PermissionAnswer::Once,
        ))
        .await
        .expect("carried on");
    let said = said(&attended.shared);
    assert!(
        said[0].0.contains("no permission perm_0 is pending"),
        "{said:?}"
    );
    assert!(said[0].1.contains("no longer pending"), "{said:?}");
}

/// The box is gone by the time the session refuses an answer, so a question that is
/// still open would hold its call for good.
#[tokio::test]
async fn an_answer_the_session_does_not_take_becomes_a_refusal() {
    let fake = asking(&["git push"]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    attended
        .act(Action::ResolvePermission(
            "perm_1".into(),
            PermissionAnswer::Session(Vec::new()),
        ))
        .await
        .expect("carried on");
    assert_eq!(
        fake.resolved_permissions(),
        [("perm_1".into(), PermissionAnswer::deny(None))]
    );
    assert_eq!(said(&attended.shared).len(), 1);
}

#[tokio::test]
async fn always_writes_each_entry_and_then_answers() {
    let fake = asking(&["git push", "npm \"ci\""]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let config = Config::new(Write::Works);
    let mut attended = attended(&mut session, Some(Arc::clone(&config))).await;
    let globs = ["git push", "npm \"ci\""];
    attended.act(always(&globs)).await.expect("answered");
    saved(&mut attended).await;
    assert_eq!(
        config.written(),
        [
            (
                r#"permissions.commands."git push""#.to_owned(),
                "allow".to_owned()
            ),
            (
                r#"permissions.commands."npm \"ci\"""#.to_owned(),
                "allow".to_owned()
            ),
        ]
    );
    assert_eq!(
        fake.resolved_permissions(),
        [("perm_1".into(), PermissionAnswer::Always(patterns(&globs)))]
    );
    assert!(said(&attended.shared).is_empty());
}

/// The line still runs, the answer holds for the session, and the person is told
/// why it is not in the config.
#[tokio::test]
async fn a_failed_write_answers_for_the_session_and_says_why() {
    for write in [
        Some(Write::Fails(r#"permissions.commands."npm ci""#)),
        Some(Write::Panics),
        None,
    ] {
        let (config, why) = match write {
            Some(Write::Panics) => (Some(Config::new(Write::Panics)), "the writer fell over"),
            Some(write) => (Some(Config::new(write)), "the file is not valid JSON"),
            None => (None, "cannot write the config"),
        };
        let fake = asking(&["git push", "npm ci"]);
        let mut session: Arc<dyn SessionHandle> = fake.clone();
        let mut attended = attended(&mut session, config).await;
        attended
            .act(always(&["git push", "npm ci"]))
            .await
            .expect("answered");
        saved(&mut attended).await;
        assert_eq!(
            fake.resolved_permissions(),
            [(
                "perm_1".into(),
                PermissionAnswer::Session(patterns(&["git push", "npm ci"]))
            )],
            "{why}"
        );
        let said = said(&attended.shared);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].0.contains(why), "{said:?}");
        assert!(said[0].0.contains("for this session"), "{said:?}");
        assert!(said[0].1.contains("permissions.commands"), "{said:?}");
    }
}

/// An entry already in the file stays there, and is not passed over.
#[tokio::test]
async fn a_write_that_fails_part_way_names_what_was_added() {
    let fake = asking(&["git push", "npm ci"]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let config = Config::new(Write::Fails(r#"permissions.commands."npm ci""#));
    let mut attended = attended(&mut session, Some(config)).await;
    attended
        .act(always(&["git push", "npm ci"]))
        .await
        .expect("answered");
    saved(&mut attended).await;
    let said = said(&attended.shared);
    assert!(said[0].0.contains("\"npm ci\""), "{said:?}");
    assert!(said[0].1.contains("\"git push\" was added"), "{said:?}");
}

/// Whoever was quicker may have refused it.
#[tokio::test]
async fn always_writes_nothing_for_a_question_that_has_another_answer() {
    let fake = asking(&["git push"]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let config = Config::new(Write::Works);
    let mut attended = attended(&mut session, Some(Arc::clone(&config))).await;
    fake.resolve_permission(&"perm_1".into(), PermissionAnswer::deny(None))
        .await
        .expect("another surface was quicker");
    attended
        .act(always(&["git push"]))
        .await
        .expect("carried on");
    saved(&mut attended).await;
    assert!(config.written().is_empty(), "{:?}", config.written());
    assert_eq!(fake.resolved_permissions().len(), 1);
    let said = said(&attended.shared);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].0.contains("no permission perm_1 is pending"),
        "{said:?}"
    );
    assert!(said[0].1.contains("no longer pending"), "{said:?}");
}

/// The loop goes on reading keys and events while a slow disk writes.
#[tokio::test]
async fn writing_the_config_does_not_hold_the_loop() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let fake = asking(&["git push"]);
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let config = Config::new(Write::Waits(Arc::clone(&gate)));
    let mut attended = attended(&mut session, Some(config)).await;
    tokio::time::timeout(Duration::from_secs(5), attended.act(always(&["git push"])))
        .await
        .expect("the action returns while the write waits")
        .expect("answered");
    tokio::task::yield_now().await;
    assert!(fake.resolved_permissions().is_empty(), "written first");
    gate.notify_one();
    saved(&mut attended).await;
    assert_eq!(fake.resolved_permissions().len(), 1);
}

#[tokio::test]
async fn the_mode_key_moves_the_session_and_the_status_row_together() {
    let report = PermissionReport::default();
    let fake = Arc::new(FakeSession::new(fold).with_permissions(report));
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    for mode in PermissionMode::MODES.map(PermissionMode::next) {
        attended
            .act(Action::CyclePermissions)
            .await
            .expect("changed");
        assert_eq!(fake.permissions().await.expect("a report").mode, mode);
        assert_eq!(attended.shared.app().mode, mode);
    }
}

#[tokio::test]
async fn a_mode_that_cannot_be_changed_is_reported_and_stays() {
    let fake = Arc::new(FakeSession::new(fold));
    fake.refusing_permissions("the session log could not be written");
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    attended
        .act(Action::CyclePermissions)
        .await
        .expect("carried on");
    let said = said(&attended.shared);
    assert!(said[0].0.contains("could not be written"), "{said:?}");
    assert!(!said[0].1.is_empty(), "{said:?}");
    assert_eq!(attended.shared.app().mode, PermissionMode::All);
}

fn project_asks_for_manual() -> PermissionReport {
    let mut report = PermissionReport::default();
    report.project_mode = Some(ProjectMode::new(PermissionMode::Manual, ".servo.json"));
    report
}

/// The event names the mode alone, so the session is asked for the project's again.
#[tokio::test]
async fn a_mode_change_that_arrives_brings_the_projects_mode_with_it() {
    let fake = Arc::new(FakeSession::new(fold).with_permissions(project_asks_for_manual()));
    fake.set_permission_mode(PermissionMode::Manual)
        .await
        .expect("changed");
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    attended.refresh_permissions();
    assert_eq!(attended.shared.app().project_mode, None);

    fake.set_permission_mode(PermissionMode::All)
        .await
        .expect("changed");
    let changed: Vec<StreamItem> = drain(&mut attended.stream);
    assert_eq!(changed.len(), 1);
    for item in changed {
        attended.fold(item);
    }
    let app = attended.shared.app();
    assert_eq!(app.mode, PermissionMode::All);
    assert_eq!(app.project_mode, Some(PermissionMode::Manual));
}

#[tokio::test]
async fn a_switch_shows_the_mode_of_the_session_it_opened() {
    let old = Arc::new(FakeSession::new(fold));
    let next = Arc::new(FakeSession::new(fold).with_permissions(project_asks_for_manual()));
    let shared = Arc::new(shared(None));
    let mut session: Arc<dyn SessionHandle> = old.clone();
    let caps = Capabilities::of(&host(None));
    let _stream = switch(
        &shared,
        &mut session,
        next.clone(),
        &caps,
        &mut Monitor::default(),
    )
    .await
    .expect("switched");
    assert_eq!(session.id(), next.id());
    assert_eq!(
        shared.app().project_mode,
        Some(PermissionMode::Manual),
        "asked before the first frame, since a new session has no log to say"
    );
}

fn screen(shared: &Shared) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut terminal = Terminal::new(TestBackend::new(90, 30)).expect("terminal");
    let mut settled = crate::view::Settled::default();
    let mut app = shared.app();
    terminal
        .draw(|frame| {
            settled = crate::view::draw(frame, &crate::view::View::from(&*app));
        })
        .expect("draw");
    app.settle(settled);
    // Nothing is left to read in a test, which the loop would find as it waits.
    app.caught_up();
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// Fold what the session said since, draw, and press `keys` the way the loop does.
async fn step(attended: &mut Attended<'_>, keys: &[KeyCode]) -> String {
    for item in drain(&mut attended.stream) {
        attended.fold(item);
    }
    let drawn = screen(&attended.shared);
    for key in keys {
        if *key == KeyCode::Enter {
            // As long as the box has to stand before it is answered.
            tokio::time::sleep(crate::app::SETTLE).await;
        }
        let action = pressed(&attended.shared, KeyEvent::new(*key, KeyModifiers::NONE));
        attended.act(action).await.expect("the loop carries on");
        screen(&attended.shared);
    }
    saved(attended).await;
    drawn
}

/// The whole way round: a call waits, the owner allows its command for the session,
/// the call runs, a second one is refused with a reason, and the session's report,
/// which `/permissions` prints, holds what is left standing.
#[tokio::test]
async fn an_owner_allows_one_call_for_the_session_and_refuses_the_next() {
    let ask = |id: &str, line: &str| CommittedPayload::PermissionRequested {
        permission_id: id.into(),
        call_id: Some(format!("call_{id}").as_str().into()),
        line: line.to_owned(),
        items: vec![
            PermissionItem::command(
                line.split(' ').map(|word| Some(word.to_owned())).collect(),
                PermissionVerdict::Ask,
                PermissionCause::mode(PermissionMode::Manual, None),
            )
            .at(0, line.len())
            .suggesting(line.split(' ').take(2).collect::<Vec<_>>().join(" ")),
        ],
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
    };
    let fake = Arc::new(FakeSession::new(fold));
    fake.set_permission_mode(PermissionMode::Manual)
        .await
        .expect("changed");
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    attended.refresh_permissions();

    fake.commit(ask("1", "npm test -- --watch"));
    let asked = step(
        &mut attended,
        &[KeyCode::Down, KeyCode::Down, KeyCode::Enter, KeyCode::Enter],
    )
    .await;
    assert!(asked.contains("Run this command?"), "{asked}");
    assert!(asked.contains("Asked by permission mode manual"), "{asked}");
    assert_eq!(attended.shared.app().mode, PermissionMode::Manual);

    fake.commit(ask("2", "git push origin main"));
    let mut keys = vec![KeyCode::Tab];
    keys.extend("no".chars().map(KeyCode::Char));
    keys.push(KeyCode::Enter);
    let after = step(&mut attended, &keys).await;
    assert!(
        after.contains("✦ Allowed for this session: npm test"),
        "{after}"
    );
    assert_eq!(
        fake.resolved_permissions(),
        [
            (
                "1".into(),
                PermissionAnswer::Session(patterns(&["npm test"]))
            ),
            ("2".into(), PermissionAnswer::deny(Some("no".to_owned()))),
        ]
    );
    let done = step(&mut attended, &[]).await;
    assert!(!done.contains("Run this command?"), "{done}");

    let standing = fake.permissions().await.expect("a report");
    assert_eq!(standing.answers, patterns(&["npm test"]));
    assert_eq!(standing.mode_source, PermissionModeSource::Session);
}

/// No line is released while a question is up, so the loop does not stop to hear how the
/// line ahead ended: the wait would hold back the keys that answer the question.
#[tokio::test]
async fn a_question_that_is_up_is_not_kept_waiting_on_a_held_line() {
    let turn = servo_agent_sdk::testing::FakeTurn::new("go", "done");
    let fake = Arc::new(FakeSession::with_script(fold, [turn]));
    // At rest, which a session that has ended no turn is not said to be.
    fake.send(servo_agent_sdk::Input::new("go".to_owned()))
        .await
        .expect("sent");
    fake.finish_turn();
    let mut session: Arc<dyn SessionHandle> = fake.clone();
    let mut attended = attended(&mut session, None).await;
    {
        let mut app = attended.shared.app();
        for text in ["one", "two"] {
            app.waiting.push(crate::held::Line {
                draft: crate::input::Draft {
                    text: text.to_owned(),
                    ..crate::input::Draft::default()
                },
                alternate: false,
            });
        }
        let _ = app.waiting.next(true);
    }
    fake.commit(CommittedPayload::PermissionRequested {
        permission_id: "1".into(),
        call_id: None,
        line: "npm test".to_owned(),
        items: Vec::new(),
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
    });
    for item in drain(&mut attended.stream) {
        attended.fold(item);
    }
    assert!(attended.shared.app().waiting.unsaid());
    assert!(attended.at_rest());

    let began = tokio::time::Instant::now();
    assert!(!attended.release().await.expect("the loop carries on"));
    assert!(began.elapsed() < QUIET, "{:?}", began.elapsed());
}
