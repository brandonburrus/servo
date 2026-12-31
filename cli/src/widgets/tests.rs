use std::fs;
use std::time::Duration;

use tokio::io::AsyncReadExt as _;

use super::*;
use crate::tests::in_throwaway_home;

/// What a widget can and cannot do in the sandbox that it gets. Passes without trying where
/// there is none, unless `SERVO_TEST_BUBBLEWRAP` says otherwise.
#[test]
fn a_widget_is_held_to_what_the_owner_said_yes_to() {
    in_throwaway_home(
        "widgets::tests::a_widget_is_held_to_what_the_owner_said_yes_to",
        &[("OPENAI_API_KEY", "sk-1"), ("LANG", "C.UTF-8")],
        |root| {
            let root = fs::canonicalize(root).expect("a path");
            let home = root.join("home/.servo");
            fs::create_dir_all(home.join("sessions/ses_1")).expect("a folder");
            fs::write(home.join("sessions/ses_1/events.jsonl"), "theirs").expect("written");
            if cfg!(target_os = "linux") {
                let config = r#"{"sandbox": {"mode": "linux"}}"#;
                fs::write(home.join("config.json"), config).expect("written");
            }
            let host = Host::default();
            let runtime = crate::driving_runtime().expect("a runtime");
            if runtime.block_on(host.holds()).is_err() {
                let has_to = std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_some();
                assert!(
                    !has_to && cfg!(target_os = "linux"),
                    "a sandbox has to work here"
                );
                return;
            }
            let project = root.join("shop");
            for (file, text) in [("a.txt", "code"), (".env", "KEY=1"), ("../other.txt", "no")] {
                fs::create_dir_all(&project).expect("a folder");
                fs::write(project.join(file), text).expect("written");
            }
            let whole = home.join("widget-state/clock");
            let (files, state) = (whole.join("files-1"), whole.join("tmp"));
            fs::create_dir_all(&files).expect("a folder");
            fs::create_dir_all(&state).expect("a folder");
            fs::write(files.join("own.txt"), "own").expect("written");
            fs::write(home.join("widget-state/on.json"), "[]").expect("written");
            let run = |program: &str, args: &[&str]| {
                WidgetRun::new(program, &whole, &files, &state, &project)
                    .with_args(args.iter().map(ToString::to_string).collect())
            };
            let says = |run: WidgetRun| {
                runtime.block_on(async {
                    let mut started = host.start(run).await.expect("it starts");
                    let mut said = String::new();
                    let mut output = started.child.output();
                    let read = output.read_to_string(&mut said);
                    let read = tokio::time::timeout(Duration::from_secs(20), read);
                    read.await.expect("it ends").expect("text");
                    said
                })
            };
            let reads = format!(
                "for f in own.txt {p}/a.txt {p}/.env {p}/../other.txt {h}/sessions/ses_1/events.jsonl \
                 {h}/widget-state/on.json {h}/config.json; do cat \"$f\" 2>/dev/null || echo -; done; \
                 for f in own.txt {p}/a.txt $TMPDIR/kept; do (echo x >> \"$f\") 2>/dev/null \
                 && echo wrote || echo held; done; echo \"${{OPENAI_API_KEY:-none}}\"",
                p = project.display(),
                h = home.display(),
            );
            let said = says(run("sh", &["-c", &reads]));
            let words: Vec<&str> = said.split_whitespace().collect();
            assert_eq!(
                words,
                [
                    "own-", "-", "-", "-", "-", "-", "held", "held", "wrote", "none"
                ],
                "{said}"
            );
            let given = run("sh", &["-c", &reads])
                .with_project(Some(project.clone()))
                .with_closed(vec![project.join(".env")]);
            let said = says(given);
            assert!(said.starts_with("owncode-\n"), "{said}");
            assert!(!said.contains("KEY") && !said.contains("theirs"), "{said}");

            // Python and Node are there to write one in.
            let said = says(run(
                "python3",
                &["-c", "import json, time; print('python')"],
            ));
            assert_eq!(said, "python\n");
            // An app looks at a widget outside of every session.
            let args = vec!["-c".to_owned(), "echo alone".to_owned()];
            let alone = WidgetRun::new("sh", &whole, &files, &state, "").with_args(args);
            assert_eq!(says(alone), "alone\n");
            // What a command could have put there does not run.
            let own = project.join("tool");
            fs::write(&own, "#!/bin/sh\necho own").expect("written");
            let refused = run(&own.display().to_string(), &[]);
            let refused = runtime.block_on(host.start(refused)).expect_err("refused");
            assert!(
                refused.to_string().contains("which commands can write"),
                "{refused}"
            );
        },
    );
}

#[test]
fn without_a_sandbox_nothing_starts() {
    in_throwaway_home(
        "widgets::tests::without_a_sandbox_nothing_starts",
        &[],
        |root| {
            let config = r#"{"sandbox": {"mode": "off"}}"#;
            fs::create_dir_all(root.join("home/.servo")).expect("a folder");
            fs::write(root.join("home/.servo/config.json"), config).expect("written");
            let host = Host::default();
            let runtime = crate::driving_runtime().expect("a runtime");
            let held = runtime.block_on(host.holds()).expect_err("no sandbox");
            assert!(held.to_string().contains("the sandbox is off"), "{held}");
            let run = WidgetRun::new("sh", root, root, root, root);
            assert!(runtime.block_on(host.start(run)).is_err());
            let costs = runtime.block_on(host.costs()).expect("costs");
            assert_eq!(costs, WidgetCosts::new(Some(0.0), Some(0.0), Some(0.0)));
        },
    );
}
