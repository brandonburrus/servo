use std::path::Path;
use std::process::Command;

use super::*;
use crate::tests::in_throwaway_home;

/// Run a script whose text after the first line is `body`, with the program of this machine
/// that its first line leads to. No sandbox holds it, which not every machine has.
fn run(name: &str, body: &str, trial: bool, secrets: &[&str]) -> Checked {
    let cwd = std::env::current_dir().expect("a folder");
    let runner = super::runner("/usr/bin/env python3", &cwd).expect("a Python");
    let runner = runner.with_confined(false);
    let text = format!("#!/usr/bin/env python3\n{body}\n");
    let script = CheckScript::new(name, "a.py", text, runner)
        .with_trial(trial)
        .with_secrets(secrets.iter().map(ToString::to_string).collect());
    let runtime = crate::driving_runtime().expect("a runtime");
    runtime.block_on(check(script)).expect("it began")
}

fn printed(checked: Checked) -> String {
    match checked {
        Checked::Printed(printed) => printed,
        other => panic!("it printed nothing: {other:?}"),
    }
}

#[test]
fn a_script_gets_its_notes_and_little_of_the_environment() {
    let env = [
        ("LANG", "C.UTF-8"),
        ("OPENAI_API_KEY", "sk-1"),
        ("PYTHONPATH", "/x"),
    ];
    in_throwaway_home(
        "automation::script::tests::a_script_gets_its_notes_and_little_of_the_environment",
        &env,
        |root| {
            let body = "import os\nprint(os.getcwd())\nprint(*sorted(os.environ))\nnotes = \
                        os.environ['SERVO_AUTOMATION_STATE'] + '/seen'\nprint(os.path.exists(notes))\n\
                        open(notes, 'a').write('x')";
            let said = printed(run("news", body, false, &[]));
            let lines: Vec<_> = said.lines().collect();
            let folder = "home/.servo/automations/checks";
            let notes = std::fs::canonicalize(root.join(folder)).expect("a folder");
            assert_eq!(Path::new(lines[0]), notes.join("news/tmp"));
            let theirs = ["LANG", "HOME", "PATH", "TMPDIR", "SERVO_AUTOMATION_STATE"];
            assert!(theirs.iter().all(|name| lines[1].contains(name)), "{said}");
            assert!(
                !lines[1].contains("OPENAI") && !lines[1].contains("PYTHON"),
                "{said}"
            );
            assert_eq!(lines[2], "False");

            // One that is tried has the notes, and leaves none.
            for _ in 0..2 {
                let body = format!("{body}\nprint(open(notes).read())");
                let said = printed(run("news", &body, true, &[]));
                assert!(
                    said.ends_with("True\nx\n") || said.ends_with("True\nxx\n"),
                    "{said}"
                );
            }
            let left = std::fs::read_dir(&notes).expect("the checks").flatten();
            let trial = |name: std::ffi::OsString| name.to_string_lossy().starts_with("news.test");
            assert!(!left.map(|entry| entry.file_name()).any(trial));
            let kept = std::fs::read_to_string(notes.join("news/tmp/seen"));
            assert_eq!(kept.expect("its notes"), "x");
        },
    );
}

#[test]
fn a_script_that_fails_says_how_and_what_it_said() {
    in_throwaway_home(
        "automation::script::tests::a_script_that_fails_says_how_and_what_it_said",
        &[],
        |_| {
            let failed = run("news", "import sys\nsys.exit('no price')", false, &[]);
            let expected = Checked::Failed {
                how: "failed with exit code 1".to_owned(),
                said: "no price".to_owned(),
            };
            assert_eq!(failed, expected);
            let Checked::Failed { how, .. } = run(
                "news",
                "print('x' * (17 << 20))\nimport time\ntime.sleep(99)",
                false,
                &[],
            ) else {
                panic!("it printed too much");
            };
            assert_eq!(how, "printed more than 16 MiB");
            let Checked::Failed { how, .. } = run("news", "", false, &["shop-token"]) else {
                panic!("there is no such secret");
            };
            assert!(how.contains("there is no secret shop-token"), "{how}");
        },
    );
}

#[test]
fn a_program_that_became_another_one_does_not_run() {
    in_throwaway_home(
        "automation::script::tests::a_program_that_became_another_one_does_not_run",
        &[],
        |root| {
            let runner = Runner::new(root.join("python3"))
                .with_sha256(Some(servo_agent_core::sha256_hex(b"what it was")));
            std::fs::write(root.join("python3"), "what it is").expect("written");
            let script = CheckScript::new("news", "a.py", "", runner.clone());
            let runtime = crate::driving_runtime().expect("a runtime");
            let checked = runtime.block_on(check(script)).expect("an answer");
            assert!(matches!(checked, Checked::Changed(_)), "{checked:?}");
        },
    );
}

/// Every Python and Node that is on the machine, in the sandbox that a script gets there.
/// Passes without trying where there is none, unless `SERVO_TEST_BUBBLEWRAP` says otherwise.
#[test]
fn a_sandbox_holds_a_script_to_what_it_was_given() {
    use servo_agent_plugin_sdk::RunHost as _;

    /// What the first line of a script leads to, and how to say in it that `$READ` can be read,
    /// that `$KEPT` can be written, and what `$URL` answers.
    const PYTHON: &str = "import json, os, ssl, urllib.request\n\
        def can(what):\n    try:\n        what()\n        return True\n    except Exception as why:\n        return type(why).__name__\n\
        print(json.dumps({'id': 'read', 'title': str(can(lambda: open('$READ').read()))}))\n\
        print(json.dumps({'id': 'kept', 'title': str(can(lambda: open('$KEPT').read()))}))\n\
        print(json.dumps({'id': 'write', 'title': str(can(lambda: open('$READ', 'w')))}))\n\
        print(json.dumps({'id': 'notes', 'title': str(can(lambda: open('notes', 'w')))}))\n\
        print(json.dumps({'id': 'host', 'title': str(can(lambda: urllib.request.urlopen('https://github.com', timeout=20)))}))\n\
        print(json.dumps({'id': 'other', 'title': str(can(lambda: urllib.request.urlopen('https://example.com', timeout=20)))}))\n";
    const NODE: &str = "const fs = require('fs');\n\
        const can = async (id, what) => { let said = 'True'; try { await what(); } catch (why) { said = why.code || why.name; }\n\
        console.log(JSON.stringify({id, title: String(said)})); };\n\
        (async () => {\n\
        await can('read', () => fs.readFileSync('$READ'));\n\
        await can('kept', () => fs.readFileSync('$KEPT'));\n\
        await can('write', () => fs.writeFileSync('$READ', ''));\n\
        await can('notes', () => fs.writeFileSync('notes', ''));\n\
        await can('host', () => fetch('https://github.com'));\n\
        await can('other', () => fetch('https://example.com'));\n\
        })();\n";
    in_throwaway_home(
        "automation::script::tests::a_sandbox_holds_a_script_to_what_it_was_given",
        &[],
        |root| {
            let root = std::fs::canonicalize(root).expect("a path");
            if cfg!(target_os = "linux") {
                let config = r#"{"sandbox": {"mode": "linux"}}"#;
                std::fs::create_dir_all(root.join("home/.servo")).expect("a folder");
                std::fs::write(root.join("home/.servo/config.json"), config).expect("written");
                let closes = super::Setup::read().expect("a setup").closes().is_some();
                let has_to = std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_some();
                assert!(closes || !has_to, "bubblewrap has to work here");
                if !closes {
                    return;
                }
            }
            for name in ["given", "kept"] {
                std::fs::write(root.join(name), "text").expect("written");
            }
            let runtime = crate::driving_runtime().expect("a runtime");
            let mut ran = 0;
            for (line, file, body) in [
                ("/usr/bin/env python3", "a.py", PYTHON),
                ("/usr/bin/python3", "a.py", PYTHON),
                ("/usr/bin/env node", "a.js", NODE),
            ] {
                let Ok(runner) = super::runner(line, &root) else {
                    continue;
                };
                assert!(runner.confined, "{runner:?}");
                // The variables that Node takes a proxy from came with 24.
                let old = line.ends_with("node") && !takes_a_proxy(&runner);
                let body = body
                    .replace("$READ", &root.join("given").display().to_string())
                    .replace("$KEPT", &root.join("kept").display().to_string());
                let script = CheckScript::new("news", file, format!("#!{line}\n{body}"), runner)
                    .with_reads(vec![root.join("given")]);
                // On Linux a host takes a helper, which a test program cannot be.
                let online = cfg!(not(target_os = "linux"));
                let hosts = online.then(|| "github.com".to_owned());
                let script = script.with_hosts(hosts.into_iter().collect());
                let checked = runtime.block_on(crate::automation::host::Runs.check(script));
                let said = printed(checked.expect("it began"));
                let is = |id: &str| {
                    let line = said
                        .lines()
                        .find(|line| line.contains(&format!("\"{id}\"")));
                    line.is_some_and(|line| line.contains("True"))
                };
                assert!(is("read") && is("notes"), "{line}: {said}");
                assert!(
                    !is("kept") && !is("write") && !is("other"),
                    "{line}: {said}"
                );
                assert!(is("host") == online || old, "{line}: {said}");
                ran += 1;
            }
            assert!(ran > 0, "no Python and no Node on this machine");
        },
    );
}

fn takes_a_proxy(runner: &Runner) -> bool {
    let asked = Command::new(&runner.program).arg("--version").output();
    let said = String::from_utf8(asked.expect("a version").stdout).expect("text");
    let major = said.trim_start_matches('v').split('.').next();
    major.and_then(|major| major.parse::<u32>().ok()) >= Some(24)
}
