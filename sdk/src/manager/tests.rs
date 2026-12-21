use super::*;
use crate::admin::SettingChange;
use crate::plugin::ConfigScope;
use async_trait::async_trait;

#[test]
fn a_resume_target_reads_the_argument_it_was_given() {
    assert_eq!(ResumeTarget::from_arg(None), ResumeTarget::Latest);
    assert_eq!(ResumeTarget::from_arg(Some("  ")), ResumeTarget::Latest);
    assert_eq!(
        ResumeTarget::from_arg(Some(" 5a1b")),
        ResumeTarget::Id("5a1b".to_owned())
    );
}

/// A manager with nothing of its own: every method a frontend must have, and
/// none of the defaulted ones.
struct Bare;

#[async_trait]
impl Sessions for Bare {
    async fn create(&self, _opts: CreateOpts) -> Result<Opened> {
        Err(Error::Invalid("bare".to_owned()))
    }

    async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
        Err(Error::Invalid("bare".to_owned()))
    }

    async fn list(&self, _filter: ListFilter) -> Result<Listing> {
        Err(Error::Invalid("bare".to_owned()))
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
}

impl SessionSurfaces for Bare {}

impl PluginAdmin for Bare {}

impl ConfigAdmin for Bare {}

impl ThemeAdmin for Bare {}

#[async_trait]
impl WorktreeAdmin for Bare {}

fn edit(scope: ConfigScope, change: SettingChange) -> SettingEdit {
    SettingEdit {
        plugin: "mcp".to_owned(),
        path: vec!["servers".to_owned(), "github".to_owned()],
        change,
        scope,
        file: None,
    }
}

/// A manager that does not override the edit has no way to write a file, so it
/// refuses rather than reporting a change it did not make.
#[test]
fn a_manager_that_does_not_edit_settings_refuses_every_edit() {
    let manager = Bare;
    for scope in [ConfigScope::User, ConfigScope::Project] {
        for change in [
            SettingChange::Set(serde_json::json!({ "command": "gh-mcp" })),
            SettingChange::Remove,
        ] {
            let error = manager
                .edit_plugin_setting(&edit(scope, change))
                .expect_err("the default writes nothing");
            assert!(
                matches!(&error, Error::Invalid(message)
                        if message == "this manager cannot change plugin settings"),
                "{scope:?}: {error}"
            );
        }
    }
}

/// A manager with no themes directory still offers every built-in, in order,
/// and resolves each by name; it never invents a theme for an unknown one.
#[test]
fn a_manager_with_no_themes_directory_offers_only_the_built_ins() {
    let manager = Bare;
    let list = manager.themes().expect("the built-ins are always there");
    let names: Vec<&str> = list
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, Theme::BUILTIN);
    assert!(
        list.entries
            .iter()
            .all(|entry| entry.path.is_none() && entry.error.is_none())
    );
    assert_eq!(list.overridden_by, None);
    for name in Theme::BUILTIN {
        assert_eq!(manager.theme(name).expect(name).name(), name);
    }
    let error = manager.theme("solarized").expect_err("nothing is made up");
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("`solarized`")),
        "{error}"
    );
}

#[test]
fn a_manager_without_config_access_refuses_every_config_operation() {
    let manager = Bare;
    let refused = |result: Result<()>, word: &str| match result {
        Err(Error::Invalid(message)) => assert!(message.contains(word), "{message}"),
        other => panic!("expected a refusal, got {other:?}"),
    };
    refused(manager.config_list().map(drop), "cannot read config");
    refused(
        manager.config_get("model.default").map(drop),
        "cannot read config",
    );
    refused(
        manager.config_set("model.default", "a/b").map(drop),
        "cannot change config",
    );
    refused(
        manager.config_unset("model.default").map(drop),
        "cannot change config",
    );
}

#[test]
fn a_fork_asks_for_the_latest_finished_turn_unless_told_otherwise() {
    assert_eq!(
        ForkOpts::new("01ABC"),
        ForkOpts {
            source: "01ABC".to_owned(),
            turn: None
        }
    );
    assert_eq!(ForkOpts::new("01ABC").at(3).turn, Some(3));
}

#[tokio::test]
async fn a_manager_with_no_store_refuses_to_fork() {
    let error = Bare
        .fork(ForkOpts::new("01ABC"))
        .await
        .expect_err("nothing to fork in");
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("cannot fork")),
        "{error:?}"
    );
}

#[test]
fn create_options_start_on_the_automatic_worktree_choice() {
    assert_eq!(CreateOpts::none().worktree, WorktreeChoice::Auto);
    assert_eq!(
        CreateOpts::none()
            .with_worktree(Some("fix".to_owned()))
            .worktree,
        WorktreeChoice::New(Some("fix".to_owned()))
    );
    assert_eq!(
        CreateOpts::none().with_worktree(None).worktree,
        WorktreeChoice::New(None)
    );
    let options = CreateOpts::none()
        .with_cwd("/repo")
        .with_model("p/m")
        .without_worktree();
    assert_eq!(options.worktree, WorktreeChoice::Off);
    assert_eq!(options.cwd, Some(PathBuf::from("/repo")));
    assert_eq!(options.model.as_deref(), Some("p/m"));
}

#[tokio::test]
async fn a_manager_without_worktrees_knows_no_holder_and_removes_nothing() {
    let manager = Bare;
    let id = SessionId::new("01J00000000000000000000000");
    assert_eq!(manager.holder(&id).await.expect("holder"), None);
    let refused = manager
        .remove_worktree(Path::new("/w"))
        .await
        .expect_err("unsupported");
    assert!(refused.to_string().contains("cannot remove worktrees"));
}

#[test]
fn a_list_filter_starts_with_everything() {
    let filter = ListFilter::all();
    assert_eq!(filter.cwd, None);
    assert_eq!(filter.limit, None);
    assert_eq!(
        ListFilter::in_dir("/repo").with_limit(5),
        ListFilter {
            cwd: Some(PathBuf::from("/repo")),
            limit: Some(5)
        }
    );
}
