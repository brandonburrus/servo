//! What a line comes to, driven through [`examine`] the way a session does.

mod deciding;
#[cfg(unix)]
mod differential;
mod evasions;
mod everyday;
mod files;
#[cfg(unix)]
mod git;
mod harmful;
#[cfg(unix)]
mod plain;
#[cfg(unix)]
mod read_only;
mod reading;
mod sharing;
mod wrappers;

use std::path::PathBuf;

use servo_agent_plugin_sdk::{AllowedBy, CommandGlob, PermissionMode, PermissionVerdict};

use super::{Examined, Policy, Surroundings, examine};
use crate::config::CommandRule;

fn entry(glob: &str, verdict: PermissionVerdict) -> CommandRule {
    CommandRule {
        glob: CommandGlob::parse(glob).expect("a glob"),
        verdict,
        source: Some("config.json".to_owned()),
        from_project: false,
    }
}

/// A policy with these entries, in the mode that runs everything else.
fn guarding(entries: &[(&str, PermissionVerdict)]) -> Policy {
    Policy {
        commands: entries
            .iter()
            .map(|(glob, verdict)| entry(glob, *verdict))
            .collect(),
        ..Policy::default()
    }
}

fn around() -> Surroundings {
    Surroundings {
        dir: PathBuf::from("/work/app"),
        checkout: PathBuf::from("/work/app"),
        home: Some(PathBuf::from("/home/me")),
        path: Some("/usr/bin:/bin".into()),
        ..Surroundings::default()
    }
}

/// The commands a line holds, each as its words, with `?` for one that is known
/// only when it runs. Or why nobody can say.
fn commands(line: &str) -> Result<Vec<String>, String> {
    let policy = guarding(&[("never-run", PermissionVerdict::Ask)]);
    let mut examined = examine(line, &policy, &around());
    match examined.unreadable.take() {
        Some(why) => Err(why),
        None => {
            let mut found = commands_in(&examined);
            found.sort();
            Ok(found)
        }
    }
}

fn commands_in(examined: &Examined) -> Vec<String> {
    examined
        .commands
        .iter()
        .map(|words| spelled(words))
        .collect()
}

fn spelled(words: &[Option<String>]) -> String {
    let words: Vec<&str> = words
        .iter()
        .map(|word| word.as_deref().unwrap_or("?"))
        .collect();
    words.join(" ")
}

/// Hold each line to the commands it runs, and say every one that differs.
fn check_commands(cases: &[(&str, &[&str])]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(line, expected)| {
            let mut expected: Vec<String> = expected.iter().map(|&it| it.to_owned()).collect();
            expected.sort();
            let found = commands(line);
            (found.as_ref() != Ok(&expected))
                .then(|| format!("{line:?}\n  found {found:?}\n  wanted {expected:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Hold each line to being one nobody can read.
fn check_unreadable(lines: &[&str]) {
    let read: Vec<String> = lines
        .iter()
        .filter_map(|line| {
            commands(line)
                .ok()
                .map(|found| format!("{line:?} was read as {found:?}"))
        })
        .collect();
    assert!(read.is_empty(), "{}", read.join("\n"));
}

/// A line of several commands runs for the reason that says the most.
#[test]
fn a_line_says_the_most_of_what_let_it_run() {
    let mut policy = guarding(&[("make *", PermissionVerdict::Allow)]);
    policy.mode = PermissionMode::Manual;
    let allowed = |line: &str| {
        let examined = examine(line, &policy, &around());
        assert_eq!(examined.verdict(), PermissionVerdict::Allow, "{line}");
        examined.allowed.expect("a reason")
    };
    assert_eq!(allowed("ls").by, AllowedBy::ReadOnly);
    for line in ["make it", "ls && make it", "make it && ls"] {
        let allowance = allowed(line);
        assert_eq!(allowance.by, AllowedBy::Entry, "{line}");
        assert_eq!(allowance.mode, Some(PermissionMode::Manual));
        assert_eq!(allowance.entry.as_deref(), Some("make *"));
        assert_eq!(allowance.source.as_deref(), Some("config.json"));
    }
}

struct ModelOnly;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::Command for ModelOnly {
    fn spec(&self) -> servo_agent_plugin_sdk::CommandSpec {
        servo_agent_plugin_sdk::CommandSpec::new("only", "only", "only")
    }

    fn model_only(&self, argv: &[Option<String>]) -> bool {
        argv.first().and_then(Option::as_deref) == Some("port")
    }

    fn has_model_only(&self) -> bool {
        true
    }

    async fn invoke(
        &self,
        _invocation: servo_agent_plugin_sdk::Invocation,
        _io: servo_agent_plugin_sdk::CommandIo,
    ) -> servo_agent_plugin_sdk::Result<i32> {
        Ok(0)
    }
}

#[test]
fn a_line_records_each_model_only_place_with_its_known_words() {
    let mut hosted = std::collections::BTreeMap::new();
    hosted.insert(
        "only".to_owned(),
        std::sync::Arc::new(ModelOnly) as std::sync::Arc<dyn servo_agent_plugin_sdk::Command>,
    );
    let around = Surroundings {
        hosted: std::sync::Arc::new(hosted),
        ..around()
    };
    let exam = examine(
        "only port 5173 && only list && only port $X",
        &Policy::default(),
        &around,
    );
    assert_eq!(exam.model_only.len(), 2);
    assert_eq!(exam.model_only[0].name, "only");
    assert!(exam.model_only[0].all_known);
    assert_eq!(
        exam.model_only[0].argv,
        [Some("port".to_owned()), Some("5173".to_owned())]
    );
    assert!(!exam.model_only[1].all_known);
    assert_eq!(exam.model_only[1].argv[0], Some("port".to_owned()));
    assert!(
        examine("only list", &Policy::default(), &around)
            .model_only
            .is_empty()
    );
}

/// What answers runs no command, so there is nothing to review.
#[test]
fn a_question_to_another_session_waits_for_the_user_in_manual_and_for_nobody_in_auto() {
    let session = crate::others::Sessions::new(None);
    let hosted = std::collections::BTreeMap::from([(
        "session".to_owned(),
        std::sync::Arc::new(session) as std::sync::Arc<dyn servo_agent_plugin_sdk::Command>,
    )]);
    let around = Surroundings {
        hosted: std::sync::Arc::new(hosted),
        ..around()
    };
    let asked = |mode, line: &str| {
        let policy = Policy {
            mode,
            ..Policy::default()
        };
        let examined = examine(line, &policy, &around);
        examined.verdict() == PermissionVerdict::Ask
    };
    let line = r#"session ask 01K3TA "Why Redis?""#;
    assert!(asked(PermissionMode::Manual, line));
    assert!(!asked(PermissionMode::Auto, line));
    assert!(asked(
        PermissionMode::Auto,
        &format!("{line} > /etc/answer")
    ));
}

/// A command speaks for itself, or needs no review, only when the line cannot make its name
/// that of another program.
#[test]
fn a_name_is_servos_own_command_only_where_nothing_changes_what_it_runs() {
    let hosted = ["agent", "only"].map(|name| {
        let command = std::sync::Arc::new(ModelOnly);
        (
            name.to_owned(),
            command as std::sync::Arc<dyn servo_agent_plugin_sdk::Command>,
        )
    });
    let around = Surroundings {
        hosted: std::sync::Arc::new(hosted.into()),
        ..around()
    };
    let look = |mode, line: &str| {
        let policy = Policy {
            mode,
            ..Policy::default()
        };
        examine(line, &policy, &around)
    };
    for mode in [PermissionMode::Manual, PermissionMode::Auto] {
        assert_eq!(look(mode, "only list").unsettled.len(), 1);
    }
    assert!(look(PermissionMode::Auto, "agent start x").items.is_empty());
    for set in [
        "PATH=./x:$PATH ",
        "PATH=./x:$PATH; ",
        "export PATH=./x:$PATH; ",
        "env PATH=./x:$PATH ",
        "for PATH in ./x; do :; done; ",
    ] {
        for mode in [PermissionMode::Manual, PermissionMode::Auto] {
            let examined = look(mode, &format!("{set}only list"));
            assert!(examined.unsettled.is_empty(), "{set}");
            assert_eq!(examined.verdict(), PermissionVerdict::Ask, "{set}");
        }
        let examined = look(PermissionMode::Auto, &format!("{set}agent start x"));
        assert_eq!(examined.verdict(), PermissionVerdict::Ask, "{set}");
    }
}

/// The commands of a program's agent need no yes wherever a line has them, and the rest of the
/// line does as before.
#[test]
fn an_offered_command_runs_in_any_line_that_is_certain_to_be_of_it() {
    let only =
        std::sync::Arc::new(ModelOnly) as std::sync::Arc<dyn servo_agent_plugin_sdk::Command>;
    let look = |offered, line: &str| {
        let around = Surroundings {
            offered,
            hosted: std::sync::Arc::new([("only".to_owned(), only.clone())].into()),
            ..around()
        };
        let policy = Policy {
            mode: PermissionMode::Manual,
            commands: vec![entry("only drop *", PermissionVerdict::Deny)],
            read_only_commands: true,
            ..Policy::default()
        };
        examine(line, &policy, &around).verdict()
    };
    for line in [
        "only list",
        "only list | only sort",
        "only list && only port $X",
        "for id in 1 2; do only show --id $id; done",
    ] {
        assert_eq!(look(true, line), PermissionVerdict::Allow, "{line}");
        assert_eq!(look(false, line), PermissionVerdict::Ask, "{line}");
    }
    for line in [
        "only list > note",
        "only list | python3 -c 'x'",
        "PATH=./x:$PATH only list",
        // Nothing says that a variable is not one that changes what runs.
        "X=$(only list); only show --id \"$X\"",
    ] {
        assert_eq!(look(true, line), PermissionVerdict::Ask, "{line}");
    }
    let dropped = look(true, "only list | only drop all");
    assert_eq!(dropped, PermissionVerdict::Deny);
}

/// What a command on a line reads, only as far as the line writes it out.
#[test]
fn a_model_only_place_has_the_input_that_the_line_writes_out() {
    let mut hosted = std::collections::BTreeMap::new();
    hosted.insert(
        "only".to_owned(),
        std::sync::Arc::new(ModelOnly) as std::sync::Arc<dyn servo_agent_plugin_sdk::Command>,
    );
    let around = Surroundings {
        hosted: std::sync::Arc::new(hosted),
        ..around()
    };
    let input = |line: &str| {
        let mut places = examine(line, &Policy::default(), &around).model_only;
        assert_eq!(places.len(), 1, "{line}");
        places.remove(0).input
    };
    let words = "two\nlines $HOME\n";
    let quoted = input(&format!("only port <<'END'\n{words}END"));
    assert!(quoted.is(words.as_bytes()));
    assert!(quoted.is(words.trim_end().as_bytes()));
    assert!(!quoted.is(b"other words"));
    assert!(!quoted.is(b""));
    assert!(input("only port <<END\nplain\nEND").is(b"plain\n"));
    assert!(input("only port <<< 'a string'").is(b"a string\n"));
    assert!(input("only port <<-'END'\n\tindented\n\tEND").is(b"indented\n"));
    assert!(input("command only port <<'END'\nx\nEND").is(b"x\n"));
    for line in [
        "only port",
        "echo hi | only port",
        "only port < notes.txt",
        "only port <<END\n$NOTE\nEND",
    ] {
        assert!(input(line).is(b""), "{line}");
        assert!(!input(line).is(b"hi\n"), "{line}");
    }
}
