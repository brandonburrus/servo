//! Every `#[non_exhaustive]` data type a plugin or a host builds is still
//! buildable from outside the SDK, which this test crate is.

use std::path::PathBuf;

use servo_agent_plugin_sdk::protocol::Change;
use servo_agent_plugin_sdk::{
    ApprovalPolicy, ApprovalReport, BackgroundState, BackgroundStatus, BackgroundUnverified,
    BackgroundWakeEvent, BashArgs, BashCall, CallId, CommandSpec, ConfigApply, ConfigChange,
    ConfigEntry, ConfigScope, ContextEntry, ContextInfo, ElicitationRequest, ExecutorContext,
    ExitStatus, ExternalCommand, FrontendStart, HookListing, InstructionSource, Listing, ModelInfo,
    ModelRef, NetworkDenial, NetworkMode, NetworkPolicy, OpenOptions, PluginAdornmentListing,
    PluginApply, PluginContributionsListing, PluginError, PluginListing, PluginPromptListing,
    PluginRuntimeView, PluginStatusListing, PluginToggle, PluginWarning, Presentation,
    PromptAdornmentEnv, PromptAdornmentSlot, ProviderEndpoint, ReadScope, ReasoningInfo, Redaction,
    SecretEntry, SecretError, SessionView, SettingChange, SettingEdit, SettingEditReport,
    SettingsLayer, SpawnSpec, StartupAnswer, StreamRedaction, SubmitWhileRunning, Summary,
    ThemeEntry, ThemeList, WorktreeRemoved,
};

#[test]
fn admin_listings_are_built_from_their_required_fields() {
    let listing = PluginListing::new("alpha", "1.0.0", "a plugin");
    assert!(!listing.enabled && !listing.required && !listing.owns_frontend);
    assert_eq!(listing.contributions, PluginContributionsListing::default());

    let contributions = PluginContributionsListing::default()
        .with_hooks(vec![HookListing::new("session.start", "late")])
        .with_prompts(vec![PluginPromptListing::new("block", 10)])
        .with_prompt_adornments(vec![PluginAdornmentListing::new(
            "jobs",
            PromptAdornmentSlot::AboveRight,
            5,
        )])
        .with_statuses(vec![PluginStatusListing::new("waiting", 2)])
        .with_commands(vec!["run".to_owned()]);
    let listing = listing
        .with_enabled(true)
        .with_required(true)
        .with_owns_frontend(true)
        .with_contributions(contributions);
    assert!(listing.enabled && listing.required && listing.owns_frontend);
    assert_eq!(listing.contributions.hooks[0].phase, "late");
    assert_eq!(listing.contributions.prompts[0].order, 10);
    assert_eq!(listing.contributions.prompt_adornments[0].id, "jobs");
    assert_eq!(listing.contributions.statuses[0].priority, 2);

    let toggle = PluginToggle::new(listing, PluginApply::Reload);
    assert_eq!(
        (toggle.config_path.as_deref(), toggle.changed),
        (None, false)
    );
    let toggle = toggle
        .with_config_path(Some("/h/config.json".to_owned()))
        .with_changed(true);
    assert_eq!(toggle.config_path.as_deref(), Some("/h/config.json"));
    assert!(toggle.changed);

    let view = PluginRuntimeView::default().with_executor(Some("host".to_owned()));
    assert_eq!(
        (view.executor.as_deref(), view.provider_api),
        (Some("host"), None)
    );
}

#[test]
fn admin_settings_are_built_from_their_required_fields() {
    assert_eq!(ConfigEntry::new("bash", serde_json::json!(1)).value, 1);
    let change = ConfigChange::new("bash.timeout", ConfigApply::Reload);
    assert_eq!(
        (change.config_path.as_deref(), change.changed),
        (None, false)
    );
    assert!(change.with_changed(true).changed);

    let theme = ThemeEntry::new("dusk").with_path(Some(PathBuf::from("/t.json")));
    assert_eq!(theme.error, None);
    let themes = ThemeList::default().with_entries(vec![theme]);
    assert_eq!((themes.entries.len(), themes.overridden_by), (1, None));

    let edit = SettingEdit::new(
        "mcp",
        vec!["servers".to_owned()],
        SettingChange::Remove,
        ConfigScope::User,
    );
    assert_eq!(edit.file, None);
    assert!(!SettingEditReport::new("/h/config.json").changed);
}

#[test]
fn manager_types_are_built_from_their_required_fields() {
    assert!(
        Listing::default()
            .with_warnings(vec![servo_agent_plugin_sdk::Warning::new("w", "do this")])
            .entries
            .is_empty()
    );

    let open = OpenOptions::headless().with_asks(true);
    assert!(open.asks && !open.owner_questions);

    let presentation = Presentation::default()
        .with_submit_while_running(SubmitWhileRunning::default())
        .with_editing_mode(servo_agent_plugin_sdk::EditingMode::default())
        .with_notifications(
            servo_agent_plugin_sdk::Notifications::default()
                .with_method(servo_agent_plugin_sdk::NotifyMethod::Auto)
                .with_needs_you(true)
                .with_error(true)
                .with_finished(true)
                .with_min_work_s(30),
        );
    assert_eq!(presentation, Presentation::default());

    let answer = StartupAnswer::proceed()
        .with_warnings(vec![servo_agent_plugin_sdk::Warning::new("w", "do this")])
        .with_presentation(Some(presentation));
    assert_eq!(
        answer.warnings,
        [servo_agent_plugin_sdk::Warning::new("w", "do this")]
    );
    assert!(answer.commands.is_none() && answer.presentation.is_some());

    let removed = WorktreeRemoved::new("/w");
    assert!(removed.branch.is_none() && !removed.branch_deleted);
    let removed = removed
        .with_branch(Some("servo/fix".to_owned()))
        .with_kept_because(Some("unmerged".to_owned()));
    assert_eq!(removed.kept_because.as_deref(), Some("unmerged"));
}

#[test]
fn context_and_hook_views_are_built_from_their_required_fields() {
    let entry = ContextEntry::new("msg_1", "user", 5);
    assert_eq!(
        (entry.role.as_ref(), entry.bytes, entry.steered),
        ("user", 5, false)
    );

    let info = ContextInfo::default()
        .with_entries(vec![entry.with_steered(true)])
        .with_summarizer_limit(Some(10))
        .with_prompt_cache(true);
    assert!(info.entries[0].steered && info.prompt_cache && !info.rejected_for_length);
    assert_eq!((info.limit, info.summarizer_limit), (None, Some(10)));

    let view = SessionView::default()
        .with_model(Some(ModelRef::new("local", "qwen")))
        .with_depth(1);
    assert_eq!(view.model.map(|model| model.model), Some("qwen".to_owned()));
    assert_eq!((view.depth, view.api), (1, None));

    let summary = Summary::new(Vec::new(), "gist");
    assert!(summary.ids.is_empty() && summary.text == "gist");
}

#[test]
fn session_reports_are_built_from_their_required_fields() {
    let reasoning = ReasoningInfo::default().with_supported(vec!["low".to_owned()]);
    assert_eq!((reasoning.effort, reasoning.supported.len()), (None, 1));

    let approval = ApprovalReport::new(ApprovalPolicy::Never);
    assert!(!approval.asks && approval.roots.is_empty() && approval.hosts.is_empty());
    assert!(approval.with_asks(true).asks);

    assert_eq!(ModelInfo::new("p", "m", "chat").api, "chat");
}

#[test]
fn execution_types_are_built_from_their_required_fields() {
    let spec = SpawnSpec::new("bash", "/w")
        .with_args(vec!["-c".to_owned()])
        .with_command_id(Some("job".to_owned()));
    assert!(spec.env.is_empty() && spec.grant.is_none());
    assert_eq!(
        (spec.args.len(), spec.command_id.as_deref()),
        (1, Some("job"))
    );

    let exit = ExitStatus::new(None, Some(9));
    assert!(!exit.success());
    assert!(ExitStatus::new(Some(0), None).success());

    let denial = NetworkDenial::new("example.com", 443, "blocked", 7);
    assert!(denial.session_id.is_none() && denial.command_id.is_none());

    let policy = NetworkPolicy::default().with_mode(NetworkMode::Open);
    assert!(policy.allow.is_empty() && policy.deny.is_empty());

    let context = ExecutorContext::new("/w", None, None, None, "/tmp")
        .with_policy(policy)
        .with_read_deny(Vec::new())
        .with_audit_path(Some(PathBuf::from("/a.jsonl")));
    assert_eq!(context.policy.mode, NetworkMode::Open);
    assert!(context.read_deny.is_empty() && context.audit.is_none());
    assert_eq!(context.reads, ReadScope::Open);
    let context = context.with_reads(ReadScope::Only(vec![PathBuf::from("/data")]));
    assert_ne!(context.reads, ReadScope::Open);
}

#[test]
fn job_and_failure_records_are_built_from_their_required_fields() {
    let status = BackgroundStatus::new(BackgroundState::Running, "/tmp/1.log", 100);
    assert!(!status.truncated && status.ended_at_ms.is_none() && status.unverified.is_none());
    let status = status.with_truncated(true).with_ended_at_ms(Some(200));
    assert_eq!((status.truncated, status.ended_at_ms), (true, Some(200)));
    let wake = BackgroundWakeEvent::new(vec![("1".to_owned(), status)]);
    assert_eq!(wake.jobs.len(), 1);
    assert_eq!(BackgroundUnverified::new("1", "gone").reason, "gone");

    assert_eq!(SecretError::new("no key", "set one").hint, "set one");
    let failed = PluginError::new("guard", "boom");
    assert_eq!(failed.point, None);
    let failed = failed.with_point(Some("tool.before".to_owned()));
    assert_eq!(failed.point.as_deref(), Some("tool.before"));

    let call = BashCall::new(
        BashArgs::new("ls".to_owned(), String::new(), None, None),
        CallId::new("call_1"),
    );
    assert_eq!(call.call_id, CallId::new("call_1"));
    let asked = ElicitationRequest::new("github", "req_1", "url", "sign in");
    assert!(asked.requested_schema.is_none() && asked.url.is_none());
    let asked = asked.with_url(Some("https://example.com".to_owned()));
    assert!(asked.url.is_some());
}

#[test]
fn plugin_inputs_are_built_from_their_required_fields() {
    let layer = SettingsLayer::new(ConfigScope::User, "/h/.servo.json", Default::default());
    assert!(layer.settings.is_empty());
    let warning = PluginWarning::new("p", "careful", "watch out");
    assert_eq!(warning.warning.message, "careful");
    assert_eq!(warning.warning.hint, "watch out");
    let external = ExternalCommand::new(
        CommandSpec::new("deploy", "ship", "ship help"),
        "/bin/deploy",
    );
    assert_eq!(external.spec.name, "deploy");

    let source = InstructionSource::new("AGENTS.md", "files", "context_file", 10);
    assert!(!source.truncated && source.with_truncated(true).truncated);

    let endpoint = ProviderEndpoint::new("chat_completions");
    assert!(endpoint.base_url.is_none() && endpoint.api_key.is_none());
    let endpoint = endpoint.with_base_url(Some("https://example.com".to_owned()));
    assert!(endpoint.base_url.is_some() && endpoint.headers.is_empty());

    assert_eq!(SecretEntry::new("token").updated_at, None);
    assert_eq!(Redaction::new("x", 1).count, 1);
    assert_eq!(StreamRedaction::new("x", 1).consumed, 1);
}

#[test]
fn frontend_inputs_are_built_from_their_required_fields() {
    let start = FrontendStart::default().with_task(Some("fix".to_owned()));
    assert!(start.resume.is_none() && start.model.is_none());
    assert_eq!(start.task.as_deref(), Some("fix"));

    let env = PromptAdornmentEnv::new("~/src", "model");
    assert_eq!(
        (env.effort, env.busy, env.background_jobs, env.tick),
        (None, false, 0, 0)
    );
    assert_eq!(env.with_background_jobs(2).with_tick(3).tick, 3);

    let change = Change::default()
        .with_appended(2)
        .with_first_changed(Some(0));
    assert!(!change.session_changed && !change.history_changed && change.appended == 2);
}

#[cfg(feature = "pricing")]
#[test]
fn prices_are_built_from_their_required_fields() {
    use servo_agent_plugin_sdk::{CacheRates, Rates, Tier};

    let rates = Rates::new(u64::MAX, 2).with_cache_read_micros_per_mtok(Some(1));
    assert_eq!(rates.cache_write_micros_per_mtok, None);
    assert_eq!(Tier::new(200_000, rates).over_input_tokens, 200_000);
    let cache = CacheRates::default().with_write_micros_per_mtok(Some(1));
    assert_eq!(
        (cache.read_micros_per_mtok, cache.write_micros_per_mtok),
        (None, Some(1))
    );
}

#[test]
fn reply_blocks_and_deltas_are_built_from_their_text() {
    use servo_agent_plugin_sdk::{
        ProviderOpaque, ReasoningBlock, ReasoningDelta, ReasoningField, TextBlock, TextDelta,
    };

    let opaque = Some(ProviderOpaque::new(serde_json::json!("signed")));
    assert_eq!(
        TextBlock::new("a").with_opaque(opaque.clone()).opaque,
        opaque
    );
    assert_eq!(
        ReasoningBlock::new("a").with_opaque(opaque.clone()).text,
        "a"
    );
    let text = TextDelta::new("a")
        .with_block(Some(1))
        .with_opaque(opaque.clone());
    assert_eq!((text.block, text.opaque), (Some(1), opaque.clone()));
    let thought = ReasoningDelta::new("a")
        .with_block(Some(2))
        .with_opaque(opaque)
        .with_details(Some(Vec::new()))
        .with_field(Some(ReasoningField::Reasoning));
    assert_eq!(thought.block, Some(2));
    assert_eq!(thought.details, Some(Vec::new()));
}

#[test]
fn a_switch_request_is_built_from_what_names_the_session() {
    use servo_agent_plugin_sdk::{NewSession, StoredSession, SwitchTo, Switched};

    assert_eq!(StoredSession::new("01J").id, "01J");
    let new = NewSession::default().with_cwd("/work").without_worktree();
    assert!(matches!(SwitchTo::New(new), SwitchTo::New(_)));
    assert_eq!(Switched::new("01J".into()).cwd, None);
}
