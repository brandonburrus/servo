use std::os::unix::fs::PermissionsExt as _;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CheckScript, Checked, DecisionRequest, GitHubReader, GitHubRepository, Input, ModelAnswer,
    PermissionMode, Result, RunGlance, RunHost, RunOutlook, RunRequest, RunStatus, Runner,
    SeenSession, SessionId, StartRun, TurnId,
};

use super::*;

/// A host that takes every automation and starts none.
struct Host(PathBuf);

#[async_trait]
impl RunHost for Host {
    fn servo_home(&self) -> Result<PathBuf> {
        Ok(self.0.join(".servo"))
    }

    fn user_home(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    async fn outlook(&self, _run: &RunRequest) -> Result<RunOutlook> {
        Ok(RunOutlook::new(PermissionMode::Manual, "mock/model").with_priced(true))
    }

    async fn start(&self, _run: StartRun) -> Result<SessionId> {
        unreachable!("the program does it")
    }

    async fn send(&self, _session: &SessionId, _input: Input) -> Result<TurnId> {
        unreachable!("the program does it")
    }

    async fn status(&self, _session: &SessionId, _turn: Option<&TurnId>) -> Result<RunStatus> {
        unreachable!("the program does it")
    }

    async fn ask_model(&self, _question: DecisionRequest) -> Result<ModelAnswer> {
        unreachable!("the program does it")
    }

    async fn gh(&self, _cwd: &Path) -> Result<PathBuf> {
        unreachable!("no automation here looks at GitHub")
    }

    async fn github(
        &self,
        _cwd: &Path,
        _gh: &Path,
        _repository: &GitHubRepository,
    ) -> Result<Arc<dyn GitHubReader>> {
        unreachable!("the program does it")
    }

    fn glance(&self, _session: &SessionId) -> RunGlance {
        RunGlance::Over
    }

    async fn sessions(
        &self,
        _cwd: &Path,
        _since: std::time::SystemTime,
        _known: &[SessionId],
    ) -> Result<Vec<SeenSession>> {
        unreachable!("the program does it")
    }

    async fn runner(&self, _line: &str, _cwd: &Path) -> Result<Runner> {
        unreachable!("no automation here has a script")
    }

    async fn check(&self, _check: CheckScript) -> Result<Checked> {
        unreachable!("the program does it")
    }

    async fn stop(&self, _session: &SessionId) -> Result<()> {
        Ok(())
    }

    async fn tell(&self, _title: &str, _line: &str) {}

    async fn install_service(&self) -> Result<()> {
        Ok(())
    }

    async fn remove_service(&self) -> Result<()> {
        Ok(())
    }
}

fn servo(root: &Path, script: &str) {
    let new = root.join("new");
    fs::write(&new, format!("#!/bin/sh\n{script}\n")).expect("written");
    fs::set_permissions(&new, fs::Permissions::from_mode(0o700)).expect("runnable");
    fs::rename(new, root.join("servo")).expect("in place");
}

/// The loop over the automations in `root`, whose program writes down each run of it and then
/// does `script`.
fn looks(root: &Path, script: &str) -> Looks {
    let ran = root.join("ran");
    let script = format!(
        "echo \"$SERVO_AUTOMATIONS_PART $*\" >> '{}'\n{script}",
        ran.display()
    );
    servo(root, &script);
    let host = Arc::new(Host(root.to_path_buf()));
    let automations = Automations::new(host, 0).expect("a home");
    let service = Service::of(&root.join(".servo")).expect("a home");
    Looks::new(root.join("servo"), automations, service)
}

fn ran(root: &Path) -> usize {
    let ran = fs::read_to_string(root.join("ran")).unwrap_or_default();
    assert!(
        ran.lines()
            .all(|line| line.starts_with("once ") && line.ends_with(" automation serve")),
        "{ran}"
    );
    ran.lines().count()
}

/// Turn on one that was due a day ago.
fn due(root: &Path, looks: &Looks) {
    let then = ZonedDateTime::now() - jiff::SignedDuration::from_hours(24);
    turn_on(root, looks, &then);
}

/// Turn on one for every half hour from `then` on.
fn turn_on(root: &Path, looks: &Looks, then: &ZonedDateTime) {
    let text = format!(
        "---\ndescription: Greets\ncwd: {}\non: [{{ every: 30m }}]\n---\nSay hello.\n",
        root.display()
    );
    looks.automations.create("hello", &text).expect("saved");
    let runtime = crate::driving_runtime().expect("a runtime");
    let on = async {
        let proposal = looks.automations.saved("hello", then).await?;
        looks.automations.turn_on(&proposal, then).await
    };
    runtime.block_on(on).expect("it is on");
}

#[test]
fn nothing_is_started_while_nothing_is_due() {
    let root = tempfile::tempdir().expect("a folder");
    let mut looks = looks(root.path(), "");
    turn_on(root.path(), &looks, &ZonedDateTime::now());
    assert_eq!(looks.look(), Next::In(LOOK));
    assert_eq!(ran(root.path()), 0);
}

#[test]
fn what_is_due_is_left_to_a_process_that_ends() {
    let root = tempfile::tempdir().expect("a folder");
    let mut looks = looks(root.path(), "");
    due(root.path(), &looks);
    // Something else can have become due meanwhile.
    assert_eq!(looks.look(), Next::In(Duration::ZERO));
    assert_eq!(ran(root.path()), 1);
    // That process did nothing here, so it is not asked over and over.
    assert_eq!(looks.look(), Next::In(REST));
    assert_eq!(looks.look(), Next::In(REST));
    assert_eq!(ran(root.path()), 3);
    assert_eq!(looks.said, None);
}

#[test]
fn what_is_wrong_is_said_once() {
    let root = tempfile::tempdir().expect("a folder");
    let mut looks = looks(root.path(), "exit 3");
    due(root.path(), &looks);
    assert_eq!(looks.look(), Next::In(REST));
    let said = looks.said.clone().expect("it is said");
    assert!(said.contains("could not be done"), "{said}");
    assert_eq!(looks.look(), Next::In(REST));
    assert_eq!(looks.said, Some(said));
    assert_eq!(ran(root.path()), 2);

    fs::write(root.path().join(".servo/automations/state.json"), "{").expect("written");
    assert_eq!(looks.look(), Next::In(REST));
    assert_eq!(ran(root.path()), 2);
}

#[test]
fn it_ends_once_nothing_is_on_and_it_is_not_installed() {
    let root = tempfile::tempdir().expect("a folder");
    let mut looks = looks(root.path(), "");
    assert_eq!(looks.look(), Next::End);
    // What takes an installed one away is what is done then.
    assert_eq!(ran(root.path()), 1);
}

#[test]
fn an_update_goes_on_and_a_program_that_is_gone_ends_it() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path();
    let mut looks = looks(root, "");
    turn_on(root, &looks, &ZonedDateTime::now());
    servo(root, "# another");
    assert_eq!(looks.look(), Next::Again);

    let mut looks = self::looks(root, "");
    fs::rename(root.join("servo"), root.join("away")).expect("moved");
    assert_eq!(looks.look(), Next::In(LOOK));
    fs::rename(root.join("away"), root.join("servo")).expect("back");
    assert_eq!(looks.look(), Next::In(LOOK));
    assert_eq!(looks.gone, None);

    fs::remove_file(root.join("servo")).expect("gone");
    looks.look();
    looks.gone = Instant::now().checked_sub(REPLACING + LOOK);
    assert_eq!(looks.look(), Next::End);
}

#[test]
fn only_the_folders_that_macos_guards_are_tried() {
    let home = Path::new("/Users/me");
    let of = |cwd: &str| guarded(Path::new(cwd), home);
    assert_eq!(of("/Users/me/Documents"), Some("Documents"));
    assert_eq!(of("/Users/me/Desktop/a/b"), Some("Desktop"));
    for free in [
        "/Users/me",
        "/Users/me/code/Documents",
        "/Users/you/Documents",
    ] {
        assert_eq!(of(free), None, "{free}");
    }
}

#[test]
fn only_a_long_break_between_two_looks_is_sleep() {
    let at = |seconds| Timestamp::from_second(seconds).expect("a time");
    let mut awake = Awake::new(at(0));
    awake.look(at(60));
    awake.look(at(125));
    assert_eq!(awake.since, at(0));
    awake.look(at(3_600));
    assert_eq!(awake.since, at(3_600));
    // The clock can be set back.
    awake.look(at(60));
    awake.look(at(70));
    assert_eq!(awake.last, at(70));
}

#[test]
fn an_environment_that_was_not_read_is_asked_for_again_and_given_on() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path();
    let mut looks = looks(root, &format!("echo \"$KEY\" > '{}/key'", root.display()));
    let shell = root.join("shell");
    let shells = |script: &str| {
        fs::write(&shell, format!("#!/bin/sh\n{script}\n")).expect("written");
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).expect("runnable");
    };
    shells("exit 1");
    looks.bare = Some(Bare::new(shell.clone()));
    looks.ask_again();
    let not_yet = looks.bare.as_ref().expect("it waits");
    assert_eq!(not_yet.gap, ASK_AGAIN);

    looks.bare.as_mut().expect("it").next = Instant::now();
    looks.ask_again();
    let later = looks.bare.as_mut().expect("still none");
    assert_eq!(later.gap, ASK_AGAIN * 2);
    later.next = Instant::now();
    shells("printf '\\0servo-environment\\0KEY=theirs\\0\\0servo-environment\\0'");
    looks.ask_again();
    assert!(looks.bare.is_none());
    looks.work().expect("done");
    let key = fs::read_to_string(root.join("key")).expect("a key");
    assert_eq!(key, "theirs\n");
}
