//! Every `#[non_exhaustive]` data type a plugin or a host builds is still
//! buildable from outside the SDK, which this test crate is.
#![cfg(feature = "plugin")]

use std::path::PathBuf;

use servo_agent_sdk::{
    ApprovalPolicy, ApprovalReport, ConfigApply, ConfigChange, ConfigEntry, ConfigScope,
    ContextEntry, ContextInfo, ExecutorContext, ExitStatus, HookListing, Listing, ModelInfo,
    ModelRef, NetworkDenial, NetworkMode, NetworkPolicy, OpenOptions, PluginAdornmentListing,
    PluginApply, PluginContributionsListing, PluginListing, PluginPromptListing, PluginRuntimeView,
    PluginStatusListing, PluginToggle, Presentation, PromptAdornmentSlot, ReasoningInfo,
    SessionView, SettingChange, SettingEdit, SettingEditReport, SpawnSpec, StartupAnswer,
    SubmitWhileRunning, Summary, ThemeEntry, ThemeList, WorktreeRemoved,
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
            .with_warnings(vec!["w".to_owned()])
            .entries
            .is_empty()
    );

    let open = OpenOptions::headless().with_asks(true);
    assert!(open.asks && !open.owner_questions);

    let presentation =
        Presentation::default().with_submit_while_running(SubmitWhileRunning::default());
    assert_eq!(presentation, Presentation::default());

    let answer = StartupAnswer::proceed()
        .with_warnings(vec!["w".to_owned()])
        .with_presentation(Some(presentation));
    assert_eq!(answer.warnings, ["w"]);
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
}
