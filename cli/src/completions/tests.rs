use std::collections::BTreeSet;

use super::*;
use crate::args::{self, Access, Command};
use crate::takes::{self, Takes, Value};
use crate::verbs::{AgentAccess, BARE, VERBS};

fn line(typed: &str) -> Vec<String> {
    typed.split(' ').map(str::to_owned).collect()
}

/// The words offered for a line, the last of which is where the cursor is.
fn offered(typed: &str) -> Vec<String> {
    match complete(&line(typed)) {
        Offer::Words(words) => words.into_iter().map(|candidate| candidate.word).collect(),
        paths => panic!("{typed:?} offers {paths:?}"),
    }
}

/// The words that reach `verb`: `["session", "inspect"]`.
fn path_to(verb: &Verb) -> Vec<&'static str> {
    let parent = VERBS
        .iter()
        .find(|parent| parent.topic == verb.parent && verb.parent != HelpTopic::Root);
    let mut path = parent.map(path_to).unwrap_or_default();
    path.extend((!verb.name.is_empty()).then_some(verb.name));
    path
}

fn all_verbs() -> impl Iterator<Item = &'static Verb> {
    VERBS.iter().chain([&BARE])
}

/// Every flag spelled anywhere: in the table, in the source of the parsers, and in the
/// help pages.
fn every_flag() -> BTreeSet<String> {
    let mut flags: BTreeSet<String> = all_verbs()
        .flat_map(|verb| verb.takes.flags)
        .flat_map(|flag| flag.names)
        .map(|name| (*name).to_owned())
        .collect();
    let source = include_str!("../args.rs");
    for (open, dashes, close) in [("Long(\"", "--", '"'), ("Short('", "-", '\'')] {
        for (at, _) in source.match_indices(open) {
            let name = source[at + open.len()..].split(close).next();
            flags.extend(name.map(|name| format!("{dashes}{name}")));
        }
    }
    for verb in all_verbs() {
        let ends = |letter: char| !letter.is_ascii_alphanumeric() && letter != '-';
        let words = verb
            .help
            .split(ends)
            .filter(|word| word.trim_start_matches('-').len() < word.len() && !word.ends_with('-'));
        flags.extend(words.map(str::to_owned));
    }
    flags.retain(|flag| flag.len() > 1 && !matches!(flag.as_str(), "--help" | "-h"));
    assert!(
        flags.contains("--on-ask") && flags.contains("-q"),
        "{flags:?}"
    );
    flags
}

/// Whether the parser of `verb` knows `flag`, whatever it then says about the line.
fn parser_takes(verb: &Verb, flag: &str) -> bool {
    let mut words = path_to(verb);
    // It hands every flag on to the plugin, which wants a name first.
    if words == ["mcp", "add"] {
        words.push("a");
    }
    // Its flag belongs to the one subject that is a flag.
    if words == ["session", "inspect"] && flag != "--system-prompt" {
        words.push("--system-prompt");
    }
    // Read there only to say why not: a resumed session keeps its folder and its name.
    let kept = ["--worktree", "-w", "--no-worktree", "-W", "--name", "-n"];
    if words == ["session", "resume"] && kept.contains(&flag) {
        return false;
    }
    words.push(flag);
    words.push("1");
    let refusal = match args::parse(words.iter().map(OsString::from)) {
        Ok(_) => return true,
        Err(fail) => fail.message(),
    };
    let unknown = [
        format!("invalid option '{flag}'"),
        format!("{flag} is not a flag"),
        format!("{flag} is not an option"),
        format!("completions takes one shell, but {flag}"),
    ];
    !unknown
        .iter()
        .any(|unknown| refusal.contains(unknown.as_str()))
}

/// The table is what completions read, so it says exactly what the parsers take: a flag
/// that is added to one and not the other is a problem here.
#[test]
fn every_verb_declares_the_flags_its_parser_takes_and_no_other() {
    let mut problems = Vec::new();
    for verb in all_verbs() {
        for flag in every_flag() {
            let declared = verb
                .takes
                .flags
                .iter()
                .any(|known| known.names.contains(&flag.as_str()));
            let taken = parser_takes(verb, &flag);
            if declared != taken {
                let path = path_to(verb).join(" ");
                problems.push(format!(
                    "`servo {path}` {flag}: table {declared}, parser {taken}"
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A letter means one thing. `servo mcp` has the letters of `claude mcp add` instead.
#[test]
fn a_letter_is_short_for_the_same_flag_in_every_command() {
    let same = [
        ("-d", "--diagnostic"),
        ("-s", "--session"),
        ("-t", "--timeout"),
        ("-P", "--mode"),
    ];
    let mut meanings = std::collections::BTreeMap::new();
    for verb in all_verbs().filter(|verb| path_to(verb).first() != Some(&"mcp")) {
        for flag in verb.takes.flags {
            let long = flag.names[0];
            let letters = flag.names.iter().filter(|name| !name.starts_with("--"));
            for letter in letters.filter(|letter| !same.contains(&(**letter, long))) {
                let known = *meanings.entry(*letter).or_insert(long);
                assert_eq!(known, long, "{letter} in {:?}", path_to(verb));
            }
        }
    }
    assert_eq!(meanings["-e"], "--effort");
}

/// A short flag is read as the long one, whatever the parser then says about the line.
#[test]
fn a_short_flag_does_what_the_long_one_does() {
    for verb in all_verbs() {
        for flag in verb.takes.flags {
            let read = |name: &str| {
                let mut words = path_to(verb);
                let topic = verb.topic;
                if topic == HelpTopic::McpAdd {
                    words.push("a");
                }
                if topic == HelpTopic::SessionInspect {
                    words.push("--system-prompt");
                }
                words.push(name);
                words.extend((flag.value != Given::Never).then_some("x=1"));
                args::parse(words.iter().map(OsString::from)).map_err(|fail| fail.message())
            };
            for short in flag.names.iter().filter(|name| !name.starts_with("--")) {
                assert_eq!(
                    read(short),
                    read(flag.names[0]),
                    "{:?} {short}",
                    path_to(verb)
                );
            }
        }
    }
}

/// Whether a flag takes a value is also what the parser says.
#[test]
fn a_flag_takes_a_value_exactly_when_its_parser_wants_one() {
    for verb in all_verbs() {
        for flag in verb.takes.flags {
            let mut words = path_to(verb);
            if words == ["mcp", "add"] {
                words.push("a");
            }
            words.push(flag.names[0]);
            let missing = match args::parse(words.iter().map(OsString::from)) {
                Ok(_) => false,
                Err(fail) => {
                    let said = fail.message();
                    said.contains("missing argument")
                        || said.contains(&format!("{} takes", flag.names[0]))
                }
            };
            let always = matches!(flag.value, Given::Always(_));
            assert_eq!(missing, always, "{words:?}");
        }
    }
}

#[test]
fn every_flag_and_command_says_what_it_does() {
    // Named in the usage or the text of their pages only.
    let unlisted = ["--current"];
    for verb in all_verbs() {
        for flag in verb.takes.flags {
            // A group takes the flags of the listing it runs, whose page has them.
            let group = verbs::children(verb.topic).next().is_some();
            if (group && *verb != BARE) || unlisted.contains(&flag.names[0]) {
                continue;
            }
            let about = about::flag(verb.help, flag);
            let path = path_to(verb);
            assert!(!about.is_empty(), "{path:?} {}", flag.names[0]);
        }
    }
    for verb in VERBS.iter().filter(|verb| verbs::is_listed(verb)) {
        let page = verbs::page(verb.parent).map_or("", |parent| parent.help);
        assert!(
            !about::command(page, verb.name).is_empty(),
            "{:?}",
            path_to(verb)
        );
    }
}

#[test]
fn a_description_is_the_first_statement_of_its_row() {
    let page = "Usage: servo x\n\nOptions:\n  -m, --model <model>  With no command: work on \
                this\n                       `model`, or not. More\n      --max-time <time> Stop \
                after this long; exit 4\n      --effort LEVEL, --thinking LEVEL\n                        \
                Ask for a level (any)\n\nWords at the margin.\n";
    for (names, about) in [
        (&["--model"][..], "Work on this model, or not"),
        (&["--max-time"][..], "Stop after this long"),
        (&["--thinking"][..], "Ask for a level"),
        (&["--other"][..], ""),
    ] {
        let flag = Flag {
            names: Box::leak(names.to_vec().into_boxed_slice()),
            value: Given::Never,
        };
        assert_eq!(about::flag(page, &flag), about);
    }
}

#[test]
fn commands_complete_by_name_and_by_alias_when_no_name_fits() {
    assert_eq!(offered("ses"), ["session"]);
    assert!(offered("").contains(&"help".to_owned()));
    assert_eq!(offered("secret "), ["ls", "set", "get", "rm"]);
    assert_eq!(offered("secret r"), ["rm"]);
    assert_eq!(offered("secret re"), ["remove"]);
    assert_eq!(offered("session inspect re"), ["request", "response"]);
    assert_eq!(offered("-c a=b --cwd=. sandb"), ["sandbox"]);
    assert_eq!(offered("bogus "), [""; 0]);
}

#[test]
fn a_flag_that_opens_a_session_or_a_listing_rules_out_commands() {
    assert!(!offered("--model x ").contains(&"run".to_owned()));
    assert!(!offered("session --all ").contains(&"fork".to_owned()));
    assert!(offered("session --all ").contains(&"--json".to_owned()));
}

#[test]
fn flags_complete_with_the_short_form_only_when_it_is_typed() {
    assert_eq!(offered("run --per"), ["--permissions"]);
    assert_eq!(offered("run -q"), ["-q"]);
    let all = offered("run -");
    assert!(all.contains(&"--thinking".to_owned()) && all.contains(&"--help".to_owned()));
    assert!(!all.contains(&"-m".to_owned()));
    assert_eq!(offered("-c")[0], "-c");
    // Nothing completes a task, so its flags are what is left to say.
    assert!(offered("run fix ").contains(&"--json".to_owned()));
    assert_eq!(offered("run -- -"), [""; 0]);
    assert_eq!(offered("run --bogus "), [""; 0]);
}

#[test]
fn values_complete_after_a_space_and_after_an_equals_sign() {
    assert_eq!(offered("run --approve "), ["never", "always"]);
    assert_eq!(offered("run -q --approve=al"), ["--approve=always"]);
    assert_eq!(offered("run -qm x --approve ne"), ["never"]);
    assert_eq!(offered("completions "), SHELLS);
    assert_eq!(complete(&line("run --attach ")), Offer::Files);
    assert_eq!(complete(&line("run --cwd=sr")), Offer::Dirs);
    assert_eq!(complete(&line("session move 01A ")), Offer::Dirs);
}

#[test]
fn help_completes_the_commands_that_have_a_page() {
    assert_eq!(offered("help sess"), ["session"]);
    assert_eq!(offered("help session f"), ["fork"]);
    assert_eq!(offered("help session fork "), [""; 0]);
    assert_eq!(offered("help session --a"), [""; 0]);
}

#[test]
fn the_command_for_apps_is_not_offered() {
    assert!(!offered("").contains(&"rpc".to_owned()));
    assert!(!offered("").contains(&"app".to_owned()));
    assert!(!offered("").contains(&"web".to_owned()));
    assert_eq!(offered("rp"), [""; 0]);
    assert_eq!(offered("help rp"), [""; 0]);
}

#[test]
fn pages_and_plugins_complete_from_the_build() {
    assert_eq!(offered("docs use/sess"), ["use/sessions"]);
    let plugins = offered("plugin disable ");
    assert!(plugins.contains(&"skills".to_owned()) && !plugins.contains(&"core".to_owned()));
}

#[test]
fn an_answer_keeps_to_one_line_a_word() {
    let offer = Offer::Words(vec![
        Candidate::new("a", "one\ttwo\nthree\u{1b}[31m"),
        Candidate::new("b\nc", "dropped"),
        Candidate::new("d", ""),
    ]);
    let fish = printed(Shell::Fish, &offer);
    assert_eq!(fish, "words\na\tone two three\\u{1b}[31m\nd\n");
    assert_eq!(printed(Shell::Bash, &offer), "words\na\nd\n");
    assert_eq!(printed(Shell::Zsh, &Offer::Dirs), "dirs\n");
    let long = about::one_line(&"word ".repeat(40));
    assert!(long.chars().count() <= 80 && long.ends_with('\u{2026}'));
}

#[test]
fn a_word_from_bash_loses_its_quotes() {
    for (typed, plain) in [
        ("plain", "plain"),
        (r"a\ b", "a b"),
        (r#""a b"c"#, "a bc"),
        (r"'a\b'", r"a\b"),
        (r#""a\"b"#, "a\"b"),
        ("'open", "open"),
    ] {
        assert_eq!(unquoted(typed), plain, "{typed}");
    }
}

#[test]
fn the_command_line_names_a_shell_and_keeps_the_words_whole() {
    let parsed = |words: &[&str]| args::parse(words.iter().map(OsString::from));
    assert_eq!(
        parsed(&["completions", "zsh"]).expect("a script"),
        Command::Completions(CompletionsArgs::Script(Shell::Zsh))
    );
    assert_eq!(
        parsed(&["completions", "bash", "--", "run", "--", "--help", ""]).expect("an answer"),
        Command::Completions(CompletionsArgs::Answer {
            shell: Shell::Bash,
            words: ["run", "--", "--help", ""].map(OsString::from).to_vec(),
        })
    );
    for page in [
        &["completions", "-h"][..],
        &["completions", "zsh", "--help"],
    ] {
        assert_eq!(
            parsed(page).expect("a page"),
            Command::Help(HelpTopic::Completions)
        );
    }
    for (words, problem) in [
        (&["completions"][..], "completions needs a shell"),
        (
            &["completions", "tcsh"],
            "tcsh is not a shell servo completes in",
        ),
        (
            &["completions", "zsh", "x"],
            "completions takes one shell, but x came after it",
        ),
    ] {
        assert_eq!(parsed(words).expect_err("refused").to_string(), problem);
    }
}

#[test]
fn an_agent_neither_sees_nor_runs_completions() {
    let verb = verbs::page(HelpTopic::Completions).expect("a verb");
    assert!(matches!(verb.access, AgentAccess::Denied(_)));
    assert!(!args::help(HelpTopic::Root, Access::AgentBash).contains("completions"));
}

#[test]
fn a_verb_reads_its_words_in_order() {
    let Takes { words, .. } = &verbs::page(HelpTopic::SessionMove).expect("a verb").takes;
    assert_eq!(*words, [Value::Session, Value::Dir]);
}

/// The lists that are written by hand in `takes`, held to what they copy.
#[test]
fn a_hand_written_list_of_values_has_what_its_source_has() {
    let Value::OneOf(modes) = takes::PERMISSION_MODE else {
        panic!("a list");
    };
    assert_eq!(modes, ["all", "auto", "manual"]);
    for mode in modes {
        let line = ["--permissions", *mode];
        assert!(
            crate::args::parse_invocation(line.map(std::ffi::OsString::from)).is_ok(),
            "{mode}"
        );
    }
    let Value::OneOf(tools) = takes::IMPORT_FROM else {
        panic!("a list");
    };
    let named: Vec<&str> = servo_agent_plugin_sdk::IMPORT_TOOLS
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(tools, named);
}
