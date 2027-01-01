use std::process::Command;

use servo_agent_core::SessionStore;

use super::*;

const ID: &str = "01KDFJ4Y7V8N3T5Q6R9SABCDEF";

struct Place {
    _dir: tempfile::TempDir,
    home: PathBuf,
    installed: Installed,
}

fn place(by: By) -> Place {
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path().canonicalize().expect("its path");
    let (home, bin) = (root.join("home"), root.join("bin"));
    fs::create_dir_all(home.join("sessions").join(ID)).expect("a session");
    fs::write(home.join("config.json"), "{}").expect("a config");
    fs::create_dir(&bin).expect("a bin folder");
    let program = bin.join("servo");
    fs::write(&program, "servo").expect("a program");
    Place {
        _dir: dir,
        home,
        installed: Installed { program, by },
    }
}

impl Place {
    fn run(&self, args: UninstallArgs, ask: Option<Ask<'_>>) -> (Result<u8, Fail>, String) {
        let mut said = Vec::new();
        let mut out = Out::new(&mut said);
        let ended = uninstall(
            &args,
            self.installed.clone(),
            self.home.clone(),
            None,
            ask,
            &mut out,
        );
        (ended, String::from_utf8(said).expect("text"))
    }

    fn has_program(&self) -> bool {
        self.installed.program.exists()
    }
}

const DATA: UninstallArgs = UninstallArgs {
    data: true,
    dry_run: false,
    yes: true,
};

fn yes() -> UninstallArgs {
    UninstallArgs {
        yes: true,
        ..UninstallArgs::default()
    }
}

#[test]
fn the_data_stays_unless_it_is_asked_for() {
    let place = place(By::Release);
    let (ended, said) = place.run(yes(), None);
    assert_eq!(ended.expect("an uninstall"), 0);
    assert!(!place.has_program());
    assert!(place.home.join("config.json").exists());
    let last = said.lines().last().expect("a last line");
    assert!(last.starts_with("Servo is removed."), "{said}");
    assert!(last.contains(&place.home.display().to_string()), "{said}");
}

#[test]
fn data_takes_the_home_with_it_when_nothing_else_is_there() {
    let place = place(By::Release);
    let (ended, said) = place.run(DATA, None);
    assert_eq!(ended.expect("an uninstall"), 0, "{said}");
    assert!(!place.home.exists() && !place.has_program());
    assert!(said.contains("sessions, 1 item"), "{said}");
    assert!(said.ends_with("Servo is removed.\n"), "{said}");
}

#[test]
fn what_is_not_servos_is_listed_and_stays() {
    let place = place(By::Release);
    let skill = place.home.join("skills/mine/SKILL.md");
    fs::create_dir_all(skill.parent().expect("a folder")).expect("a skill");
    fs::write(&skill, "mine").expect("a skill");
    fs::create_dir(place.home.join("exports")).expect("exports");
    let (ended, said) = place.run(DATA, None);
    assert_eq!(ended.expect("an uninstall"), 0);
    assert!(skill.exists() && !place.home.join("sessions").exists());
    assert!(said.contains("skills, which Servo did not make"), "{said}");
    assert!(
        said.contains("exports, with the sessions you exported"),
        "{said}"
    );
    assert!(
        said.lines()
            .last()
            .is_some_and(|last| last.contains("is still in"))
    );
}

#[test]
fn nothing_goes_without_a_yes() {
    let place = place(By::Release);
    let args = || UninstallArgs { yes: false, ..DATA };
    let (ended, _) = place.run(args(), None);
    let fail = ended.expect_err("nobody to ask");
    assert_eq!(fail.code(), 2);
    assert!(fail.hint().contains("--yes"));
    let (ended, said) = place.run(args(), Some(&mut |_| Ok("n\n".to_owned())));
    assert_eq!(ended.expect("an answer"), 1);
    assert!(said.ends_with("Nothing was removed.\n"));
    let dry = UninstallArgs {
        dry_run: true,
        ..DATA
    };
    assert_eq!(place.run(dry, None).0.expect("a list"), 0);
    assert!(place.has_program() && place.home.join("config.json").exists());
}

#[test]
fn open_sessions_are_warned_of_and_go_on_without_a_yes() {
    let place = place(By::Release);
    let store = SessionStore::new(&place.home);
    let lock = store
        .root()
        .join(ID)
        .join(servo_agent_plugin_sdk::LOCK_FILE);
    let lock = fs::File::create(lock).expect("its lock");
    lock.lock().expect("held");
    let warning = "Warning: 1 session is open. Removing Servo stops it";
    let args = |yes, dry_run| UninstallArgs {
        data: true,
        yes,
        dry_run,
    };
    let (ended, said) = place.run(args(false, false), Some(&mut |_| Ok("n".to_owned())));
    assert_eq!(ended.expect("an answer"), 1);
    assert!(said.contains(warning), "{said}");
    let (ended, said) = place.run(args(false, true), None);
    assert_eq!(ended.expect("a list"), 0);
    assert!(said.contains(warning), "{said}");

    // Its lock names no process, so there is nothing that could be stopped.
    let fail = place
        .run(args(true, false), None)
        .0
        .expect_err("it is open");
    assert_eq!(fail.code(), 1);
    assert!(
        fail.problem().starts_with("nothing was removed: "),
        "{fail}"
    );
    assert!(place.has_program() && place.home.join("config.json").exists());
    drop(lock);
    let (ended, said) = place.run(DATA, None);
    assert_eq!(ended.expect("an uninstall"), 0);
    assert!(!said.contains("Warning"), "{said}");
}

#[test]
fn a_program_that_cargo_or_a_person_built_is_left_to_them() {
    let cargo = place(By::Cargo { root: None });
    // Without data there is nothing to ask about.
    let (ended, said) = cargo.run(UninstallArgs::default(), None);
    assert_eq!(ended.expect("a word"), 0);
    assert!(said.contains("cargo uninstall servo-agent"), "{said}");
    let source = place(By::Source);
    let (ended, said) = source.run(DATA, None);
    assert_eq!(ended.expect("an uninstall"), 0);
    assert!(said.contains("built from source. Delete"), "{said}");
    assert!(cargo.has_program() && source.has_program());
    assert!(!source.home.exists());
}

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

#[test]
fn a_worktree_with_work_of_its_own_stays() {
    let place = place(By::Release);
    let repo = place.home.with_file_name("repo");
    fs::create_dir(&repo).expect("a repository");
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("file"), "1").expect("a file");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    let folder = place.home.join("worktrees/repo-1");
    let at = |name: &str| folder.join(name);
    fs::create_dir_all(&folder).expect("a folder");
    for name in ["clean", "changed", "ahead", "locked"] {
        let path = at(name).display().to_string();
        git(&repo, &["worktree", "add", "-q", "-b", name, &path]);
    }
    fs::write(at("changed").join("new"), "2").expect("a change");
    fs::write(at("ahead").join("file"), "2").expect("a change");
    git(&at("ahead"), &["commit", "-qam", "second"]);
    git(
        &repo,
        &["worktree", "lock", &at("locked").display().to_string()],
    );
    let (ended, said) = place.run(DATA, None);
    assert_eq!(ended.expect("an uninstall"), 0, "{said}");
    assert!(!at("clean").exists());
    for name in ["changed", "ahead", "locked"] {
        assert!(at(name).join("file").exists(), "{name}: {said}");
        assert!(said.contains(&format!("repo-1/{name}: ")), "{said}");
    }
    assert!(!place.home.join("config.json").exists());

    git(
        &repo,
        &["worktree", "unlock", &at("locked").display().to_string()],
    );
    fs::remove_file(at("changed").join("new")).expect("the change is gone");
    git(&repo, &["merge", "-q", "ahead"]);
    fs::write(&place.installed.program, "again").expect("a program");
    let (ended, said) = place.run(DATA, None);
    assert_eq!(ended.expect("an uninstall"), 0, "{said}");
    assert!(!place.home.exists(), "{said}");
}
