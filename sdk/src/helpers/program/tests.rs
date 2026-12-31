use std::os::unix::fs::symlink;

use super::*;

fn program(file: &Path, script: &str) {
    fs::create_dir_all(file.parent().expect("folder")).expect("folder");
    fs::write(file, format!("#!/bin/sh\n{script}\n")).expect("script");
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).expect("mode");
}

fn look(name: &str, path: Option<&OsStr>, closed: &[PathBuf]) -> Result<PathBuf, Missing> {
    search(name, path, SYSTEM.map(PathBuf::from), closed)
}

fn sh(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[test]
fn a_program_is_never_taken_from_where_commands_write() {
    let temp = tempfile::tempdir().expect("temp");
    let base = temp.path().canonicalize().expect("path");
    let (work, good, linked) = (base.join("work"), base.join("good"), base.join("linked"));
    fs::create_dir_all(work.join(".git")).expect("folder");
    for folder in [work.join(".venv/bin"), good.clone()] {
        program(&folder.join("tool"), "");
    }
    fs::create_dir(&linked).expect("folder");
    symlink(work.join(".venv/bin/tool"), linked.join("tool")).expect("link");
    symlink(work.join(".venv/bin"), base.join("alias")).expect("link");
    let folders = [
        work.join(".venv/bin"),
        PathBuf::from("bin"),
        PathBuf::from(""),
        linked,
        base.join("alias"),
        good.clone(),
    ];
    let path = std::env::join_paths(&folders).expect("path");
    let inner = closed(&work.join("sub"));
    let found = look("tool", Some(&path), &closed(&work));
    assert_eq!(found, Ok(good.join("tool")));
    // The folder of the work can be deep inside the project.
    assert_eq!(look("tool", Some(&path), &inner), Ok(good.join("tool")));

    let path = std::env::join_paths(&folders[..5]).expect("path");
    let missing = look("tool", Some(&path), &inner).expect_err("only the project's");
    assert_eq!(missing.refused(), Some(&*work.join(".venv/bin/tool")));
    assert!(
        missing
            .to_string()
            .contains("commands of a session can write")
    );
    let missing = look("no-such-tool", Some(&path), &inner).expect_err("none");
    assert_eq!(missing.refused(), None);
    // Without a `PATH`, or with one of the project alone, there is still the system.
    assert!(look("sh", None, &inner).is_ok());
}

#[test]
fn a_program_of_the_owner_is_looked_for_on_the_given_path_alone() {
    let temp = tempfile::tempdir().expect("temp");
    let base = temp.path().canonicalize().expect("path");
    let (work, good) = (base.join("work"), base.join("good"));
    for folder in [work.join("bin"), good.clone()] {
        program(&folder.join("tool"), "");
    }
    let path = std::env::join_paths([work.join("bin"), good.clone()]).expect("path");
    assert_eq!(find_on("tool", &path, &work), Ok(good.join("tool")));
    assert_eq!(search_path_of(&path, &work), good.as_os_str());
    let missing = find_on("tool", work.join("bin").as_os_str(), &work).expect_err("the project's");
    assert_eq!(missing.refused(), Some(&*work.join("bin/tool")));
    // The system has one, which is not on the path.
    assert!(find_on("sh", good.as_os_str(), &work).is_err());
}

#[test]
fn folders_that_a_session_names_are_left_out_from_then_on() {
    let temp = tempfile::tempdir().expect("temp");
    let base = temp.path().canonicalize().expect("path");
    let folder = base.join("bin");
    program(&folder.join("tool"), "");
    let elsewhere = base.join("elsewhere");
    fs::create_dir(&elsewhere).expect("folder");
    let find = || look("tool", Some(folder.as_os_str()), &closed(&elsewhere));
    assert!(find().is_ok());
    keep_out([folder.clone()]);
    assert!(find().is_err());
}

#[test]
fn a_program_is_given_its_input_and_its_answer_is_kept() {
    let limits = Limits::new(Duration::from_secs(20));
    let ran = run(sh("cat; echo no >&2; exit 3"), b"words", limits).expect("run");
    assert!(!ran.success());
    assert_eq!((&*ran.stdout, &*ran.stderr), (&b"words"[..], &b"no\n"[..]));
    let ran = run(sh("echo yes"), b"", limits).expect("run");
    assert_eq!(ran.text().as_deref(), Some("yes\n"));
}

#[test]
fn a_program_that_prints_too_much_is_ended() {
    let limits = Limits::new(Duration::from_secs(20)).with_stdout(10);
    let ran = run(sh("yes"), b"", limits).expect("run");
    assert_eq!(ran.end, End::TooMuch);
    assert_eq!(ran.stdout.len(), 10);
    let ran = run(sh("echo 12345678901"), b"", limits).expect("run");
    assert_eq!(ran.end, End::TooMuch);
}

#[test]
fn time_is_limited_for_what_it_started_too() {
    let started = Instant::now();
    let ran = run(
        sh("sleep 30 & sleep 30"),
        b"",
        Limits::new(Duration::from_millis(50)),
    );
    assert_eq!(ran.expect("run").end, End::OutOfTime);
    // One that ends well and leaves something with its output.
    let ran = run(
        sh("echo yes; sleep 5 &"),
        b"",
        Limits::new(Duration::from_secs(20)),
    );
    assert_eq!(ran.expect("run").text().as_deref(), Some("yes\n"));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_program_ends_with_the_future_that_waits_for_it() {
    let temp = tempfile::tempdir().expect("temp");
    let file = temp.path().join("file");
    let script = format!("sleep 0.6; echo late > '{}'", file.display());
    let limits = Limits::new(Duration::from_secs(20));
    let run = run_async(sh(&script), Vec::new(), limits);
    tokio::time::timeout(Duration::from_millis(100), run)
        .await
        .expect_err("dropped");
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(!file.exists());
    let ran = run_async(sh("cat"), b"yes".to_vec(), limits).await;
    assert_eq!(ran.expect("run").text().as_deref(), Some("yes"));
}
