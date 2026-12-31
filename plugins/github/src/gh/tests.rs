use super::*;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

const SOON: Duration = Duration::from_secs(20);

/// A `gh` that does what `script` says.
pub(crate) fn scripted(folder: &Path, script: &str) -> Gh {
    let program = folder.join("gh");
    std::fs::write(
        &program,
        format!("#!/bin/sh\ncd '{}'\n{script}\n", folder.display()),
    )
    .expect("a script");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    Gh::at(program)
}

fn api() -> Repository {
    Repository::on_github("acme/api").expect("a repository")
}

async fn ask(folder: &Path, script: &str) -> Result<String, Problem> {
    let gh = scripted(folder, script);
    let said = gh.get(folder, &api(), "issues/1", SOON).await;
    said.map(|said| String::from_utf8(said).expect("text"))
}

/// The host and the method are said on every request, and the program runs in the workspace.
#[tokio::test]
async fn a_request_says_where_it_goes_and_only_reads() {
    let folder = tempfile::tempdir().expect("a folder");
    let said = ask(folder.path(), r#"pwd -P; for word; do echo "$word"; done"#).await;
    let said = said.expect("an answer");
    let lines: Vec<&str> = said.lines().collect();
    let here = folder.path().canonicalize().expect("it is there");
    assert_eq!(PathBuf::from(lines[0]), here);
    assert_eq!(
        lines[1..],
        [
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "repos/acme/api/issues/1"
        ]
    );
}

/// Each failure has words of its own, and what `gh` printed is in none of them.
#[tokio::test]
async fn a_failure_is_said_in_words_of_our_own() {
    let folder = tempfile::tempdir().expect("a folder");
    let missing = "no such issue or PR, or no access to this repository";
    let unreachable = "couldn't reach GitHub";
    for (script, words) in [
        ("echo 'gh: Not Found (HTTP 404)' >&2; exit 1", missing),
        (
            "echo 'gh: This issue was deleted (HTTP 410)' >&2; exit 1",
            missing,
        ),
        (
            "echo \"gh: Could not resolve to a Repository with the name 'a/b'.\" >&2; exit 1",
            missing,
        ),
        (
            "echo 'gh: Resource protected by SSO (HTTP 403)' >&2; exit 1",
            missing,
        ),
        (
            "echo 'gh: API rate limit exceeded for user ID 1. (HTTP 403)' >&2; exit 1",
            "GitHub rate limit reached",
        ),
        (
            "echo 'gh: slow down (HTTP 429)' >&2; exit 1",
            "GitHub rate limit reached",
        ),
        (
            "echo 'run: gh auth login' >&2; exit 4",
            "not signed in to GitHub: run /github",
        ),
        (
            "echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1",
            "not signed in to GitHub: run /github",
        ),
        (
            "echo 'error connecting to api.github.com' >&2; exit 1",
            unreachable,
        ),
        (
            "echo 'gh: Server Error (HTTP 502)' >&2; exit 1",
            "GitHub answered with an error (HTTP 502)",
        ),
        (
            "echo 'Get \"https://api.github.com/\": tls: failed to verify certificate' >&2; exit 1",
            "the server that answered couldn't prove to be GitHub: a proxy or VPN may be in between",
        ),
        (
            "echo 'gh: Your token has not been granted the required scopes' >&2; exit 1",
            "gh couldn't ask GitHub: run gh auth status to see why",
        ),
        (
            "exit 1",
            "gh couldn't ask GitHub: run gh auth status to see why",
        ),
        // More than is taken, which is not read to its end.
        (
            "head -c 17000000 /dev/zero",
            "GitHub's answer couldn't be read",
        ),
    ] {
        let problem = ask(folder.path(), script).await.expect_err("it failed");
        assert_eq!(problem.to_string(), words, "{script}");
    }
    let gone = Gh::at(folder.path().join("no-such-program"));
    let problem = gone.get(folder.path(), &api(), "issues/1", SOON).await;
    assert_eq!(
        problem.expect_err("none").to_string(),
        "gh is not installed"
    );
}

/// Whether the process that wrote its number in `file` goes.
async fn goes(file: &Path) -> bool {
    let pid = std::fs::read_to_string(file).expect("it began");
    for _ in 0..500 {
        let there = std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status();
        if !there.expect("kill runs").success() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

/// A `gh` that takes too long is ended, and so is one that nobody waits for any more.
#[tokio::test]
async fn a_request_ends_its_process_with_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let pid = folder.path().join("pid");
    let gh = scripted(
        folder.path(),
        "echo $$ > pid.part; mv pid.part pid; exec sleep 60",
    );
    // Long enough for a slow computer to have started it.
    let limit = Duration::from_secs(2);
    let late = gh.get(folder.path(), &api(), "issues/1", limit).await;
    assert_eq!(late, Err(Problem::TimedOut));
    assert!(goes(&pid).await, "it ran on past its time");

    std::fs::remove_file(&pid).expect("a file");
    let began = async {
        while !pid.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let api = api();
    tokio::select! {
        _ = gh.get(folder.path(), &api, "issues/1", SOON) => panic!("it never answers"),
        () = began => {}
    }
    assert!(goes(&pid).await, "it ran on with nobody waiting");
}

#[tokio::test]
async fn a_host_is_known_by_its_login() {
    let folder = tempfile::tempdir().expect("a folder");
    for (script, known) in [
        ("echo 1", true),
        ("echo 0", false),
        ("echo 1; exit 1", false),
        ("echo nonsense", false),
    ] {
        let gh = scripted(folder.path(), script);
        assert_eq!(
            gh.knows(folder.path(), "ghe.test", SOON).await,
            known,
            "{script}"
        );
    }
    let gh = scripted(folder.path(), r#"echo "$@" > asked; echo 1"#);
    assert!(gh.knows(folder.path(), "ghe.test", SOON).await);
    let asked = std::fs::read_to_string(folder.path().join("asked")).expect("it was asked");
    assert!(
        asked.starts_with("auth status --hostname ghe.test --json hosts"),
        "{asked}"
    );
}

#[tokio::test]
async fn gh_is_never_taken_from_where_commands_write() {
    const RAN: &str = "SERVO_TEST_GH_RAN";
    let repository = Repository {
        host: "github.com".to_owned(),
        owner: "acme".to_owned(),
        name: "api".to_owned(),
    };
    if let Some(ran) = std::env::var_os(RAN) {
        let project = Path::new(&ran).parent().expect("a folder").join("project");
        // Whether this computer has a gh of its own is not asked here.
        let gh = Gh { program: None };
        let limit = Duration::from_secs(5);
        let _ = gh.get(&project, &repository, "pulls", limit).await;
        return;
    }
    let temp = tempfile::tempdir().expect("temp");
    let (bin, ran) = (temp.path().join("project/bin"), temp.path().join("ran"));
    std::fs::create_dir_all(&bin).expect("bin");
    let script = format!("#!/bin/sh\n: > '{}'\n", ran.display());
    std::fs::write(bin.join("gh"), script).expect("script");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(bin.join("gh"), mode).expect("mode");
    // A process of its own, since a test cannot change the `PATH` of this one.
    let again = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args([
            "--exact",
            "gh::tests::gh_is_never_taken_from_where_commands_write",
        ])
        .env(RAN, &ran)
        .env("PATH", &bin)
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(!ran.exists(), "that gh ran: {said}");
    assert!(
        again.status.success() && said.contains("1 passed"),
        "{said}"
    );
}
