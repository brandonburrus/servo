use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use super::*;
use crate::tests::{ThrowawayHome, in_throwaway_home};

const CONFIG: &str = r#"{
    "model": {"default": "mock/scenario"},
    "providers": {"mock": {"base_url": "https://api.example.test/v1", "api_key_env": "PATH",
        "pricing": {"input_per_mtok": 1, "output_per_mtok": 1}}}
}"#;

/// `name` in `folder`, which does `script`.
fn program(folder: &Path, name: &str, script: &str) -> String {
    std::fs::create_dir_all(folder).expect("a folder");
    let program = folder.join(name);
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("written");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).expect("runnable");
    program.display().to_string()
}

/// A home with a config, and what runs services there: stand-ins that take everything.
fn home() -> (ThrowawayHome, String) {
    let home = ThrowawayHome::new();
    home.write("home/.servo/config.json", CONFIG);
    let path = stand_ins(&home.path(""));
    (home, path)
}

fn stand_ins(root: &Path) -> String {
    let bin = root.join("bin");
    for name in ["systemctl", "launchctl", "osascript", "notify-send"] {
        program(&bin, name, "exit 0");
    }
    format!("{}:/usr/bin:/bin", bin.display())
}

fn hello(home: &ThrowawayHome) {
    let cwd = home.path("project");
    let text = format!(
        "---\ndescription: Greets\ncwd: {}\non: [{{ cron: \"0 9 * * *\" }}]\n---\nSay hello.\n",
        cwd.display()
    );
    home.write("home/.servo/automations/hello.md", &text);
}

#[test]
fn one_that_is_written_by_hand_is_shown_and_not_turned_on_without_anybody() {
    let (home, path) = home();
    let env = [("PATH", path.as_str())];
    let servo = |args: &[&str]| home.servo_with(&[&["automation"], args].concat(), &env, "");
    assert!(servo(&[]).exits(0).stdout.contains("no automations"));

    hello(&home);
    let listed = servo(&["ls"]).exits(0).stdout;
    assert!(listed.contains("hello"), "{listed}");
    let shown = servo(&["show", "hello"]).exits(0).stdout;
    assert!(shown.contains("Say hello."), "{shown}");
    assert!(
        servo(&["show", "hello", "--json"])
            .exits(0)
            .stdout
            .contains("\"hello\"")
    );
    servo(&["log", "hello"]).exits(0);

    let asked = servo(&["enable", "hello"]).exits(2);
    assert!(asked.stdout.contains("Say hello."), "{}", asked.stdout);
    assert!(
        asked.stderr.contains("nobody can be asked"),
        "{}",
        asked.stderr
    );
    let off = servo(&["disable", "hello"]).exits(0).stdout;
    assert!(off.contains("was off already"), "{off}");

    let kept = servo(&["rm", "hello"]).exits(2);
    assert!(kept.stderr.contains("--yes"), "{}", kept.stderr);
    let gone = servo(&["rm", "hello", "--yes"]).exits(0).stdout;
    assert!(gone.contains("hello is deleted"), "{gone}");
    assert!(!home.path("home/.servo/automations/hello.md").exists());
    for verb in ["show", "log", "run", "enable", "disable", "rm"] {
        let none = servo(&[verb, "hello"]).exits(2);
        assert!(
            none.stderr.contains("no automation"),
            "{verb}: {}",
            none.stderr
        );
    }
}

#[test]
fn a_new_one_is_what_the_owner_leaves_in_their_editor() {
    let (home, path) = home();
    let add = |script: &str| {
        let editor = program(&home.path("bin"), "editor", script);
        let env = [("PATH", path.as_str()), ("EDITOR", editor.as_str())];
        home.servo_with(&["automation", "add", "hello"], &env, "")
    };
    let none = home.servo_with(&["automation", "add", "hello"], &[("PATH", &path)], "");
    assert!(none.exits(2).stderr.contains("$EDITOR"));
    let same = add("exit 0").exits(2);
    assert!(
        same.stderr.contains("nothing was changed"),
        "{}",
        same.stderr
    );
    let failed = add("echo x >> \"$1\"; exit 3").exits(2);
    assert!(
        failed.stderr.contains("nothing was saved"),
        "{}",
        failed.stderr
    );
    let file = home.path("home/.servo/automations/hello.md");
    assert!(!file.exists());

    let cwd = home.path("project");
    let write = format!(
        "printf -- '---\\ndescription: Looks\\ncwd: {}\\non: [{{ every: 2h }}]\\n---\\nLook around.\\n' > \"$1\"",
        cwd.display()
    );
    let added = add(&write).exits(2);
    assert!(added.stdout.contains("Look around."), "{}", added.stdout);
    assert!(file.exists(), "it is there to be turned on");
    let again = add(&write).exits(2);
    assert!(again.stderr.contains("already"), "{}", again.stderr);
}

#[test]
fn a_model_reads_them_and_changes_nothing() {
    let (home, path) = home();
    hello(&home);
    let env = [("PATH", path.as_str()), ("SERVO_BASH", "1")];
    let servo = |args: &[&str]| home.servo_with(&[&["automation"], args].concat(), &env, "");
    servo(&["ls"]).exits(0);
    servo(&["show", "hello"]).exits(0);
    for args in [
        &["enable", "hello"][..],
        &["disable", "hello"],
        &["run", "hello"],
        &["rm", "hello", "--yes"],
        &["add", "other"],
        &["log", "hello"],
        &["serve"],
    ] {
        let refused = servo(args).exits(2);
        assert!(!refused.stderr.is_empty(), "{args:?}");
    }
    assert!(home.path("home/.servo/automations/hello.md").exists());
}

#[test]
fn a_model_that_may_not_know_how_they_stand_is_told_what_to_run() {
    let (home, path) = home();
    hello(&home);
    home.write("home/.servo/automations/state.json", "{}");
    let state = home.path("home/.servo/automations/state.json");
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o000)).expect("closed");
    if std::fs::read(&state).is_ok() {
        return; // Nothing is closed to root.
    }
    let model = [("PATH", path.as_str()), ("SERVO_BASH", "1")];
    for args in [&["ls"][..], &["ls", "--json"], &["show", "hello"]] {
        let args = [&["automation"], args].concat();
        let told = home.servo_with(&args, &model, "").exits(2).stderr;
        assert!(told.contains("the sandbox keeps"), "{args:?}: {told}");
        assert!(told.contains("run automation ls or"), "{args:?}: {told}");
        // For a person it is a problem with the file.
        let told = home.servo_with(&args, &model[..1], "").exits(2).stderr;
        assert!(told.contains("could not be used"), "{args:?}: {told}");
    }
    let doctor = home.servo_with(&["doctor"], &model, "").stdout;
    assert!(doctor.contains("automation ls lists them"), "{doctor}");
    assert!(!doctor.contains("could not be used"), "{doctor}");
}

#[test]
fn without_the_plugin_there_are_none() {
    let (home, _) = home();
    let off = CONFIG.replacen('{', r#"{"automations": {"disabled": true},"#, 1);
    home.write("home/.servo/config.json", &off);
    let refused = home.servo(&["automation", "ls"]).exits(2);
    assert!(refused.stderr.contains("automations"), "{}", refused.stderr);
}

/// Run `body` with the answers that the owner gives to one question after the other.
fn answering(answers: &'static [&'static str]) -> impl FnMut(&str) -> io::Result<String> {
    let mut answers = answers.iter();
    move |_: &str| {
        let answer = answers.next();
        Ok((*answer.expect("one question fewer")).to_owned())
    }
}

#[test]
fn it_is_turned_on_and_deleted_only_by_a_yes() {
    let test = "automation::tests::it_is_turned_on_and_deleted_only_by_a_yes";
    let bin = tempfile::tempdir().expect("a folder");
    let path = stand_ins(bin.path());
    in_throwaway_home(test, &[("PATH", &path)], |root| {
        std::fs::write(root.join("home/.servo/config.json"), CONFIG).expect("written");
        let all = Automations::new(Arc::new(host::Runs), 0).expect("a home");
        let cwd = root.join("project");
        let text = format!(
            "---\ndescription: Greets\ncwd: {}\non: [{{ every: 2h }}]\n---\nSay hello.\n",
            cwd.display()
        );
        all.create("hello", &text).expect("saved");
        let mut ask = answering(&["n", "", "YES\n", "no", "y"]);
        let mut out = Out::stdout();
        let runtime = crate::driving_runtime().expect("a runtime");
        for (code, on) in [(1, false), (1, false), (0, true)] {
            let ended = runtime.block_on(enable(&all, "hello", Some(&mut ask), &mut out));
            assert_eq!(ended.expect("it asks"), code);
            assert_eq!(any_on(), Ok(Some(on)));
        }
        assert!(
            service::Service::of_this_home()
                .expect("a home")
                .installed()
                .is_some()
        );
        assert_eq!(names(), Ok(vec!["hello".to_owned()]));

        let mut rm = || rm(&all, "hello", false, Some(&mut ask), &mut out);
        assert_eq!(rm().expect("it asks"), 1);
        assert_eq!(any_on(), Ok(Some(true)));
        assert_eq!(rm().expect("it asks"), 0);
        assert_eq!(names(), Ok(Vec::new()));
        assert_eq!(
            service::Service::of_this_home()
                .expect("a home")
                .installed(),
            None
        );
    });
}
