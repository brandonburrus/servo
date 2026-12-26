use super::*;
use crate::Error;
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
    async fn fork(&self, _opts: ForkOpts) -> Result<Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionControl for Bare {}
impl SessionSurfaces for Bare {}

#[test]
fn a_fork_asks_for_the_latest_finished_turn_unless_told_otherwise() {
    assert_eq!(
        ForkOpts::new("01ABC"),
        ForkOpts {
            source: "01ABC".to_owned(),
            turn: None,
            here: false,
            files: None,
        }
    );
    assert_eq!(ForkOpts::new("01ABC").at(3).turn, Some(3));
}

#[test]
fn the_files_of_a_fork_are_a_choice_only_when_they_differ() {
    for files in [ForkFiles::Turn, ForkFiles::Now] {
        assert_eq!(ForkFiles::parse(files.as_str()), Some(files));
    }
    assert_eq!(ForkFiles::parse("then"), None);
    let start = ForkStart::new(4);
    assert!(!start.is_choice());
    let changed = ChangedFile::new("a", crate::ChangeStatus::Added);
    assert!(start.clone().with_changed(vec![changed]).is_choice());
    assert!(start.with_unknown(Some("gone".to_owned())).is_choice());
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
async fn a_manager_without_holders_knows_no_holder() {
    let manager = Bare;
    let id = SessionId::new("01J00000000000000000000000");
    assert_eq!(manager.holder(&id).await.expect("holder"), None);
}

/// A frontend waits for this before it opens a session, so a manager with nothing to
/// settle must let it go on.
#[tokio::test]
async fn a_manager_with_nothing_to_settle_is_ready_and_changes_nothing() {
    let step = Bare.startup().await.expect("a step");

    let StartupStep::Ready(answer) = step else {
        panic!("it asked: {step:?}");
    };
    assert!(answer.proceed);
    assert!(answer.warnings.is_empty());
    assert!(answer.commands.is_none());
    assert!(answer.prompt_adornments.is_none());
    assert!(answer.statuses.is_none());
    assert!(answer.presentation.is_none());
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
