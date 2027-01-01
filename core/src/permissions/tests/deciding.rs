//! What the entries, the mode, and the owner's answers make of a line.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Command, CommandGlob, CommandIo, CommandSpec, Invocation, PermissionCause, PermissionItem,
    PermissionMode, PermissionModeSource, PermissionVerdict, Result as SdkResult,
};

use super::{around, guarding};
use crate::permissions::examine::Unsettled;
use crate::permissions::{Allowed, Examined, Policy, Surroundings, examine, examine_command};

const ALLOW: PermissionVerdict = PermissionVerdict::Allow;
const ASK: PermissionVerdict = PermissionVerdict::Ask;
const DENY: PermissionVerdict = PermissionVerdict::Deny;

fn manual(entries: &[(&str, PermissionVerdict)]) -> Policy {
    Policy {
        mode: PermissionMode::Manual,
        ..guarding(entries)
    }
}

fn answered(policy: Policy, globs: &[&str]) -> Policy {
    Policy {
        answers: globs
            .iter()
            .map(|glob| Allowed::Command(CommandGlob::parse(glob).expect("a glob")))
            .collect(),
        ..policy
    }
}

fn decided(line: &str, policy: &Policy) -> Examined {
    examine(line, policy, &around())
}

fn words(item: &PermissionItem) -> String {
    super::spelled(&item.words)
}

#[test]
fn the_first_row_that_applies_decides_a_command() {
    let mode = |mode| PermissionCause::mode(mode, None);
    let entry = |glob: &str| PermissionCause::entry(glob, Some("config.json".to_owned()));
    let every = [("cargo", DENY), ("cargo t*", ASK), ("cargo test", ALLOW)];
    for (policy, expected) in [
        // A refusal wins over an answer, a question, and an entry that allows it.
        (guarding(&every), Some((DENY, entry("cargo")))),
        (
            answered(manual(&every), &["cargo"]),
            Some((DENY, entry("cargo"))),
        ),
        // An answer wins over a question.
        (answered(manual(&every[1..]), &["cargo test"]), None),
        (answered(guarding(&every[1..]), &["cargo"]), None),
        (
            answered(guarding(&every[1..]), &["cargo build"]),
            Some((ASK, entry("cargo t*"))),
        ),
        // A question wins over an entry that allows it, in every mode.
        (guarding(&every[1..]), Some((ASK, entry("cargo t*")))),
        (manual(&every[1..]), Some((ASK, entry("cargo t*")))),
        (manual(&every[2..]), None),
        // Nothing names it, so the mode decides.
        (guarding(&[("git", DENY)]), None),
        (
            manual(&[("git", DENY)]),
            Some((ASK, mode(PermissionMode::Manual))),
        ),
    ] {
        let examined = decided("cargo test --all", &policy);
        let found = examined
            .items
            .first()
            .map(|item| (item.verdict, item.cause.clone()));
        assert_eq!(found, expected, "{policy:?}");
        assert!(examined.items.len() <= 1);
        assert_eq!(
            examined.verdict(),
            expected.map_or(ALLOW, |(verdict, _)| verdict)
        );
    }
}

#[test]
fn the_mode_behind_a_question_names_the_file_that_chose_it() {
    let policy = Policy {
        mode_source: PermissionModeSource::Config("project.json".to_owned()),
        ..manual(&[])
    };
    assert_eq!(
        decided("make", &policy).items[0].cause,
        PermissionCause::mode(PermissionMode::Manual, Some("project.json".to_owned()))
    );
}

#[test]
fn a_line_is_as_strict_as_its_strictest_part() {
    let policy = guarding(&[("rm", DENY), ("git push", ASK), ("make", ALLOW)]);
    for (line, expected) in [
        ("make && ls", ALLOW),
        ("make && git push", ASK),
        ("git push; rm x", DENY),
        ("echo $(git push) | sudo rm x", DENY),
        ("git status", ALLOW),
        ("git $X", ASK),
        ("$(true) rm x", ASK),
    ] {
        assert_eq!(decided(line, &policy).verdict(), expected, "{line}");
    }
}

#[test]
fn an_item_says_where_its_command_is_in_the_line() {
    let policy = guarding(&[("rm", ASK)]);
    for (line, expected) in [
        ("cd / && rm x", Some("rm x")),
        ("FOO=1 rm x > out 2>&1; b", Some("rm x")),
        ("rm > out x", Some("rm > out x")),
        ("echo \"é $(rm é)\"", Some("rm é")),
        ("echo ${x:-1} `rm x`", Some("rm x")),
        ("echo $(a $(b; rm x))", Some("rm x")),
        ("echo $(a # c\nrm x)", Some("rm x")),
        ("a=\"$(a # c\nrm x)\"", Some("rm x")),
        ("cat <<E | a $(rm x)\nb\nE", Some("rm x")),
        ("cat <<E\nb $(rm x)\nE", Some("rm x")),
        ("cat <(rm x)", Some("rm x")),
        ("a=$(rm x)", Some("rm x")),
        ("export a=\"$(rm x)\"", Some("rm x")),
        ("env -u A B=c rm x", Some("rm x")),
        ("time rm x", Some("rm x")),
        ("find . -exec rm {} \\;", Some("rm {}")),
        ("a | xargs rm -f", Some("rm -f")),
        ("{rm,x}", Some("{rm,x}")),
        ("r\"m\" x", Some("r\"m\" x")),
        ("r\\\nm x", Some("r\\\nm x")),
        // It is not in the line as written.
        ("bash -c 'rm x'", None),
        ("eval rm x", None),
        ("trap 'rm x' EXIT", None),
        ("echo ${x:-$(rm x)}", None),
        ("echo `echo \\`rm x\\``", None),
        ("bash <<'EOF'\nrm x\nEOF", None),
        ("env -S 'rm x'", None),
    ] {
        let examined = decided(line, &policy);
        assert_eq!(examined.unreadable, None, "{line:?}");
        let [item] = examined.items.as_slice() else {
            panic!("{line:?} raises one question: {:?}", examined.items);
        };
        let marked = item
            .start
            .zip(item.end)
            .map(|(start, end)| line.get(start..end).expect("a part of the line"));
        assert_eq!(marked, expected, "{line:?}");
    }
}

#[test]
fn the_same_command_twice_is_one_question() {
    let examined = decided("rm x; rm x; rm y", &guarding(&[("rm", ASK)]));
    let found: Vec<String> = examined.items.iter().map(words).collect();
    assert_eq!(found, ["rm x", "rm y"]);
}

#[test]
fn a_line_that_cannot_be_read_is_asked_about_where_anything_could_be() {
    let line = "$X y";
    for (policy, asked) in [
        (guarding(&[]), false),
        (guarding(&[("make", ALLOW)]), false),
        (guarding(&[("rm", ASK)]), true),
        (guarding(&[("rm", DENY)]), true),
        (manual(&[]), true),
        (manual(&[("rm", DENY)]), true),
        // No glob describes it, so no answer covers it.
        (answered(manual(&[("*", ALLOW)]), &["*"]), true),
    ] {
        let examined = decided(line, &policy);
        assert_eq!(examined.unreadable.is_some(), asked, "{policy:?}");
        assert_eq!(examined.verdict(), if asked { ASK } else { ALLOW });
        assert!(examined.items.is_empty());
    }
}

#[test]
fn a_part_that_is_refused_is_refused_when_the_rest_cannot_be_read() {
    let examined = decided("rm x; eval \"$Y\"", &guarding(&[("rm", DENY)]));
    assert_eq!(examined.verdict(), DENY);
    assert_eq!(words(&examined.items[0]), "rm x");
    assert!(examined.unreadable.is_some());
}

/// A folder of programs that do nothing.
#[cfg(unix)]
fn programs(folder: &Path, names: &[&str]) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(folder).expect("a folder");
    for name in names {
        let program = folder.join(name);
        std::fs::write(&program, "#!/bin/sh\n").expect("a program");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("runnable");
    }
}

#[cfg(unix)]
#[test]
fn an_entry_allows_a_command_written_with_a_path_only_when_it_is_the_real_one() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    let (work, bin) = (root.join("work"), root.join("bin"));
    programs(&work.join("x"), &["cargo"]);
    programs(&bin, &["cargo"]);
    std::os::unix::fs::symlink(bin.join("cargo"), work.join("same")).expect("a link");
    let around = Surroundings {
        dir: work.clone(),
        checkout: work,
        path: Some(bin.clone().into()),
        ..around()
    };
    let real = format!("{}/cargo test", bin.display());
    for policy in [
        manual(&[("cargo test", ALLOW), ("./x/cargo build", ALLOW)]),
        answered(manual(&[]), &["cargo test", "./x/cargo build"]),
    ] {
        for (line, allowed) in [
            ("cargo test", true),
            (real.as_str(), true),
            ("../bin/cargo test", true),
            ("./x/cargo test", false),
            ("x/cargo test", false),
            ("./missing/cargo test", false),
            // From there it is the same file, and from here it is none.
            ("cd ../bin && ./cargo test", true),
            ("cd \"$X\" && ./cargo test", false),
            // The glob writes the path itself.
            ("./x/cargo build", true),
        ] {
            let examined = examine(line, &policy, &around);
            let asks = examined
                .items
                .iter()
                .any(|item| words(item).contains("cargo"));
            assert_eq!(!asks, allowed, "{line}: {examined:?}");
        }
    }
    // An entry that asks or refuses goes by the last part alone.
    for verdict in [ASK, DENY] {
        let policy = guarding(&[("cargo", verdict)]);
        assert_eq!(
            examine("./x/cargo test", &policy, &around).verdict(),
            verdict
        );
    }
}

struct Hosted;

#[async_trait]
impl Command for Hosted {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("job", "starts things", "")
    }

    fn starts(&self, argv: &[String]) -> Option<usize> {
        argv.iter()
            .position(|word| word == "--")
            .map(|divider| divider + 1)
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> SdkResult<i32> {
        Ok(0)
    }
}

fn hosting() -> Surroundings {
    let hosted: BTreeMap<String, Arc<dyn Command>> =
        BTreeMap::from([("job".to_owned(), Arc::new(Hosted) as Arc<dyn Command>)]);
    Surroundings {
        hosted: Arc::new(hosted),
        ..around()
    }
}

#[test]
fn a_servo_command_nothing_else_settled_is_left_to_its_own_word() {
    let asked = |line: &str, policy: &Policy| {
        let examined = examine(line, policy, &hosting());
        let items: Vec<String> = examined.items.iter().map(words).collect();
        (items, examined.unsettled)
    };
    let job = |item, argv: &[&str]| Unsettled {
        item,
        name: "job".to_owned(),
        argv: argv.iter().map(|&word| word.to_owned()).collect(),
    };

    assert_eq!(
        asked("make; job logs x", &manual(&[])),
        (
            vec!["make".to_owned(), "job logs x".to_owned()],
            vec![job(1, &["logs", "x"])]
        )
    );
    // What it starts is a command of its own.
    assert_eq!(
        asked("job start -- npm i", &manual(&[("npm", ALLOW)])),
        (
            vec!["job start -- npm i".to_owned()],
            vec![job(0, &["start", "--", "npm", "i"])]
        )
    );
    // It cannot speak for words nobody knows.
    assert_eq!(
        asked("job logs \"$X\"", &manual(&[])),
        (vec!["job logs ?".to_owned()], Vec::new())
    );
    // Something else settled it.
    assert_eq!(asked("job logs", &guarding(&[("rm", ASK)])).1, []);
    assert_eq!(asked("job logs", &manual(&[("job", ALLOW)])).0.len(), 0);
    assert_eq!(asked("job logs", &manual(&[("job", ASK)])).1, []);
    assert_eq!(
        asked("job start -- npm i", &guarding(&[("npm", DENY)])).0,
        ["npm i"]
    );
    // A program of the same name in the project is not it.
    assert_eq!(asked("./job logs", &manual(&[])).1, []);
}

/// What a Servo command says about itself leaves out the file the shell writes its
/// output to.
#[test]
fn a_servo_command_does_not_speak_for_where_its_output_goes() {
    for (line, speaks) in [
        ("job logs", true),
        ("job logs > /dev/null", true),
        ("job logs > a", false),
        ("job logs >> a", false),
        ("{ job logs; } 2> a", false),
    ] {
        let examined = examine(line, &manual(&[]), &hosting());
        assert_eq!(examined.items.len(), 1, "{line}");
        assert_eq!(!examined.unsettled.is_empty(), speaks, "{line}");
    }
}

/// Two commands of the same words are one question, which stays when one of them cannot
/// speak for itself.
#[test]
fn a_servo_command_does_not_speak_for_another_of_the_same_words() {
    for (line, speaks) in [
        ("job logs; job logs", true),
        ("job logs; job logs > a", false),
        ("job logs > a; job logs", false),
        ("job logs; job logs; job logs >> a", false),
        ("job logs; job logs x > a", true),
    ] {
        let examined = examine(line, &manual(&[]), &hosting());
        let words: HashSet<_> = examined.items.iter().map(|item| &item.words).collect();
        assert_eq!(words.len(), examined.items.len(), "{line}");
        let settled = examined
            .unsettled
            .iter()
            .any(|unsettled| unsettled.item == 0);
        assert_eq!(settled, speaks, "{line}");
    }
}

/// `> file` empties a file and no command is there to ask about.
#[test]
fn a_file_opened_with_no_command_is_asked_about_in_manual() {
    let raised = |line: &str, policy: &Policy| -> Vec<String> {
        examine(line, policy, &around())
            .items
            .iter()
            .map(|item| match (&item.path, item.access) {
                (Some(path), Some(access)) => format!("{} {path}", access.as_str()),
                _ => words(item),
            })
            .collect()
    };
    let one: &[&str] = &["write /work/app/a"];
    let cases: &[(&str, &[&str])] = &[
        ("> a", one),
        (">> a", one),
        ("&> a", one),
        ("[[ x ]] > a", one),
        ("{ y=${x?text}; } 2> a", one),
        ("y=1 > a", one),
        ("(y=1) > a", one),
        ("((1)) > a", one),
        ("if [[ x ]]; then y=1; fi > a", one),
        ("for x in 1 2; do y=$x; done > a", one),
        ("> a > b", &["write /work/app/a", "write /work/app/b"]),
        ("cd b && > a", &["write /work/app/b/a"]),
        ("> \"$X\"", &["write ..."]),
        ("[[ x ]] < /dev/tcp/x/80", &["read /dev/tcp/x/80"]),
        // These open nothing that matters, or a command is asked about for it.
        ("> /dev/null", &[]),
        ("< a", &[]),
        ("[[ x ]] 2>&1", &[]),
        ("make > a", &["make > a"]),
        ("{ make; } > a", &["make"]),
        ("x=$(make > a)", &["make > a"]),
    ];
    for (line, expected) in cases {
        let mut found = raised(line, &manual(&[]));
        let mut expected: Vec<String> = expected.iter().map(|it| it.replace(" > a", "")).collect();
        found.sort();
        expected.sort();
        assert_eq!(found, expected, "{line}");
        let mode = manual(&[]).mode_source;
        assert_eq!(mode, servo_agent_plugin_sdk::PermissionModeSource::Default);
    }
    assert!(
        raised("> a", &guarding(&[("rm", ASK)])).is_empty(),
        "in all"
    );

    // A rule or an answer about the file settles it.
    let file = |verdict| crate::config::GuardedFile {
        rule: servo_agent_plugin_sdk::FileRule::new(
            servo_agent_plugin_sdk::PathGlob::parse("a").expect("a glob"),
            servo_agent_plugin_sdk::PermissionAccess::Write,
            verdict,
        ),
        source: None,
    };
    let with = |verdict| Policy {
        files: vec![file(verdict)],
        ..manual(&[])
    };
    assert!(raised("> a", &with(ALLOW)).is_empty());
    assert_eq!(raised("> b", &with(ALLOW)), ["write /work/app/b"]);
    assert_eq!(raised("> a", &with(DENY)), one, "once");
    let answered = Policy {
        answers: vec![crate::permissions::Allowed::File(
            servo_agent_plugin_sdk::PathGlob::parse("/work/app/a").expect("a glob"),
            servo_agent_plugin_sdk::PermissionAccess::Write,
        )],
        ..manual(&[])
    };
    assert!(raised("> a", &answered).is_empty());
    let item = &examine("> a", &manual(&[]), &around()).items[0];
    assert_eq!(item.suggested.as_deref(), Some("/work/app/a"));
}

#[test]
fn a_command_is_decided_again_as_it_was_invoked() {
    let argv =
        |words: &[&str]| -> Vec<String> { words.iter().map(|&word| word.to_owned()).collect() };
    let examined = examine_command(
        &argv(&["job", "start", "--", "git", "push"]),
        &guarding(&[("git push", DENY)]),
        &hosting(),
    );
    assert_eq!(examined.verdict(), DENY);
    assert_eq!(words(&examined.items[0]), "git push");

    let examined = examine_command(&argv(&["job", "logs", "a b"]), &manual(&[]), &hosting());
    assert_eq!(examined.unsettled.len(), 1);
    assert_eq!(examined.unsettled[0].argv, ["logs", "a b"]);
    assert_eq!(examined.items[0].start, None);

    // Its words are words, whatever is in them.
    let examined = examine_command(
        &argv(&["job", "$(git push)", "*"]),
        &guarding(&[("git", DENY)]),
        &hosting(),
    );
    assert_eq!(examined.verdict(), ALLOW);
}

#[test]
fn servo_does_not_run_with_its_own_variables_changed() {
    let policy = guarding(&[("rm", ASK)]);
    for line in [
        "SERVO_BASH= servo run x",
        "SERVO_HOME=/x /usr/local/bin/servo",
        "env -u SERVO_BASH servo run x",
        "env --unset=SERVO_BASH servo run x",
        "env -i servo run x",
        "env - servo run x",
        "env SERVO_X=1 bash -c 'servo run x'",
        "exec -c servo run x",
        "sudo servo run x",
        "unset SERVO_TOKEN; servo run x",
        "export SERVO_HOME=/x; servo run x",
        "export -n SERVO_BASH; servo run x",
        "declare +x SERVO_BASH; servo",
        "SERVO_X=1; servo",
        "read SERVO_X; servo",
        "servo run x & unset SERVO_X",
        "for SERVO_X in a; do servo run x; done",
    ] {
        let examined = decided(line, &policy);
        assert_eq!(examined.verdict(), DENY, "{line}");
        assert!(
            matches!(examined.items[0].cause, PermissionCause::Guard { .. }),
            "{line}"
        );
    }
    for line in [
        "servo run x",
        "FOO=1 servo run x",
        "env -u FOO servo run x",
        "env -i make; servo run x",
        "SERVO_X=1 make; servo run x",
        "SERVO_X=1; make",
        "echo SERVO_X=1 servo",
    ] {
        assert_eq!(decided(line, &policy).verdict(), ALLOW, "{line}");
    }
    // With no permissions set there is nothing to get around.
    assert_eq!(
        decided("SERVO_BASH= servo", &Policy::default()).verdict(),
        ALLOW
    );
}

#[test]
fn a_question_suggests_a_glob_that_covers_its_command() {
    for (line, expected) in [
        ("cargo test --all", Some("cargo test")),
        ("git push origin main", Some("git push")),
        ("git -C x push", Some("git -C x push")),
        ("git -C ../api push origin", Some("git -C ../api push")),
        ("git -C x --no-pager push", Some("git -C x --no-pager push")),
        (
            "git --no-pager push origin main",
            Some("git --no-pager push origin"),
        ),
        ("kubectl -n prod get pods", Some("kubectl -n prod get")),
        ("cargo +nightly test --all", Some("cargo +nightly test")),
        ("npm --prefix=x run build", Some("npm --prefix=x run build")),
        ("npm --prefix x run build", Some("npm --prefix x run build")),
        ("git -C $X push", None),
        ("pytest -x tests/a.py", Some("pytest")),
        ("npm run build", Some("npm run build")),
        ("npm run", Some("npm run")),
        ("npm install left-pad", Some("npm install")),
        ("make", Some("make")),
        ("make -j4", Some("make")),
        ("make build/x", Some("make")),
        ("sleep 5", Some("sleep")),
        ("python3 x.py", Some("python3")),
        ("rm notes", Some("rm")),
        ("ssh host uptime", Some("ssh")),
        ("curl example", Some("curl")),
        ("fetch 'https://a.com/x?q=1'", Some("fetch https://a.com/*")),
        ("fetch --new a.com/", Some("fetch --new a.com/*")),
        ("fetch a.com", None),
        ("fetch 'https://a.com?x/y'", None),
        ("fetch --help", None),
        ("mcp-github create_issue x", Some("mcp-github create_issue")),
        ("git $X", Some("git")),
        ("git 'a b'", Some("git")),
        ("git 'p*'", Some("git")),
        ("./build.sh fast", Some("./build.sh fast")),
        ("'./my tool' x", None),
        ("'a*b' x", None),
        ("'a\nb'", None),
    ] {
        let examined = decided(line, &manual(&[]));
        let item = examined.items.first().expect("a question");
        assert_eq!(item.suggested.as_deref(), expected, "{line:?}");
        if let Some(glob) = &item.suggested {
            assert!(
                CommandGlob::parse(glob)
                    .expect("a glob")
                    .covers(&item.words),
                "{line:?}"
            );
        }
    }
    let refused = decided("rm x", &guarding(&[("rm", DENY)]));
    assert_eq!(refused.items[0].suggested, None);
}

#[cfg(unix)]
#[test]
fn an_answer_given_for_a_suggestion_settles_the_same_command() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    programs(&root.join("work"), &["cargo", "build.sh"]);
    programs(&root.join("bin"), &["cargo"]);
    let around = Surroundings {
        dir: root.join("work"),
        checkout: root.join("work"),
        path: Some(root.join("bin").into()),
        ..around()
    };
    let real = format!("{}/bin/cargo test", root.display());
    for (line, suggested) in [
        ("./cargo test", "./cargo test"),
        ("./build.sh", "./build.sh"),
        (&real, "cargo test"),
    ] {
        let first = examine(line, &manual(&[]), &around);
        let glob = first.items[0].suggested.clone().expect("a suggestion");
        assert_eq!(glob, suggested);
        let policy = answered(manual(&[]), &[&glob]);
        assert_eq!(examine(line, &policy, &around).verdict(), ALLOW, "{line}");
    }
}

#[test]
fn every_command_on_the_line_is_kept_for_when_one_is_invoked() {
    let examined = examine("job logs \"$X\"; job stop 1", &guarding(&[]), &hosting());
    let found: Vec<String> = examined
        .commands
        .iter()
        .map(|words| super::spelled(words))
        .collect();
    assert_eq!(found, ["job logs ?", "job stop 1"]);
}

#[test]
fn a_command_with_no_path_to_search_is_still_decided() {
    let around = Surroundings {
        path: None,
        dir: PathBuf::from("/nowhere"),
        ..around()
    };
    let policy = manual(&[("cargo", ALLOW)]);
    assert_eq!(examine("cargo test", &policy, &around).verdict(), ALLOW);
    assert_eq!(examine("./cargo test", &policy, &around).verdict(), ASK);
}

#[test]
fn an_entry_about_a_subcommand_is_met_behind_options_too() {
    let policy = guarding(&[
        ("git push", DENY),
        ("kubectl delete", ASK),
        ("git log", ALLOW),
    ]);
    for line in [
        "git push",
        "git -C x push origin",
        "git -c a=b --no-pager push",
        "git --git-dir=x push",
        "git -C \"$X\" push",
    ] {
        assert_eq!(decided(line, &policy).verdict(), DENY, "{line}");
    }
    assert_eq!(
        decided("kubectl -n prod delete pod", &policy).verdict(),
        ASK
    );
    for line in ["git log push", "git -C x status", "git commit -m push"] {
        assert_eq!(decided(line, &policy).verdict(), ALLOW, "{line}");
    }
    // Only a refusal or a question is read that widely.
    let manual = manual(&[("git log", ALLOW)]);
    assert_eq!(decided("git -c a=b log", &manual).verdict(), ASK);
}
