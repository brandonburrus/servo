use super::testing::{repository, run};
use super::*;

#[test]
fn a_missing_git_binary_is_a_hinted_refusal() {
    let mut command = Command::new("git");
    command.arg("--version").env("PATH", "");
    let refusal = execute(command, "--version", b"").expect_err("git cannot be found");
    assert_eq!(refusal.problem, "git is not installed");
    assert_eq!(
        refusal.hint.as_deref(),
        Some("install git and put it on PATH")
    );
}

#[test]
fn a_git_that_is_not_found_is_a_hinted_refusal() {
    let missing = servo_agent_plugin_sdk::helpers::program::find("no-such-git", Path::new("/"))
        .expect_err("there is none");
    let refusal = no_git(missing);
    assert_eq!(refusal.problem, "no-such-git is not installed");
    assert_eq!(
        refusal.hint.as_deref(),
        Some("install no-such-git and put it on PATH")
    );
}

#[test]
fn a_failing_command_says_its_verb_and_the_first_line_git_wrote() {
    let temp = tempfile::tempdir().expect("temp");
    let mut command = Command::new("git");
    command
        .args(["rev-parse", "--verify", "no-such-ref"])
        .current_dir(temp.path())
        .env(
            "GIT_CEILING_DIRECTORIES",
            temp.path().parent().expect("parent"),
        )
        .env("LC_ALL", "C");
    let output = execute(command, "rev-parse", b"").expect("git runs");
    assert!(!output.success);
    let refusal = output
        .text()
        .expect_err("rev-parse fails outside a repository");
    assert!(
        refusal.problem.starts_with("git rev-parse failed: "),
        "{refusal}"
    );
    assert!(!refusal.problem.contains("fatal:"), "{refusal}");
    assert!(!refusal.problem.contains('\n'), "{refusal}");
}

#[test]
fn a_success_gives_back_what_git_wrote() {
    let temp = tempfile::tempdir().expect("temp");
    repository(temp.path(), false);
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(temp.path())
        .args(["rev-parse", "--git-dir"]);
    let text = execute(command, "rev-parse", b"")
        .expect("git runs")
        .text()
        .expect("succeeds");
    assert_eq!(text.trim(), ".git");
}

#[test]
fn stdin_larger_than_a_pipe_is_fed_while_the_output_is_read() {
    let temp = tempfile::tempdir().expect("temp");
    repository(temp.path(), false);
    let ids: String = (0..30_000).map(|n| format!("{n:040x}\n")).collect();
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(temp.path())
        .args(["cat-file", "--batch-check"]);
    let text = execute(command, "cat-file", ids.as_bytes())
        .expect("git runs")
        .text()
        .expect("succeeds");
    assert_eq!(text.lines().count(), 30_000);
    assert!(text.lines().all(|line| line.ends_with(" missing")));
}

/// A bare repository, an empty work tree, and the `Repo` pinned to them.
fn pinned(base: &Path, excludes: Option<PathBuf>) -> Repo {
    let work = base.join("work");
    std::fs::create_dir_all(&work).expect("work");
    run(
        base,
        &["init", "--quiet", "--bare", "--template=", "shadow"],
    );
    Repo::new(base.join("shadow"), work, base.join("index"), excludes)
}

#[test]
fn a_repo_command_reads_its_own_work_tree_and_writes_its_own_index() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = pinned(temp.path(), None);
    std::fs::write(temp.path().join("work/a.txt"), "a").expect("write");
    repo.run(&["add", "-A"]).expect("add");
    assert_eq!(repo.run(&["ls-files"]).expect("ls-files"), "a.txt\n");
    assert!(temp.path().join("index").is_file());
    assert!(!temp.path().join("work/.git").exists());
}

#[test]
fn a_repo_command_honours_the_ignore_file_it_was_given() {
    let temp = tempfile::tempdir().expect("temp");
    let ignore = temp.path().join("ignore");
    std::fs::write(&ignore, "*.log\n").expect("ignore");
    let repo = pinned(temp.path(), Some(ignore));
    std::fs::write(temp.path().join("work/a.txt"), "a").expect("write");
    std::fs::write(temp.path().join("work/a.log"), "a").expect("write");
    repo.run(&["add", "-A"]).expect("add");
    assert_eq!(repo.run(&["ls-files"]).expect("ls-files"), "a.txt\n");
}

#[test]
fn a_repo_command_runs_with_git_isolated_from_the_machine() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = pinned(temp.path(), None);
    let command = repo.command(&["status"]).expect("git");
    let envs: std::collections::HashMap<_, _> = command
        .get_envs()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let set = |name: &str| envs.get(name).cloned().flatten();
    assert_eq!(set("GIT_CONFIG_GLOBAL").as_deref(), Some("/dev/null"));
    assert_eq!(set("GIT_CONFIG_NOSYSTEM").as_deref(), Some("1"));
    assert_eq!(set("GIT_AUTHOR_NAME").as_deref(), Some("Servo checkpoints"));
    assert_eq!(
        set("GIT_COMMITTER_EMAIL").as_deref(),
        Some("checkpoints@servo.invalid")
    );
    assert_eq!(
        set("GIT_INDEX_FILE"),
        Some(temp.path().join("index").display().to_string())
    );
    // Nothing that points git elsewhere is handed on.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
    ] {
        assert_eq!(set(name), None, "{name}");
    }
    assert_eq!(set("GIT_ALLOW_PROTOCOL").as_deref(), Some(""));
}

#[test]
fn a_new_repositorys_format_is_never_left_to_the_environment() {
    let temp = tempfile::tempdir().expect("temp");
    for format in ["sha1", "sha256"] {
        let command = init_command(temp.path(), Path::new("shadow"), format).expect("git");
        let chosen = command
            .get_envs()
            .find(|(name, _)| *name == "GIT_DEFAULT_HASH")
            .and_then(|(_, value)| value);
        assert_eq!(chosen, Some(format.as_ref()), "{format}");
    }
}

#[test]
fn the_object_format_is_the_one_the_checkouts_config_names() {
    for format in ["sha1", "sha256"] {
        let temp = tempfile::tempdir().expect("temp");
        let option = format!("--object-format={format}");
        run(temp.path(), &["init", "--quiet", &option]);
        let found = object_format(temp.path(), &temp.path().join(".git")).expect("reads");
        assert_eq!(found, format);
    }
}

#[test]
fn a_config_that_is_missing_or_broken_means_sha1() {
    let temp = tempfile::tempdir().expect("temp");
    assert_eq!(
        object_format(temp.path(), temp.path()).expect("missing"),
        "sha1"
    );

    std::fs::write(temp.path().join("config"), "[extensions\n").expect("config");
    assert_eq!(
        object_format(temp.path(), temp.path()).expect("broken"),
        "sha1"
    );
}

#[test]
fn an_object_format_in_an_included_file_is_not_followed() {
    let temp = tempfile::tempdir().expect("temp");
    std::fs::write(temp.path().join("config"), "[include]\n\tpath = other\n").expect("config");
    std::fs::write(
        temp.path().join("other"),
        "[extensions]\n\tobjectFormat = sha256\n",
    )
    .expect("other");

    assert_eq!(
        object_format(temp.path(), temp.path()).expect("reads"),
        "sha1"
    );
}

#[test]
fn a_command_in_a_work_tree_that_is_gone_is_not_blamed_on_git() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = pinned(temp.path(), None);
    std::fs::remove_dir(temp.path().join("work")).expect("remove");
    let refusal = repo.run(&["status"]).expect_err("the work tree is gone");
    assert!(refusal.problem.contains("work"), "{refusal}");
    assert_ne!(refusal.problem, "git is not installed");
}

fn config(base: &Path, body: &str) -> PathBuf {
    let path = base.join("gitconfig");
    std::fs::write(&path, body).expect("config");
    path
}

#[test]
fn the_configured_global_ignore_file_is_found() {
    let temp = tempfile::tempdir().expect("temp");
    let ignore = temp.path().join("global-ignore");
    std::fs::write(&ignore, "*.log\n").expect("ignore");
    let settings = config(
        temp.path(),
        &format!("[core]\n\texcludesFile = {}\n", ignore.display()),
    );
    let found =
        user_excludes_file(temp.path(), &[("GIT_CONFIG_GLOBAL", &settings)]).expect("lookup");
    assert_eq!(found, Some(ignore));
}

#[test]
fn a_tilde_in_the_configured_ignore_file_is_expanded() {
    let temp = tempfile::tempdir().expect("temp");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(home.join("ignored"), "*.log\n").expect("ignore");
    let settings = config(temp.path(), "[core]\n\texcludesFile = ~/ignored\n");
    let found = user_excludes_file(
        temp.path(),
        &[("GIT_CONFIG_GLOBAL", &settings), ("HOME", &home)],
    )
    .expect("lookup");
    assert_eq!(found, Some(home.join("ignored")));
}

#[test]
fn a_configured_ignore_file_that_does_not_exist_is_left_out() {
    let temp = tempfile::tempdir().expect("temp");
    let xdg = temp.path().join("xdg");
    std::fs::create_dir_all(xdg.join("git")).expect("xdg");
    std::fs::write(xdg.join("git/ignore"), "*.log\n").expect("ignore");
    let settings = config(temp.path(), "[core]\n\texcludesFile = /no/such/ignore\n");
    let found = user_excludes_file(
        temp.path(),
        &[("GIT_CONFIG_GLOBAL", &settings), ("XDG_CONFIG_HOME", &xdg)],
    )
    .expect("lookup");
    assert_eq!(
        found, None,
        "a setting git would use is not replaced by the default"
    );
}

#[test]
fn without_a_setting_the_default_ignore_file_under_xdg_config_home_is_found() {
    let temp = tempfile::tempdir().expect("temp");
    let xdg = temp.path().join("xdg");
    std::fs::create_dir_all(xdg.join("git")).expect("xdg");
    std::fs::write(xdg.join("git/ignore"), "*.log\n").expect("ignore");
    let settings = config(temp.path(), "");
    let found = user_excludes_file(
        temp.path(),
        &[("GIT_CONFIG_GLOBAL", &settings), ("XDG_CONFIG_HOME", &xdg)],
    )
    .expect("lookup");
    assert_eq!(found, Some(xdg.join("git/ignore")));
}

#[test]
fn without_a_setting_or_xdg_config_home_the_default_ignore_file_is_under_home() {
    let temp = tempfile::tempdir().expect("temp");
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".config/git")).expect("home");
    std::fs::write(home.join(".config/git/ignore"), "*.log\n").expect("ignore");
    let settings = config(temp.path(), "");
    let found = user_excludes_file(
        temp.path(),
        &[
            ("GIT_CONFIG_GLOBAL", &settings),
            ("XDG_CONFIG_HOME", Path::new("")),
            ("HOME", &home),
        ],
    )
    .expect("lookup");
    assert_eq!(found, Some(home.join(".config/git/ignore")));
}

#[test]
fn with_no_ignore_file_anywhere_there_is_none() {
    let temp = tempfile::tempdir().expect("temp");
    let settings = config(temp.path(), "");
    let found = user_excludes_file(
        temp.path(),
        &[
            ("GIT_CONFIG_GLOBAL", &settings),
            ("XDG_CONFIG_HOME", Path::new("")),
            ("HOME", temp.path()),
        ],
    )
    .expect("lookup");
    assert_eq!(found, None);
}

/// Names the project for the second run of the test below.
const PROJECT: &str = "SERVO_TEST_PROJECT";

#[test]
fn git_is_never_taken_from_inside_the_project() {
    if let Some(project) = std::env::var_os(PROJECT) {
        let root = PathBuf::from(project);
        let shadow = root.parent().expect("parent").join("shadow");
        let format = object_format(&root, &root.join(".git")).expect("format");
        init_bare(&root, &shadow, format).expect("init");
        user_excludes_file(&root, &[]).expect("excludes");
        let index = shadow.join("index-of-test");
        let repo = Repo::new(shadow, root, index, None);
        repo.run(&["add", "-A"]).expect("add");
        return;
    }
    let temp = tempfile::tempdir().expect("temp");
    let project = temp.path().join("project");
    repository(&project, false);
    let (bin, ran) = (project.join("bin"), temp.path().join("ran"));
    std::fs::create_dir(&bin).expect("bin");
    let script = format!("#!/bin/sh\n: > '{}'\nexit 1\n", ran.display());
    std::fs::write(bin.join("git"), script).expect("script");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(bin.join("git"), mode).expect("mode");
    let path = std::env::var_os("PATH").expect("PATH");
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))
        .expect("path");
    // A process of its own, since a test cannot change the `PATH` of this one.
    let again = Command::new(std::env::current_exe().expect("this test"))
        .args([
            "--exact",
            "git::tests::git_is_never_taken_from_inside_the_project",
        ])
        .env(PROJECT, &project)
        .env("PATH", path)
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(!ran.exists(), "the project's git ran: {said}");
    assert!(
        again.status.success() && said.contains("1 passed"),
        "{said}"
    );
}
