use super::*;
use async_trait::async_trait;

/// A handle that can only say what the caller built it with: where its
/// session is, and which plugin's hooks, if any, have been turned off.
struct Rooted(Option<PathBuf>, Option<&'static str>);

#[async_trait]
impl SessionRef for Rooted {
    fn id(&self) -> SessionId {
        SessionId::from("sess_1")
    }
    fn depth(&self) -> u8 {
        0
    }
    fn dir(&self) -> Option<PathBuf> {
        self.0.clone()
    }
    fn hooks_active(&self, plugin: &str) -> bool {
        self.1 != Some(plugin)
    }
}

#[async_trait]
impl SessionOps for Rooted {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(crate::Error::Invalid("not here".to_owned()))
    }
}

#[async_trait]
impl SessionDriver for Rooted {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(crate::Error::Invalid("not here".to_owned()))
    }

    async fn send(&self, _input: crate::Input) -> Result<TurnId> {
        Err(crate::Error::Invalid("not here".to_owned()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(crate::Error::Invalid("not here".to_owned()))
    }
    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(crate::Error::Invalid("no turn".to_owned()))
    }
    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(crate::Error::Invalid("not here".to_owned()))
    }
}

#[test]
fn a_plugins_directory_is_named_under_the_session_directory() {
    let handle = Rooted(Some(PathBuf::from("/s/sessions/01J")), None);
    assert_eq!(
        handle.plugin_dir("checkpoints"),
        Some(PathBuf::from("/s/sessions/01J/plugins/checkpoints"))
    );
    assert_eq!(
        handle.plugin_dir("other"),
        Some(PathBuf::from("/s/sessions/01J/plugins/other")),
        "each plugin has its own"
    );
}

#[test]
fn a_handle_that_cannot_name_its_directory_names_no_plugin_directory() {
    assert_eq!(Rooted(None, None).dir(), None);
    assert_eq!(Rooted(None, None).plugin_dir("checkpoints"), None);
}

#[test]
fn a_handle_that_does_not_say_has_its_plugins_hooks_running() {
    let handle = Rooted(None, None);
    assert!(handle.hooks_active("checkpoints"));
    assert!(handle.hooks_active("anything"));
}

#[test]
fn a_handle_can_say_one_plugins_hooks_are_off_and_no_other() {
    let handle = Rooted(None, Some("checkpoints"));
    assert!(!handle.hooks_active("checkpoints"));
    assert!(handle.hooks_active("jobs"));
}

#[tokio::test]
async fn a_handle_has_no_pending_question_to_resolve() {
    let error = Rooted(None, None)
        .resolve_question(&QuestionId::from("q_1"), QuestionReply::Declined)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("cannot resolve question q_1"));
}

#[tokio::test]
async fn a_handle_that_knows_no_files_says_so() {
    let refused = Rooted(None, None).complete("src/").await.unwrap_err();
    assert_eq!(
        refused.message(),
        "this session handle cannot complete the name of a file"
    );
}

#[test]
fn reasoning_info_defaults_to_no_effort_and_no_levels() {
    let info = ReasoningInfo::default();
    assert_eq!(info.effort, None);
    assert!(info.supported.is_empty());
}

#[test]
fn all_lets_every_command_through() {
    assert!(CommandFilter::All.allows("hello"));
}

#[test]
fn only_names_the_commands_it_lets_through() {
    let filter = CommandFilter::Only(vec!["hello".to_owned()]);
    assert!(filter.allows("hello"));
    assert!(!filter.allows("job"));
}

#[test]
fn except_names_the_commands_it_holds_back() {
    let filter = CommandFilter::Except(vec!["job".to_owned()]);
    assert!(!filter.allows("job"));
    assert!(filter.allows("hello"));
}

#[test]
fn globs_let_through_what_a_pattern_names_and_a_bang_takes_away() {
    let filter = |globs: &[&str]| {
        CommandFilter::Globs(globs.iter().map(|glob| (*glob).to_owned()).collect())
    };
    for (globs, name, allowed) in [
        (vec!["mcp-*"], "mcp-github", true),
        (vec!["mcp-*"], "job", false),
        (vec!["job", "context"], "context", true),
        (vec!["*"], "agent", true),
        (vec!["*", "!agent"], "agent", false),
        (vec!["!agent", "*"], "job", true),
        (vec!["!mcp-*"], "job", false),
        (vec!["*-git*"], "mcp-github", true),
        (vec!["a*bc*c"], "abc", false),
        (vec!["a*bc*c"], "abcc", true),
        (vec!["mcp"], "mcp-github", false),
        (vec![], "job", false),
    ] {
        assert_eq!(filter(&globs).allows(name), allowed, "{globs:?} {name}");
    }
}

#[test]
fn a_child_spec_asks_the_default_role_until_told_otherwise() {
    let spec = ChildSpec::new("summarize this");
    assert_eq!(spec.model_role, ModelRole::Default);
    let summarizer = spec.with_model_role(ModelRole::Summarizer);
    assert_eq!(summarizer.model_role, ModelRole::Summarizer);
    assert_eq!(summarizer.model, None, "a role is not a named model");
}

#[test]
fn a_child_spec_offers_tools_until_told_not_to() {
    let spec = ChildSpec::new("read this");
    assert!(!spec.no_tools);
    let bare = spec.without_tools();
    assert!(bare.no_tools);
    assert_eq!(
        bare.commands,
        CommandFilter::All,
        "the filter is a separate wish"
    );
}

/// What a command or a hook needs of a handle: it answers for its session and
/// starts children, and has no way to drive one.
struct Hosted;

#[async_trait]
impl SessionRef for Hosted {
    fn id(&self) -> SessionId {
        SessionId::from("hosted")
    }
    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Hosted {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(crate::Error::Other("no children".to_owned()))
    }
}

#[test]
fn a_command_is_handed_a_handle_that_cannot_drive_its_session() {
    let invocation = crate::Invocation::new(Vec::new(), PathBuf::from("/work"))
        .with_session(std::sync::Arc::new(Hosted));
    assert_eq!(
        invocation.session.map(|session| session.id()),
        Some(SessionId::from("hosted"))
    );
}

#[test]
fn a_hook_is_handed_a_handle_that_cannot_drive_its_session() {
    let state = crate::hooks::SessionState::new();
    state.set_session_handle(Some(std::sync::Arc::new(Hosted)));
    let ctx = state.ctx(&SessionId::from("hosted"), "/work".as_ref(), "plugin");
    assert_eq!(
        ctx.session().map(|session| session.id()),
        Some(SessionId::from("hosted"))
    );
}

/// A handle that implements only what the traits require, which is how a
/// child's handle and most test stubs read.
struct Bare;

#[async_trait]
impl SessionRef for Bare {
    fn id(&self) -> SessionId {
        SessionId::from("bare")
    }
    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Bare {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(crate::Error::Other("no children".to_owned()))
    }
}

#[async_trait]
impl SessionDriver for Bare {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(crate::Error::Other("no asking".to_owned()))
    }

    async fn send(&self, _input: crate::Input) -> Result<TurnId> {
        Err(crate::Error::Other("no sending".to_owned()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(crate::Error::Other("no events".to_owned()))
    }
    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(crate::Error::Other("no snapshot".to_owned()))
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(crate::Error::Other("no turn".to_owned()))
    }
    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(crate::Error::Other("no models".to_owned()))
    }
}

/// A handle that knows no entries vouches for nothing, so a command that asks it
/// refuses.
#[test]
fn a_handle_that_knows_no_entries_allows_nothing_by_name() {
    assert!(!Bare.allowed_by_name(&["mcp-hub", "search"].map(str::to_owned)));
}

/// Running a command for a person is a frontend's call, so a handle that does
/// not drive a session says so instead of running anything: this is what keeps
/// a command's own handle, and a child's, from reaching it.
#[tokio::test]
async fn a_handle_that_does_not_drive_a_session_refuses_to_run_a_persons_command() {
    let refused = Bare
        .run_shell("echo hi")
        .await
        .expect_err("the default runs nothing");
    assert!(
        matches!(&refused, crate::Error::Other(message) if message.contains("cannot run a shell command")),
        "{refused:?}"
    );
}

/// A handle that keeps no queue says so for each thing a person can do with a message
/// that waits in one.
#[tokio::test]
async fn a_handle_with_no_queue_refuses_to_touch_a_message_in_it() {
    let id = QueueId::new("queue_1");
    let refused = [
        Bare.take_queued(&id).await.map(drop),
        Bare.drop_queued(&id).await,
        Bare.send_unsent(&id).await.map(drop),
    ];
    for refused in refused {
        let refused = refused.expect_err("the default does nothing").to_string();
        assert!(refused.contains("message queue_1"), "{refused}");
    }
}

#[test]
fn a_turn_outcome_names_no_plugin_until_told_one_stopped_it() {
    let outcome = TurnOutcome::new(TurnId::from("turn_1"), TurnReason::Completed, "done");
    assert_eq!(outcome.turn_id, TurnId::from("turn_1"));
    assert_eq!(outcome.reason, TurnReason::Completed);
    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.stopped_by, None);
}

#[test]
fn a_turn_outcome_says_which_plugin_stopped_it_and_why() {
    let stopped_by = StoppedBy::new(
        "budgeting".to_owned(),
        "budget reached: 2 of 2 requests".to_owned(),
    );
    let outcome = TurnOutcome::new(TurnId::from("turn_1"), TurnReason::Stopped, "")
        .with_stopped_by(stopped_by.clone());
    assert_eq!(outcome.reason, TurnReason::Stopped);
    assert_eq!(outcome.stopped_by, Some(stopped_by));
}

#[test]
fn a_child_spec_starts_with_every_command_and_the_default_depth() {
    let spec = ChildSpec::new("look at the tests");
    assert_eq!(spec.commands, CommandFilter::All);
    assert_eq!(spec.cwd, None);
    assert_eq!(spec.max_depth, DEFAULT_MAX_DEPTH);
    assert_eq!(spec.system_prompt, None);
    assert_eq!(spec.model, None);
}

/// A handle that never said it can fork answers with a refusal that says so,
/// rather than with a copy of itself that would write where it must not.
#[tokio::test]
async fn a_handle_that_cannot_fork_says_so() {
    let Err(error) = Bare.ephemeral_fork().await else {
        panic!("the default refuses");
    };
    assert!(
        matches!(&error, crate::Error::Invalid(message) if message.contains("cannot be forked")),
        "{error}"
    );
}

#[test]
fn a_child_spec_with_every_field_set_round_trips() {
    let mut spec = ChildSpec::new("look around")
        .with_system_prompt("be brief")
        .with_model("anthropic/claude")
        .with_model_role(ModelRole::Summarizer)
        .without_tools();
    spec.commands = CommandFilter::Only(vec!["job".to_owned()]);
    spec.cwd = Some(PathBuf::from("/repo"));
    spec.max_depth = 2;

    let text = serde_json::to_string(&spec).unwrap();

    assert_eq!(serde_json::from_str::<ChildSpec>(&text).unwrap(), spec);
}

#[test]
fn a_child_spec_without_a_task_is_refused() {
    let mut wire = serde_json::to_value(ChildSpec::new("t")).unwrap();
    wire.as_object_mut().unwrap().remove("task");

    let error = serde_json::from_value::<ChildSpec>(wire).unwrap_err();

    assert!(error.to_string().contains("task"), "{error}");
}

#[test]
fn a_default_child_spec_round_trips() {
    let spec = ChildSpec::new("");

    let text = serde_json::to_string(&spec).unwrap();

    assert_eq!(serde_json::from_str::<ChildSpec>(&text).unwrap(), spec);
}

fn streamed() -> Event {
    Event::transient(crate::protocol::TransientPayload::ModelDelta {
        req_id: crate::protocol::ReqId::from("req_1"),
        block: None,
        reasoning: None,
        text: Some("hi".to_owned()),
        tool_call_delta: None,
        opaque: None,
    })
}

#[test]
fn a_live_stream_item_crosses_as_data_with_the_time_it_was_queued() {
    let item = StreamItem::Event {
        event: Box::new(streamed()),
        queued_at_unix_us: Some(1_700_000_000_000_001),
    };

    let wire = serde_json::to_value(&item).unwrap();

    assert_eq!(wire["type"], "event");
    assert_eq!(wire["event"], serde_json::to_value(streamed()).unwrap());
    assert_eq!(wire["queued_at_unix_us"], 1_700_000_000_000_001_u64);
    match serde_json::from_value::<StreamItem>(wire).unwrap() {
        StreamItem::Event {
            event,
            queued_at_unix_us,
        } => {
            assert_eq!(*event, streamed());
            assert_eq!(queued_at_unix_us, Some(1_700_000_000_000_001));
        }
        other @ StreamItem::Lagged { .. } => panic!("read back as {other:?}"),
    }
}

#[test]
fn a_replayed_stream_item_says_nothing_about_a_queue() {
    let item = StreamItem::Event {
        event: Box::new(streamed()),
        queued_at_unix_us: None,
    };

    let wire = serde_json::to_value(&item).unwrap();

    assert!(
        !wire.as_object().unwrap().contains_key("queued_at_unix_us"),
        "{wire}"
    );
    assert!(matches!(
        serde_json::from_value::<StreamItem>(wire).unwrap(),
        StreamItem::Event {
            queued_at_unix_us: None,
            ..
        }
    ));
}

#[test]
fn a_lagged_stream_item_is_tagged_and_an_unknown_tag_is_refused() {
    let wire = serde_json::to_value(StreamItem::Lagged { dropped: 3 }).unwrap();
    assert_eq!(wire, serde_json::json!({"type": "lagged", "dropped": 3}));

    let error =
        serde_json::from_value::<StreamItem>(serde_json::json!({"type": "paused"})).unwrap_err();

    assert!(error.to_string().contains("paused"), "{error}");
}

fn reload_report() -> ReloadReport {
    let hash = "a".repeat(64);
    ReloadReport::new(
        crate::Sha256Hex::new(hash.clone()),
        crate::BlobRef::new(format!("sha256:{hash}")),
    )
}

#[test]
fn a_reload_report_is_data_that_round_trips() {
    let report = reload_report()
        .with_plugins(vec![crate::PluginRef::new("core".into(), "1.0.0".into())])
        .with_slash_commands(vec!["reload".to_owned()])
        .with_warnings(vec![crate::Warning::new("a warning", "do this")]);

    let wire = serde_json::to_value(&report).unwrap();

    assert_eq!(wire["system_prompt_sha256"], "a".repeat(64));
    assert_eq!(wire["plugins"][0]["id"], "core");
    assert_eq!(wire["slash_commands"], serde_json::json!(["reload"]));
    assert_eq!(
        wire["warnings"],
        serde_json::json!([{"message": "a warning", "hint": "do this"}])
    );
    let back: ReloadReport = serde_json::from_value(wire).unwrap();
    assert_eq!(format!("{back:?}"), format!("{report:?}"));
}

#[test]
fn a_new_reload_report_reports_nothing_beyond_its_prompt() {
    let report = reload_report();

    assert!(report.plugins.is_empty());
    assert!(report.slash_commands.is_empty());
    assert!(report.warnings.is_empty());
}

#[test]
fn a_reload_report_without_a_prompt_hash_is_refused() {
    let mut wire = serde_json::to_value(reload_report()).unwrap();
    wire.as_object_mut().unwrap().remove("system_prompt_sha256");

    let error = serde_json::from_value::<ReloadReport>(wire).unwrap_err();

    assert!(
        error.to_string().contains("system_prompt_sha256"),
        "{error}"
    );
}

/// A handle that cannot say how its session stands must not be read as one that is done.
#[test]
fn a_handle_that_cannot_say_claims_no_standing() {
    let handle: &dyn SessionRef = &Rooted(None, None);
    assert_eq!(handle.standing(), Standing::default());
}

#[test]
fn a_child_that_is_no_agent_takes_nothing_that_only_an_agent_has() {
    let spec = || ChildSpec::new("x");
    let child = spec()
        .with_system_prompt("p")
        .with_model("a/b")
        .without_tools()
        .with_cwd("/x")
        .with_max_depth(1);
    assert!(child.check_child().is_ok());
    let effort = ReasoningEffort::parse("high").unwrap();
    for refused in [
        spec().with_fork(true),
        spec().with_workspace(AgentWorkspace::Own),
        spec().with_read_only(true),
        spec().with_allow_unenforced_read_only(true),
        spec().with_effort(Some(effort)),
        spec().with_instructions(Some("i".to_owned())),
        spec().with_skills(vec!["s".to_owned()]),
        spec().with_brief(AgentBrief::new("b", Vec::new())),
        spec().with_label(Some("l".to_owned())),
        spec().with_max_running(Some(1)),
        spec().with_job(Some("1".to_owned())),
        spec().with_step(Some("s#1".to_owned())),
    ] {
        let error = refused.check_child().unwrap_err().to_string();
        assert!(error.contains("only an agent can have"), "{error}");
        assert!(refused.check_agent().is_ok(), "{refused:?}");
    }
}

#[test]
fn an_agent_is_refused_two_things_that_exclude_each_other() {
    let copy = ChildSpec::new("x").with_fork(true);
    for own in [
        copy.clone().with_model("a/b"),
        copy.clone().with_system_prompt("p"),
        copy.clone().with_instructions(Some("i".to_owned())),
        copy.with_skills(vec!["s".to_owned()]),
    ] {
        let error = own.check_agent().unwrap_err().to_string();
        assert!(
            error.contains("a copy of this conversation keeps"),
            "{error}"
        );
    }
    let shared = AgentWorktree::new("/src", "agents/x", "abc", None).with_shared(true);
    let reads = ChildSpec::new("x").with_read_only(true);
    let own = reads.clone().with_workspace(AgentWorkspace::Own);
    assert!(own.check_agent().is_err());
    let of_a_run = reads.with_workspace(AgentWorkspace::Shared(shared));
    assert!(of_a_run.check_agent().is_ok());
}

/// An agent is opened from its record, the first time too, so what is lost on the way there
/// and back is lost for good.
#[test]
fn an_agent_comes_back_from_its_record_as_it_was_asked_for() {
    let shared = AgentWorktree::new("/src", "agents/x", "abc", None).with_shared(true);
    let limits = SpendLimits {
        requests: Some(3),
        ..SpendLimits::default()
    };
    let mut asked = ChildSpec::new("look")
        .with_system_prompt("prompt")
        .with_model("a/b")
        .with_model_role(ModelRole::Summarizer)
        .without_tools()
        .with_commands(CommandFilter::Globs(vec!["job".to_owned()]))
        .with_cwd("/work")
        .with_max_depth(2)
        .with_instructions(Some("be brief".to_owned()))
        .with_skills(vec!["review".to_owned()])
        .with_effort(Some(ReasoningEffort::parse("high").unwrap()))
        .with_definition(Some(AgentDefinition::new(
            "critic",
            crate::Sha256Hex::new("00"),
        )))
        .with_fork(true)
        .with_workspace(AgentWorkspace::Shared(shared))
        .with_read_only(true)
        .with_limits(limits)
        .with_max_running(Some(4))
        .with_step(Some("Test#3".to_owned()));
    let record = asked.record(Some(&["job".to_owned()]), |text| text.to_uppercase());
    assert_eq!(record.task, "LOOK");
    assert_eq!(
        record.granted.as_deref(),
        Some(["job".to_owned()].as_slice())
    );

    asked.task = "again".to_owned();
    asked.system_prompt = Some("PROMPT".to_owned());
    asked.instructions = Some("BE BRIEF".to_owned());
    asked.skills = vec!["REVIEW".to_owned()];
    asked.step = Some("TEST#3".to_owned());
    assert_eq!(ChildSpec::recorded(&record, "again".to_owned()), asked);
}
