use std::path::PathBuf;

use super::*;

fn parse_args(args: &[&str]) -> Result<Command, Fail> {
    parse(args.iter().map(OsString::from))
}

#[test]
fn no_arguments_is_the_interactive_session() {
    assert_eq!(parse_args(&[]).unwrap(), Command::Tui(Box::default()));
}

#[test]
fn the_bash_marker_is_read_from_its_presence() {
    assert_eq!(Access::from_marker(None), Access::Human);
    assert_eq!(
        Access::from_marker(Some(std::ffi::OsStr::new("1"))),
        Access::AgentBash
    );
    assert_eq!(
        Access::from_marker(Some(std::ffi::OsStr::new(""))),
        Access::AgentBash
    );
}

#[test]
fn an_agent_bash_call_is_refused_the_interactive_surfaces() {
    let access = Access::AgentBash;
    for argv in [
        &[][..],
        &["session", "resume"][..],
        &["session", "resume", "01ABC"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        let fail = access
            .denied(&command)
            .unwrap_or_else(|| panic!("{argv:?} should be refused"));
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{argv:?}: {fail}"
        );
    }
    for argv in [
        &["run", "task"][..],
        &["session"][..],
        &["session", "ls"][..],
        &["session", "inspect", "--system-prompt"][..],
        &["plugin"][..],
        &["skill"][..],
        &["skill", "load", "review"][..],
        &["usage"][..],
        &["usage", "--json", "--since", "2026-12-01"][..],
        &["usage", "--session", "01ABC"][..],
        &["help", "usage"][..],
        &["--version"][..],
        &["--help"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        assert!(
            access.denied(&command).is_none(),
            "{argv:?} is still available"
        );
    }
    assert!(
        Access::Human.denied(&invoke(&[]).unwrap()).is_none(),
        "a person still opens the terminal"
    );
}

fn invoke(args: &[&str]) -> Result<Invocation, Fail> {
    parse_invocation(args.iter().map(OsString::from))
}

fn config(args: ConfigArgs) -> Command {
    Command::Config(args)
}

#[test]
fn config_reads_each_sub_command() {
    let list = config(ConfigArgs::List {
        json: false,
        resolved: false,
    });
    assert_eq!(parse_args(&["config"]).unwrap(), list);
    assert_eq!(parse_args(&["config", "list"]).unwrap(), list);
    assert_eq!(parse_args(&["config", "ls"]).unwrap(), list);
    assert_eq!(
        parse_args(&["config", "--json"]).unwrap(),
        config(ConfigArgs::List {
            json: true,
            resolved: false,
        })
    );
    assert_eq!(
        parse_args(&["config", "ls", "--json"]).unwrap(),
        config(ConfigArgs::List {
            json: true,
            resolved: false,
        })
    );
    assert_eq!(
        parse_args(&["config", "get", "tui.bash_verbosity"]).unwrap(),
        config(ConfigArgs::Get {
            key: "tui.bash_verbosity".to_owned(),
            resolved: false,
        })
    );
    assert_eq!(
        parse_args(&["config", "set", "tui.bash_verbosity", "output"]).unwrap(),
        config(ConfigArgs::Set {
            key: "tui.bash_verbosity".to_owned(),
            value: "output".to_owned()
        })
    );
    assert_eq!(
        parse_args(&["config", "unset", "tui.bash_verbosity"]).unwrap(),
        config(ConfigArgs::Unset {
            key: "tui.bash_verbosity".to_owned(),
        })
    );
    assert_eq!(
        parse_args(&["config", "edit"]).unwrap(),
        config(ConfigArgs::Edit)
    );
}

#[test]
fn a_config_value_that_looks_like_an_option_is_still_the_value() {
    for value in ["-5", "--json", "-h", "[\"A\", \"B\"]", ""] {
        assert_eq!(
            parse_args(&["config", "set", "k", value]).unwrap(),
            config(ConfigArgs::Set {
                key: "k".to_owned(),
                value: value.to_owned()
            }),
            "{value:?}"
        );
    }
}

#[test]
fn config_asks_for_its_help_pages() {
    for (argv, topic) in [
        (&["config", "--help"][..], HelpTopic::Config),
        (&["config", "get", "--help"][..], HelpTopic::ConfigGet),
        (&["config", "get", "-h"][..], HelpTopic::ConfigGet),
        (&["config", "set", "--help"][..], HelpTopic::ConfigSet),
        (&["config", "list", "--help"][..], HelpTopic::ConfigList),
        (&["config", "unset", "--help"][..], HelpTopic::ConfigUnset),
        (&["config", "edit", "--help"][..], HelpTopic::ConfigEdit),
        (&["help", "config"][..], HelpTopic::Config),
        (&["help", "config", "get"][..], HelpTopic::ConfigGet),
        (&["help", "config", "set"][..], HelpTopic::ConfigSet),
        (&["help", "config", "ls"][..], HelpTopic::ConfigList),
        (&["help", "config", "list"][..], HelpTopic::ConfigList),
        (&["help", "config", "unset"][..], HelpTopic::ConfigUnset),
        (&["help", "config", "edit"][..], HelpTopic::ConfigEdit),
    ] {
        assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
    }
    for topic in [
        HelpTopic::Config,
        HelpTopic::ConfigGet,
        HelpTopic::ConfigSet,
        HelpTopic::ConfigList,
        HelpTopic::ConfigUnset,
        HelpTopic::ConfigEdit,
    ] {
        let page = help(topic, Access::Human);
        assert!(page.starts_with("Usage: servo config"), "{page}");
        assert!(page.ends_with('\n'), "{page:?}");
    }
}

#[test]
fn a_malformed_config_command_is_a_usage_error() {
    for (argv, problem) in [
        (&["config", "get"][..], "config get needs a key"),
        (&["config", "unset"][..], "config unset needs a key"),
        (&["config", "get", "a", "b"][..], "config get takes one key"),
        (
            &["config", "unset", "a", "b"][..],
            "config unset takes one key",
        ),
        (&["config", "set"][..], "config set needs a key and a value"),
        (&["config", "set", "k"][..], "config set k needs a value"),
        (
            &["config", "set", "k", "v", "w"][..],
            "takes one value, but w",
        ),
        (&["config", "frob"][..], "config frob is not a sub-command"),
        (&["config", "--all"][..], "--all"),
        (&["config", "edit", "x"][..], "x"),
        (&["config", "ls", "--all"][..], "--all"),
        (&["config", "get", "--json"][..], "--json"),
        (&["config", "set", "--json"][..], "--json"),
        (&["help", "config", "frob"][..], "frob is not a subject"),
    ] {
        let fail = parse_args(argv).unwrap_err();
        assert!(fail.to_string().contains(problem), "{argv:?}: {fail}");
    }
}

#[test]
fn overrides_come_before_the_command_in_order() {
    let invocation = invoke(&["-c", "a=1", "-c", "b.c=two", "run", "task"]).unwrap();
    assert!(matches!(invocation.command, Command::Run(_)));
    let keys: Vec<String> = invocation
        .overrides
        .iter()
        .map(|item| format!("{}={}", item.key.join("."), item.value))
        .collect();
    assert_eq!(keys, vec!["a=1".to_owned(), "b.c=\"two\"".to_owned()]);
    let bare = invoke(&["-c", "tui.bash_verbosity=output"]).unwrap();
    assert_eq!(bare.command, Command::Tui(Box::default()));
    assert_eq!(bare.overrides.len(), 1);
    let glued = invoke(&["-ctui.bash_verbosity=output", "session"]).unwrap();
    assert_eq!(glued.overrides.len(), 1);
    assert!(invoke(&["run", "task"]).unwrap().overrides.is_empty());
    assert_eq!(
        invoke(&["-c", "a=1", "--version"]).unwrap().command,
        Command::Version
    );
    assert_eq!(
        invoke(&["-c", "a=1", "-h"]).unwrap().command,
        Command::Help(HelpTopic::Root)
    );
}

#[test]
fn a_malformed_override_is_a_usage_error() {
    for (argv, problem) in [
        (&["-c"][..], "missing argument"),
        (&["-c", "nokey"][..], "no =value"),
        (&["-c", "=v"][..], "empty key segment"),
        (&["run", "-c", "a=1", "task"][..], "-c"),
        (&["--frob"][..], "--frob"),
    ] {
        let fail = invoke(argv).unwrap_err();
        assert!(fail.to_string().contains(problem), "{argv:?}: {fail}");
    }
}

#[test]
fn an_agent_bash_call_cannot_read_or_change_config() {
    for argv in [
        &["config"][..],
        &["config", "get", "model.default"][..],
        &["config", "set", "sandbox.mode", "none"][..],
        &["config", "list", "--json"][..],
        &["config", "unset", "sandbox.mode"][..],
        &["config", "edit"][..],
        &["config", "--help"][..],
        &["help", "config"][..],
        &["help", "config", "set"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        let fail = Access::AgentBash
            .denied(&command)
            .unwrap_or_else(|| panic!("{argv:?} should be refused"));
        assert!(
            fail.to_string().contains("servo config"),
            "{argv:?}: {fail}"
        );
        assert!(Access::Human.denied(&command).is_none(), "{argv:?}");
    }
    let overrides = invoke(&["-c", "sandbox.mode=none", "run", "task"])
        .unwrap()
        .overrides;
    let fail = Access::AgentBash
        .denies_overrides(&overrides)
        .expect("an override is refused");
    assert!(fail.to_string().contains("-c"), "{fail}");
    assert!(Access::Human.denies_overrides(&overrides).is_none());
    assert!(Access::AgentBash.denies_overrides(&[]).is_none());
    let run = parse_args(&["run", "task"]).expect("a run");
    let doctor = parse_args(&["doctor"]).expect("a doctor report");
    for name in ["SERVO_MODELS_DEV_URL", "SERVO_API_KEY_ENV"] {
        let fail = Access::AgentBash
            .denies_env_overrides_with(&run, |asked| (asked == name).then(|| "x".into()))
            .expect("an env override is refused");
        assert!(fail.to_string().contains(name), "{fail}");
    }
    let fail = Access::AgentBash
        .denies_env_overrides_with(&run, |name| {
            (name == "SERVO_BASE_URL").then(|| "http://x".into())
        })
        .expect("an env override is refused");
    assert!(fail.to_string().contains("SERVO_BASE_URL"), "{fail}");
    assert!(
        Access::AgentBash
            .denies_env_overrides_with(&run, |name| { (name == "SERVO_MODEL").then(|| "".into()) })
            .is_none()
    );
    assert!(
        Access::Human
            .denies_env_overrides_with(&run, |_| Some("1".into()))
            .is_none()
    );
    assert!(
        Access::AgentBash
            .denies_env_overrides_with(&doctor, |_| Some("1".into()))
            .is_none(),
        "a read-only surface stays available"
    );
    let root = help(HelpTopic::Root, Access::AgentBash);
    assert!(!root.contains("config <cmd>"), "{root}");
    assert!(!root.contains("-c <key>"), "{root}");
    let human = help(HelpTopic::Root, Access::Human);
    assert!(human.contains("config <cmd>"), "{human}");
    assert!(human.contains("-c <key>=<value>"), "{human}");
}

/// Its commands have none of the permissions of the session that it works for.
#[test]
fn an_agent_that_is_another_program_starts_no_run() {
    let run = parse_args(&["run", "task"]).expect("a run");
    let marked = |name: &str| (name == PROGRAM_AGENT_ENV).then(|| "codex".into());
    let fail = Access::AgentBash.denies_env_overrides_with(&run, marked);
    let fail = fail.expect("it is refused").to_string();
    assert!(fail.contains("another program"), "{fail}");
}

#[test]
fn a_failure_can_say_more_in_its_hint() {
    let fail = Fail::new("problem", "hint").hint_more("; more");
    assert_eq!(fail.message(), "problem (hint; more)");
}

#[test]
fn an_agent_bash_call_does_not_see_interactive_surfaces_in_help() {
    let root = help(HelpTopic::Root, Access::AgentBash);
    assert!(!root.contains("(none)"), "{root}");
    assert!(root.contains("run <task|->"), "{root}");
    assert!(root.ends_with('\n'), "{root:?}");

    let session = help(HelpTopic::Session, Access::AgentBash);
    assert!(!session.contains("resume [session]"), "{session}");
    assert!(session.contains("inspect <subject>"), "{session}");
    assert!(session.ends_with('\n'), "{session:?}");

    let human = help(HelpTopic::Session, Access::Human);
    assert!(human.contains("resume [session]"), "{human}");
}

#[test]
fn an_agent_bash_call_can_list_plugins() {
    for argv in [
        &["plugin"][..],
        &["plugin", "ls"][..],
        &["plugin", "ls", "--json"][..],
        &["plugin", "--help"][..],
        &["help", "plugin", "ls"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        assert!(
            Access::AgentBash.denied(&command).is_none(),
            "{argv:?} is still available"
        );
    }
}

#[test]
fn an_agent_bash_call_cannot_toggle_or_read_about_toggling_plugins() {
    for argv in [
        &["plugin", "enable", "secrets"][..],
        &["plugin", "disable", "secrets"][..],
        &["plugin", "disable", "secrets", "--json"][..],
        &["plugin", "enable", "--help"][..],
        &["plugin", "disable", "--help"][..],
        &["help", "plugin", "enable"][..],
        &["help", "plugin", "disable"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        let fail = Access::AgentBash
            .denied(&command)
            .unwrap_or_else(|| panic!("{argv:?} should be refused"));
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{argv:?}: {fail}"
        );
        assert!(
            Access::Human.denied(&command).is_none(),
            "a person may run {argv:?}"
        );
    }
}

#[test]
fn an_agent_bash_call_does_not_see_plugin_toggles_in_help() {
    let root = help(HelpTopic::Root, Access::AgentBash);
    assert!(root.contains("plugin <cmd>"), "{root}");
    assert!(!root.contains("enable, or disable plugins"), "{root}");

    let plugin = help(HelpTopic::Plugin, Access::AgentBash);
    assert!(plugin.contains("ls [options]"), "{plugin}");
    assert!(!plugin.contains("enable"), "{plugin}");
    assert!(!plugin.contains("disable"), "{plugin}");

    let human = help(HelpTopic::Plugin, Access::Human);
    assert!(human.contains("disable <name>"), "{human}");
    assert!(
        help(HelpTopic::Root, Access::Human).contains("enable, or disable plugins"),
        "a person still reads the whole index"
    );
}

#[test]
fn every_secret_form_parses_and_alias_resolves() {
    assert_eq!(
        parse_args(&["secret"]).unwrap(),
        Command::Secret(SecretArgs::Ls { json: false })
    );
    assert_eq!(
        parse_args(&["secret", "list"]).unwrap(),
        Command::Secret(SecretArgs::Ls { json: false })
    );
    assert_eq!(
        parse_args(&["secret", "ls", "--json"]).unwrap(),
        Command::Secret(SecretArgs::Ls { json: true })
    );
    assert_eq!(
        parse_args(&["secret", "--json"]).unwrap(),
        Command::Secret(SecretArgs::Ls { json: true })
    );
    for sub in ["set", "get", "rm"] {
        assert_eq!(
            parse_args(&["secret", sub, "provider/openai"]).unwrap(),
            Command::Secret(match sub {
                "set" => SecretArgs::Set {
                    name: "provider/openai".to_owned()
                },
                "get" => SecretArgs::Get {
                    name: "provider/openai".to_owned()
                },
                _ => SecretArgs::Rm {
                    name: "provider/openai".to_owned()
                },
            }),
            "secret {sub}"
        );
    }
    for sub in ["remove", "delete"] {
        assert_eq!(
            parse_args(&["secret", sub, "provider/openai"]).unwrap(),
            Command::Secret(SecretArgs::Rm {
                name: "provider/openai".to_owned()
            }),
            "secret {sub}"
        );
    }
    let error = parse_args(&["secret", "set", "a", "b"]).unwrap_err();
    assert!(error.problem.contains("one name"), "{}", error.problem);
    assert!(error.hint.contains("stdin"), "{}", error.hint);
    let error = parse_args(&["secret", "set"]).unwrap_err();
    assert!(error.problem.contains("needs a name"), "{}", error.problem);
    let error = parse_args(&["secret", "get"]).unwrap_err();
    assert!(error.problem.contains("needs a name"), "{}", error.problem);
    let error = parse_args(&["secret", "rm"]).unwrap_err();
    assert!(error.problem.contains("needs a name"), "{}", error.problem);
    let error = parse_args(&["secret", "bogus"]).unwrap_err();
    assert!(
        error.problem.contains("not a sub-command"),
        "{}",
        error.problem
    );
    assert!(parse_args(&["secret", "ls", "--bogus"]).is_err());
}

#[test]
fn every_secret_help_topic_is_reachable() {
    assert_eq!(
        parse_args(&["secret", "--help"]).unwrap(),
        Command::Help(HelpTopic::Secret)
    );
    assert_eq!(
        parse_args(&["secret", "ls", "--help"]).unwrap(),
        Command::Help(HelpTopic::SecretLs)
    );
    assert_eq!(
        parse_args(&["secret", "list", "--help"]).unwrap(),
        Command::Help(HelpTopic::SecretLs)
    );
    assert_eq!(
        parse_args(&["secret", "set", "--help"]).unwrap(),
        Command::Help(HelpTopic::SecretSet)
    );
    assert_eq!(
        parse_args(&["secret", "get", "--help"]).unwrap(),
        Command::Help(HelpTopic::SecretGet)
    );
    assert_eq!(
        parse_args(&["secret", "rm", "--help"]).unwrap(),
        Command::Help(HelpTopic::SecretRm)
    );
    assert_eq!(
        parse_args(&["help", "secret"]).unwrap(),
        Command::Help(HelpTopic::Secret)
    );
    for (argv, topic) in [
        (&["help", "secret", "ls"][..], HelpTopic::SecretLs),
        (&["help", "secret", "list"][..], HelpTopic::SecretLs),
        (&["help", "secret", "set"][..], HelpTopic::SecretSet),
        (&["help", "secret", "get"][..], HelpTopic::SecretGet),
        (&["help", "secret", "rm"][..], HelpTopic::SecretRm),
        (&["help", "secret", "remove"][..], HelpTopic::SecretRm),
        (&["help", "secret", "delete"][..], HelpTopic::SecretRm),
    ] {
        assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
    }
    let help_text = help(HelpTopic::Secret, Access::Human);
    assert!(help_text.contains("ls"), "{help_text}");
    assert!(help_text.contains("list"), "alias visible: {help_text}");
    assert!(help_text.contains("set <name>"), "{help_text}");
    assert!(help_text.contains("get <name>"), "{help_text}");
    assert!(help_text.contains("rm <name>"), "{help_text}");
    assert!(help_text.contains("remove"), "alias visible: {help_text}");
    assert!(help_text.contains("delete"), "alias visible: {help_text}");
    assert!(help(HelpTopic::SecretLs, Access::Human).contains("--json"));
}

/// F105/S377: `list` runs whatever `ls` runs, flags and all, on every command that
/// lists. The spellings are declared once, in `verbs`, and the inventory test there
/// holds the help pages to them.
#[test]
fn list_is_an_alias_of_ls_wherever_a_command_lists() {
    for parent in ["session", "secret", "plugin", "skill", "config"] {
        for flags in [&[][..], &["--json"][..]] {
            let spelled = |verb: &str| {
                let mut argv = vec![parent, verb];
                argv.extend(flags);
                parse_args(&argv).unwrap_or_else(|fail| panic!("{argv:?}: {fail}"))
            };
            assert_eq!(spelled("list"), spelled("ls"), "{parent} list {flags:?}");
        }
    }
    assert_eq!(
        parse_args(&["session", "list", "--all"]).unwrap(),
        Command::Session(SessionArgs::Ls {
            all: true,
            running: false,
            archived: false,
            unreadable: false,
            json: false,
            limit: None
        })
    );
    assert_eq!(
        parse_args(&["help", "plugin", "list"]).unwrap(),
        Command::Help(HelpTopic::PluginLs)
    );
}

/// An alias widens what is accepted by exactly the spellings the table names: a
/// near miss is still not a sub-command.
#[test]
fn a_spelling_the_table_does_not_name_is_still_refused() {
    for argv in [
        &["session", "lst"][..],
        &["plugin", "uninstall", "secrets"][..],
        &["skill", "delete"][..],
        &["config", "rm", "tui.theme"][..],
        &["trust", "lst"][..],
    ] {
        let error = parse_args(argv).unwrap_err();
        assert!(
            error.problem.contains("is not a sub-command"),
            "{argv:?}: {}",
            error.problem
        );
    }
    let error = parse_args(&["help", "session", "list", "extra"]).unwrap_err();
    assert!(
        error.problem.contains("is not a subject"),
        "{}",
        error.problem
    );
}

#[test]
fn an_agent_bash_call_cannot_manage_or_read_about_secrets() {
    let access = Access::AgentBash;
    for argv in [
        &["secret"][..],
        &["secret", "ls"][..],
        &["secret", "list", "--json"][..],
        &["secret", "set", "provider/openai"][..],
        &["secret", "get", "provider/openai"][..],
        &["secret", "rm", "provider/openai"][..],
        &["secret", "--help"][..],
        &["secret", "get", "--help"][..],
        &["help", "secret"][..],
        &["help", "secret", "set"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        let fail = access
            .denied(&command)
            .unwrap_or_else(|| panic!("{argv:?} should be refused"));
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{argv:?}: {fail}"
        );
    }
    let root = help(HelpTopic::Root, Access::AgentBash);
    assert!(!root.contains("secret"), "{root}");
    let human = help(HelpTopic::Root, Access::Human);
    assert!(human.contains("secret <cmd>"), "{human}");
}

#[test]
fn every_trust_form_parses() {
    assert_eq!(
        parse_args(&["trust"]).unwrap(),
        Command::Trust(TrustArgs::Status { json: false })
    );
    assert_eq!(
        parse_args(&["trust", "status"]).unwrap(),
        Command::Trust(TrustArgs::Status { json: false })
    );
    assert_eq!(
        parse_args(&["trust", "status", "--json"]).unwrap(),
        Command::Trust(TrustArgs::Status { json: true })
    );
    assert_eq!(
        parse_args(&["trust", "--json"]).unwrap(),
        Command::Trust(TrustArgs::Status { json: true })
    );
    assert_eq!(
        parse_args(&["trust", "grant"]).unwrap(),
        Command::Trust(TrustArgs::Grant)
    );
    assert_eq!(
        parse_args(&["trust", "revoke"]).unwrap(),
        Command::Trust(TrustArgs::Revoke { path: None })
    );
    assert_eq!(
        parse_args(&["trust", "revoke", "/other"]).unwrap(),
        Command::Trust(TrustArgs::Revoke {
            path: Some(PathBuf::from("/other"))
        })
    );
    for argv in [&["trust", "ls"][..], &["trust", "list"][..]] {
        assert_eq!(
            parse_args(argv).unwrap(),
            Command::Trust(TrustArgs::Ls { json: false })
        );
    }
    assert!(parse_args(&["trust", "revoke", "/a", "/b"]).is_err());
    assert!(parse_args(&["trust", "grant", "--json"]).is_err());
    assert!(parse_args(&["trust", "bogus"]).is_err());
}

#[test]
fn skill_lists_by_default_and_ls_takes_json() {
    for (argv, json) in [
        (&["skill"][..], false),
        (&["skill", "ls"][..], false),
        (&["skill", "--json"][..], true),
        (&["skill", "ls", "--json"][..], true),
    ] {
        assert_eq!(
            parse_args(argv).unwrap(),
            Command::Skill(SkillArgs::Ls { json }),
            "{argv:?}"
        );
    }
}

#[test]
fn skill_load_takes_one_name() {
    assert_eq!(
        parse_args(&["skill", "load", "review"]).unwrap(),
        Command::Skill(SkillArgs::Load {
            name: "review".to_owned()
        })
    );
}

#[test]
fn a_bad_skill_command_is_a_usage_error() {
    for argv in [
        &["skill", "load"][..],
        &["skill", "load", "a", "b"][..],
        &["skill", "load", "--json", "a"][..],
        &["skill", "bogus"][..],
        &["skill", "ls", "--bogus"][..],
        &["skill", "ls", "extra"][..],
        &["skill", "--bogus"][..],
    ] {
        assert!(parse_args(argv).is_err(), "{argv:?} should be refused");
    }
    let missing = parse_args(&["skill", "load"]).unwrap_err();
    assert!(
        missing.to_string().contains("needs a skill name"),
        "{missing}"
    );
    let unknown = parse_args(&["skill", "bogus"]).unwrap_err();
    assert!(
        unknown
            .to_string()
            .contains("skill bogus is not a sub-command"),
        "{unknown}"
    );
}

#[test]
fn memory_commands_take_their_words_and_flags() {
    let show = |json, everywhere| {
        Command::Memory(MemoryArgs::Show {
            name: "port".to_owned(),
            everywhere,
            json,
        })
    };
    for (argv, command) in [
        (
            &["memory"][..],
            Command::Memory(MemoryArgs::Ls { json: false }),
        ),
        (
            &["memory", "ls", "-j"][..],
            Command::Memory(MemoryArgs::Ls { json: true }),
        ),
        (&["memory", "show", "port"][..], show(false, false)),
        (
            &["memory", "show", "--everywhere", "port", "--json"][..],
            show(true, true),
        ),
        (
            &["memory", "search", "staging", "port"][..],
            Command::Memory(MemoryArgs::Search {
                text: "staging port".to_owned(),
                json: false,
            }),
        ),
        (
            &["memory", "rm", "port", "--everywhere"][..],
            Command::Memory(MemoryArgs::Rm {
                name: "port".to_owned(),
                everywhere: true,
                json: false,
            }),
        ),
    ] {
        assert_eq!(parse_args(argv).unwrap(), command, "{argv:?}");
    }
    for argv in [
        &["memory", "show"][..],
        &["memory", "rm", "a", "b"][..],
        &["memory", "search"][..],
        &["memory", "search", "a", "--everywhere"][..],
        &["memory", "ls", "a"][..],
        &["memory", "save", "a"][..],
        &["memory", "show", "a", "--bogus"][..],
    ] {
        assert!(parse_args(argv).is_err(), "{argv:?} should be refused");
    }
}

#[test]
fn every_skill_help_topic_is_reachable() {
    for (argv, topic) in [
        (&["skill", "--help"][..], HelpTopic::Skill),
        (&["skill", "ls", "--help"][..], HelpTopic::SkillLs),
        (&["skill", "load", "-h"][..], HelpTopic::SkillLoad),
        (&["help", "skill"][..], HelpTopic::Skill),
        (&["help", "skill", "ls"][..], HelpTopic::SkillLs),
        (&["help", "skill", "load"][..], HelpTopic::SkillLoad),
    ] {
        assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
    }
    assert!(help(HelpTopic::Root, Access::Human).contains("skill <cmd>"));
    assert!(
        help(HelpTopic::Root, Access::AgentBash).contains("skill <cmd>"),
        "an agent may ask for skills"
    );
    assert!(help(HelpTopic::SkillLs, Access::Human).contains("--json"));
    assert!(help(HelpTopic::SkillLoad, Access::Human).contains("first 200 lines"));
}

#[test]
fn workflow_names_one_or_lists_them() {
    let workflow = |ask, json| Command::Workflow(WorkflowArgs { ask, json });
    let review = || "review".to_owned();
    for (argv, command) in [
        (&["workflow"][..], workflow(Ask::List, false)),
        (&["workflow", "ls", "-j"][..], workflow(Ask::List, true)),
        (
            &["workflow", "show", "review"][..],
            workflow(Ask::Show(review()), false),
        ),
        (
            &["workflow", "check", "--json", "review"][..],
            workflow(Ask::Check(review()), true),
        ),
    ] {
        assert_eq!(parse_args(argv).unwrap(), command, "{argv:?}");
    }
    for argv in [
        &["workflow", "show"][..],
        &["workflow", "check", "a", "b"][..],
        &["workflow", "show", "--bogus", "a"][..],
        &["workflow", "run", "review"][..],
    ] {
        assert!(parse_args(argv).is_err(), "{argv:?}");
    }
    let topic = parse_args(&["workflow", "check", "--help"]).unwrap();
    assert_eq!(topic, Command::Help(HelpTopic::WorkflowCheck));
}

#[test]
fn workflow_setup_is_a_run_that_only_prepares_one_workflow() {
    let Command::Run(run) = parse_args(&["workflow", "setup", "fix"]).unwrap() else {
        panic!("it is a run");
    };
    assert_eq!(run.workflow.as_deref(), Some("fix"));
    assert!(run.sets_up && run.no_session);
    assert_eq!(run.worktree, WorktreeChoice::Off);
    for (argv, said) in [
        (&["workflow", "setup"][..], "needs a workflow name"),
        (&["workflow", "setup", "a", "b"][..], "only one workflow"),
        (&["workflow", "setup", "--bogus", "a"][..], "--bogus"),
    ] {
        let fail = parse_args(argv).unwrap_err();
        assert!(fail.to_string().contains(said), "{fail:?}");
    }
    let topic = parse_args(&["workflow", "setup", "-h"]).unwrap();
    assert_eq!(topic, Command::Help(HelpTopic::WorkflowSetup));
}

fn usage(session: Option<&str>, since: Option<&str>, json: bool) -> Command {
    Command::Usage(UsageArgs {
        session: session.map(str::to_owned),
        here: false,
        since: since.map(|day| Day::parse(day).expect("a valid day")),
        json,
    })
}

#[test]
fn usage_with_no_options_reports_every_session_as_text() {
    assert_eq!(parse_args(&["usage"]).unwrap(), usage(None, None, false));
}

#[test]
fn usage_takes_a_session_a_since_date_and_json_in_any_order() {
    for argv in [
        &[
            "usage",
            "--session",
            "01ABC",
            "--since",
            "2026-12-18",
            "--json",
        ][..],
        &[
            "usage",
            "--json",
            "--since",
            "2026-12-18",
            "--session",
            "01ABC",
        ][..],
        &["usage", "--session=01ABC", "--since=2026-12-18", "--json"][..],
    ] {
        assert_eq!(
            parse_args(argv).unwrap(),
            usage(Some("01ABC"), Some("2026-12-18"), true),
            "{argv:?}"
        );
    }
    assert_eq!(
        parse_args(&["usage", "--json"]).unwrap(),
        usage(None, None, true)
    );
}

#[test]
fn usage_takes_the_global_overrides_before_it_like_any_command() {
    let invocation = invoke(&["-c", "providers.mock.pricing.input_per_mtok=1", "usage"]).unwrap();
    assert_eq!(invocation.overrides.len(), 1);
    assert_eq!(invocation.command, usage(None, None, false));
}

#[test]
fn a_since_that_is_not_a_date_is_refused_with_the_form_to_write() {
    for bad in [
        "yesterday",
        "2026-13-01",
        "2026-02-30",
        "2026-12-8",
        "12/18/2026",
        "",
    ] {
        let fail = parse_args(&["usage", "--since", bad]).unwrap_err();
        assert_eq!(fail.problem, format!("--since {bad} is not a date"));
        assert!(
            fail.hint.contains("YYYY-MM-DD") && fail.hint.contains("--since 2026-12-18"),
            "{}",
            fail.hint
        );
    }
}

#[test]
fn a_bad_usage_command_line_is_a_usage_error() {
    for argv in [
        &["usage", "extra"][..],
        &["usage", "--bogus"][..],
        &["usage", "--session"][..],
        &["usage", "--since"][..],
        &["usage", "--session", "a", "--session", "b"][..],
        &["usage", "--since", "2026-12-18", "--since", "2026-12-19"][..],
    ] {
        assert!(parse_args(argv).is_err(), "{argv:?}");
    }
    let positional = parse_args(&["usage", "01ABC"]).unwrap_err();
    assert_eq!(positional.problem, "usage takes no arguments");
    assert!(positional.hint.contains("--session"), "{}", positional.hint);
}

#[test]
fn usage_asks_for_its_help_page_and_the_index_lists_it_for_a_person_and_an_agent() {
    for argv in [
        &["usage", "--help"][..],
        &["usage", "-h"][..],
        &["help", "usage"][..],
    ] {
        assert_eq!(
            parse_args(argv).unwrap(),
            Command::Help(HelpTopic::Usage),
            "{argv:?}"
        );
    }
    for access in [Access::Human, Access::AgentBash] {
        assert!(
            help(HelpTopic::Root, access).contains("usage [options]"),
            "{access:?}: a read-only report is open to an agent"
        );
    }
    let page = help(HelpTopic::Usage, Access::AgentBash);
    for word in [
        "--session",
        "--since",
        "--json",
        "SERVO_SESSION_ID",
        "YYYY-MM-DD",
    ] {
        assert!(page.contains(word), "{word}: {page}");
    }
}

#[test]
fn the_usage_help_says_a_bash_tool_call_gets_no_cache_figures_and_why() {
    let page = help(HelpTopic::Usage, Access::Human);

    let flat = page.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains(
            "Run from the model's bash tool, CACHE READ, CACHE WRITE, and HIT RATE \
                 show `-` (`null` in JSON) and cost counts all input at the input rate, so \
                 that nothing the model reads depends on a cache hit."
        ),
        "{page}"
    );
}

#[test]
fn every_trust_help_topic_is_reachable() {
    assert_eq!(
        parse_args(&["trust", "--help"]).unwrap(),
        Command::Help(HelpTopic::Trust)
    );
    assert_eq!(
        parse_args(&["trust", "status", "--help"]).unwrap(),
        Command::Help(HelpTopic::TrustStatus)
    );
    assert_eq!(
        parse_args(&["trust", "grant", "--help"]).unwrap(),
        Command::Help(HelpTopic::TrustGrant)
    );
    assert_eq!(
        parse_args(&["trust", "revoke", "--help"]).unwrap(),
        Command::Help(HelpTopic::TrustRevoke)
    );
    for (argv, topic) in [
        (&["help", "trust"][..], HelpTopic::Trust),
        (&["help", "trust", "status"][..], HelpTopic::TrustStatus),
        (&["help", "trust", "grant"][..], HelpTopic::TrustGrant),
        (&["help", "trust", "revoke"][..], HelpTopic::TrustRevoke),
    ] {
        assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
    }
    let text = help(HelpTopic::Trust, Access::Human);
    assert!(text.contains("status"), "{text}");
    assert!(text.contains("grant"), "{text}");
    assert!(text.contains("revoke"), "{text}");
    assert!(help(HelpTopic::TrustStatus, Access::Human).contains("--json"));
}

#[test]
fn permissions_names_a_mode_for_a_session_or_a_run() {
    assert_eq!(
        parse_args(&["--permissions", "manual"]).unwrap(),
        Command::Tui(Box::new(TerminalArgs {
            permissions: Some(PermissionMode::Manual),
            ..TerminalArgs::default()
        }))
    );
    let Command::Run(args) = parse_args(&["run", "x", "--permissions=all"]).unwrap() else {
        panic!("a run");
    };
    assert_eq!(args.permissions, Some(PermissionMode::All));

    assert_eq!(
        parse_args(&["--permissions", "auto"]).unwrap(),
        Command::Tui(Box::new(TerminalArgs {
            permissions: Some(PermissionMode::Auto),
            ..TerminalArgs::default()
        }))
    );

    for bad in [
        &["--permissions"][..],
        &["run", "--permissions", "none", "x"][..],
        // Before a command it would name no session, and saying nothing would
        // leave someone believing it had been set.
        &["--permissions", "manual", "run", "x"][..],
        &["--permissions", "manual", "doctor"][..],
    ] {
        assert!(parse_args(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn on_ask_ends_the_run_only_when_it_is_told_to_fail() {
    let ends = |flags: &[&str]| {
        let mut line = vec!["run", "x"];
        line.extend(flags);
        match parse_args(&line) {
            Ok(Command::Run(args)) => Ok(args.on_ask == Some(OnAsk::Fail)),
            Ok(other) => panic!("not a run: {other:?}"),
            Err(fail) => Err(fail),
        }
    };
    assert!(!ends(&[]).unwrap());
    assert!(!ends(&["--on-ask", "refuse"]).unwrap());
    assert!(ends(&["--on-ask", "fail"]).unwrap());
    assert!(ends(&["--on-ask", "ask"]).is_err());
    assert!(ends(&["--on-ask"]).is_err());
}

#[test]
fn a_question_can_only_wait_for_somebody_who_can_come() {
    let args = ["run", "-d", "--on-ask", "wait", "x"];
    let Command::Run(run) = parse_args(&args).unwrap() else {
        panic!("a run");
    };
    assert_eq!(run.on_ask, Some(OnAsk::Wait));
    let fail = parse_args(&["run", "--on-ask", "wait", "x"]).unwrap_err();
    assert_eq!(fail.to_string(), "--on-ask wait needs --detach");
}

#[test]
fn approve_takes_a_policy_and_nothing_else() {
    let Command::Run(args) = parse_args(&["run", "--approve", "always", "x"]).unwrap() else {
        panic!("a run");
    };
    assert_eq!(args.approve, Some(ApprovalPolicy::Always));
    let Command::Run(args) = parse_args(&["run", "x"]).unwrap() else {
        panic!("a run");
    };
    assert_eq!(args.approve, None, "config decides");
    assert!(parse_args(&["run", "--approve", "yes", "x"]).is_err());
    assert!(parse_args(&["run", "x", "--approve"]).is_err());
}

#[test]
fn an_agent_bash_call_cannot_approve_its_own_escalations() {
    let always = invoke(&["run", "--approve", "always", "x"]).unwrap();
    let never = invoke(&["run", "--approve", "never", "x"]).unwrap();

    assert!(Access::AgentBash.denied(&always).is_some());
    assert!(Access::AgentBash.denied(&never).is_none());
    assert!(Access::Human.denied(&always).is_none());
}

#[test]
fn an_agent_bash_call_cannot_manage_or_read_about_trust() {
    let access = Access::AgentBash;
    for argv in [
        &["trust"][..],
        &["trust", "status"][..],
        &["trust", "status", "--json"][..],
        &["trust", "grant"][..],
        &["trust", "revoke"][..],
        &["trust", "--help"][..],
        &["trust", "grant", "--help"][..],
        &["help", "trust"][..],
        &["help", "trust", "grant"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        let fail = access
            .denied(&command)
            .unwrap_or_else(|| panic!("{argv:?} should be refused"));
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{argv:?}: {fail}"
        );
    }
    let root = help(HelpTopic::Root, Access::AgentBash);
    assert!(!root.contains("trust"), "{root}");
    let human = help(HelpTopic::Root, Access::Human);
    assert!(human.contains("trust <cmd>"), "{human}");
}

#[test]
fn run_takes_a_task_and_its_flags_in_any_order() {
    let command = parse_args(&["run", "--json", "-m", "local/llama", "-q", "do it"]).unwrap();
    assert_eq!(
        command,
        Command::Run(Box::new(RunArgs {
            task: Task::Text("do it".to_owned()),
            json: true,
            no_stream: false,
            quiet: true,
            commands: None,
            agent: None,
            workflow: None,
            sets_up: false,
            inputs: Vec::new(),
            model: Some("local/llama".to_owned()),
            effort: None,
            resume: None,
            approve: None,
            permissions: None,
            on_ask: None,
            worktree: WorktreeChoice::Auto,
            attach: Vec::new(),
            from: None,
            output_schema: None,
            limits: SpendLimits::default(),
            max_time: None,
            no_session: false,
            name: None,
            detach: false,
            base: None,
            fork: false,
            read_only: false,
            simple: false,
            plugins: Vec::new(),
            trust: false,
            allow: Vec::new(),
            deny: Vec::new(),
        }))
    );
}

#[test]
fn attach_is_repeatable_and_keeps_its_order() {
    let Command::Run(args) = parse_args(&[
        "run",
        "--attach",
        "shot.png",
        "describe",
        "--attach=docs/spec.pdf",
        "--attach",
        "shot.png",
    ])
    .unwrap() else {
        panic!("expected run")
    };
    assert_eq!(
        args.attach,
        [
            PathBuf::from("shot.png"),
            PathBuf::from("docs/spec.pdf"),
            PathBuf::from("shot.png"),
        ]
    );
    assert_eq!(args.task, Task::Text("describe".to_owned()));
}

#[test]
fn attach_without_a_path_says_what_it_takes() {
    let fail = parse_args(&["run", "task", "--attach"]).unwrap_err();
    assert!(fail.to_string().contains("--attach takes a file"), "{fail}");
}

#[test]
fn the_attach_hint_and_help_name_every_kind_of_file_it_takes() {
    let fail = parse_args(&["run", "task", "--attach"]).unwrap_err();
    let help = help(HelpTopic::Run, Access::Human);
    let hint = fail.hint;

    for text in [&hint, &help] {
        assert!(text.contains("audio"), "{text}");
        assert!(text.contains("WAV") && text.contains("MP3"), "{text}");
    }
}

#[test]
fn attach_is_listed_in_the_run_help() {
    let help = help(HelpTopic::Run, Access::Human);
    assert!(help.contains("--attach <path>"), "{help}");
}

#[test]
fn a_dash_reads_the_task_from_stdin() {
    let command = parse_args(&["run", "-"]).unwrap();
    let Command::Run(args) = command else {
        panic!("expected run")
    };
    assert_eq!(args.task, Task::Stdin);
}

#[test]
fn a_task_with_spaces_survives_as_one_argument() {
    let command = parse_args(&["run", "fix the tests"]).unwrap();
    let Command::Run(args) = command else {
        panic!("expected run")
    };
    assert_eq!(args.task, Task::Text("fix the tests".to_owned()));
}

#[test]
fn a_second_task_is_a_usage_error() {
    let error = parse_args(&["run", "one", "two"]).unwrap_err();
    assert!(error.problem.contains("one task"), "{}", error.problem);
}

#[test]
fn the_command_level_is_named_or_refused() {
    let command = parse_args(&["run", "--bash-verbosity", "output", "x"]).unwrap();
    let Command::Run(args) = command else {
        panic!("expected run")
    };
    assert_eq!(args.commands, Some(CommandLevel::Output));

    // A flag that was not given leaves the level unset, so `tui.bash_verbosity` is
    // what decides it rather than the flag's own default winning silently.
    let command = parse_args(&["run", "x"]).unwrap();
    let Command::Run(args) = command else {
        panic!("expected run")
    };
    assert_eq!(args.commands, None);

    let error = parse_args(&["run", "--bash-verbosity", "verbose", "x"]).unwrap_err();
    assert!(error.to_string().contains("not a level"), "{error}");
}

#[test]
fn effort_and_thinking_name_the_same_reasoning_level() {
    let Command::Run(args) = parse_args(&["run", "--effort", "high", "x"]).unwrap() else {
        panic!("expected run")
    };
    assert_eq!(args.effort, Some(ReasoningEffort::parse("high").unwrap()));

    let Command::Run(args) = parse_args(&["run", "--thinking", "low", "x"]).unwrap() else {
        panic!("expected run")
    };
    assert_eq!(args.effort, Some(ReasoningEffort::parse("low").unwrap()));

    let Command::Run(args) =
        parse_args(&["run", "--effort", "high", "--thinking", "high", "x"]).unwrap()
    else {
        panic!("expected run")
    };
    assert_eq!(args.effort, Some(ReasoningEffort::parse("high").unwrap()));
}

#[test]
fn effort_rejects_missing_empty_invalid_and_conflicting_values() {
    assert!(parse_args(&["run", "--effort"]).is_err());
    assert!(parse_args(&["run", "--effort", "", "x"]).is_err());
    let error = parse_args(&["run", "--effort", "too hard", "x"]).unwrap_err();
    assert!(error.to_string().contains("single token"), "{error}");
    let error = parse_args(&["run", "--effort", "low", "--thinking", "high", "x"]).unwrap_err();
    assert!(error.to_string().contains("conflicting"), "{error}");
}

#[test]
fn json_takes_no_value_and_events_is_gone() {
    let command = parse_args(&["run", "--json", "x"]).unwrap();
    let Command::Run(args) = command else {
        panic!("expected run")
    };
    assert!(args.json);
    assert!(parse_args(&["run", "--events", "jsonl", "x"]).is_err());
}

#[test]
fn an_unknown_command_points_at_the_help() {
    let error = parse_args(&["serve"]).unwrap_err();
    assert!(error.problem.contains("not a command"), "{}", error.problem);
    assert!(error.hint.contains("--help"));
}

#[test]
fn an_unknown_flag_is_a_usage_error_with_the_two_line_hint() {
    let error = parse_args(&["run", "--bogus", "x"]).unwrap_err();
    assert!(error.problem.contains("--bogus"), "{}", error.problem);
    assert!(error.hint.contains("--help"));
}

#[test]
fn version_is_a_root_flag_and_takes_no_command() {
    assert_eq!(parse_args(&["--version"]).unwrap(), Command::Version);
    assert_eq!(parse_args(&["-V"]).unwrap(), Command::Version);
    // It is the build's own answer, so a command after it is not a command
    // servo was asked to run.
    assert_eq!(parse_args(&["--version", "run"]).unwrap(), Command::Version);
    // A command's arguments are the command's: `run --version` is not servo's
    // version, and `run` has no such option.
    assert!(parse_args(&["run", "--version", "x"]).is_err());
}

#[test]
fn the_index_names_the_version_flag() {
    let index = help(HelpTopic::Root, Access::Human);
    assert!(index.contains("-V, --version"), "{index}");
    assert!(!index.contains("servo version"), "{index}");
}

#[test]
fn inspect_wants_a_subject() {
    let error = parse_args(&["session", "inspect"]).unwrap_err();
    assert!(
        error.problem.contains("needs a subject"),
        "{}",
        error.problem
    );
    assert_eq!(
        parse_args(&["session", "inspect", "--system-prompt", "--json"]).unwrap(),
        Command::Session(SessionArgs::Inspect(InspectArgs::SystemPrompt {
            json: true
        }))
    );
}

#[test]
fn inspect_request_needs_a_session_and_a_number() {
    assert_eq!(
        parse_args(&["session", "inspect", "request", "01ABC", "7"]).unwrap(),
        Command::Session(SessionArgs::Inspect(InspectArgs::Request {
            session: "01ABC".to_owned(),
            seq: 7
        }))
    );
    let error = parse_args(&["session", "inspect", "request", "01ABC"]).unwrap_err();
    assert!(
        error.problem.contains("takes a session"),
        "{}",
        error.problem
    );
    let error = parse_args(&["session", "inspect", "request", "01ABC", "seven"]).unwrap_err();
    assert!(
        error.problem.contains("not an event number"),
        "{}",
        error.problem
    );
}

#[test]
fn a_session_with_the_flags_of_ls_lists_as_ls_does() {
    let listed = Command::Session(SessionArgs::Ls {
        all: false,
        running: false,
        archived: false,
        unreadable: false,
        json: false,
        limit: None,
    });
    assert_eq!(parse_args(&["session", "ls"]).unwrap(), listed);
    assert_eq!(
        parse_args(&["session", "--all", "--json"]).unwrap(),
        Command::Session(SessionArgs::Ls {
            all: true,
            running: false,
            archived: false,
            unreadable: false,
            json: true,
            limit: None
        })
    );
    assert_eq!(
        parse_args(&["session", "ls", "--all", "--json"]).unwrap(),
        Command::Session(SessionArgs::Ls {
            all: true,
            running: false,
            archived: false,
            unreadable: false,
            json: true,
            limit: None
        })
    );
}

#[test]
fn the_running_sessions_are_asked_for_with_and_without_ls() {
    let running = |json| {
        Command::Session(SessionArgs::Ls {
            all: false,
            running: true,
            archived: false,
            unreadable: false,
            json,
            limit: None,
        })
    };
    for args in [
        &["session", "--running"][..],
        &["session", "ls", "--running"],
    ] {
        assert_eq!(parse_args(args).unwrap(), running(false), "{args:?}");
    }
    assert_eq!(
        parse_args(&["session", "ls", "--running", "--json"]).unwrap(),
        running(true)
    );
    let refused = parse_args(&["session", "ls", "--running=yes"]).unwrap_err();
    assert!(refused.to_string().contains("--running"), "{refused}");
}

#[test]
fn a_bare_plugin_lists_and_ls_says_the_same() {
    let listed = Command::Plugin(PluginArgs::Ls { json: false });
    assert_eq!(parse_args(&["plugin"]).unwrap(), listed);
    assert_eq!(parse_args(&["plugin", "ls"]).unwrap(), listed);
    assert_eq!(
        parse_args(&["plugin", "--json"]).unwrap(),
        Command::Plugin(PluginArgs::Ls { json: true })
    );
    assert_eq!(
        parse_args(&["plugin", "ls", "--json"]).unwrap(),
        Command::Plugin(PluginArgs::Ls { json: true })
    );
}

#[test]
fn a_plugin_sub_command_that_is_not_a_listing_is_refused() {
    let error = parse_args(&["plugin", "install"]).unwrap_err();
    assert_eq!(error.problem, "plugin install is not a sub-command");
    assert_eq!(
        error.hint,
        "the sub-commands are ls, enable, disable, add, update, rm, new, and check"
    );
    assert!(parse_args(&["plugin", "ls", "--all"]).is_err());
}

#[test]
fn every_plugin_help_text_is_reachable() {
    assert_eq!(
        parse_args(&["plugin", "--help"]).unwrap(),
        Command::Help(HelpTopic::Plugin)
    );
    assert_eq!(
        parse_args(&["plugin", "ls", "--help"]).unwrap(),
        Command::Help(HelpTopic::PluginLs)
    );
    assert_eq!(
        parse_args(&["help", "plugin", "ls"]).unwrap(),
        Command::Help(HelpTopic::PluginLs)
    );
    assert!(help(HelpTopic::Root, Access::Human).contains("plugin <cmd>"));
    assert!(help(HelpTopic::PluginLs, Access::Human).contains("--json"));
}

#[test]
fn resume_takes_its_id_on_the_flag() {
    let resume = |argv: &[&str]| match parse_args(argv).unwrap() {
        Command::Run(args) => args.resume,
        other => panic!("expected run, got {other:?}"),
    };
    assert_eq!(resume(&["run", "--resume", "do it"]), Some(Resume::Latest));
    assert_eq!(
        resume(&["run", "--resume=01ABC", "do it"]),
        Some(Resume::Id("01ABC".to_owned()))
    );
    assert_eq!(resume(&["run", "-r", "do it"]), Some(Resume::Latest));
    assert_eq!(
        resume(&["run", "-r=01ABC", "do it"]),
        Some(Resume::Id("01ABC".to_owned()))
    );
}

fn run_of(argv: &[&str]) -> RunArgs {
    match parse_args(argv).unwrap() {
        Command::Run(args) => *args,
        other => panic!("expected run, got {other:?}"),
    }
}

#[test]
fn a_run_takes_its_session_after_a_space_when_a_task_follows() {
    let (id, words) = (
        |id: &str| Some(Resume::Id(id.to_owned())),
        |words: &str| Task::Text(words.to_owned()),
    );
    for (argv, resume, task) in [
        (&["-r", "01ABC", "do it"][..], id("01ABC"), words("do it")),
        (
            &["--resume", "01abc", "do it"][..],
            id("01abc"),
            words("do it"),
        ),
        (&["-r", "01ABC", "-"][..], id("01ABC"), Task::Stdin),
        (&["do it", "-r", "01ABC"][..], id("01ABC"), words("do it")),
        (
            &["-r", "01ABC", "-q", "do it"][..],
            id("01ABC"),
            words("do it"),
        ),
        // Attached, the word after it is the task, whatever it looks like.
        (&["-r=01ABC", "01DEF"][..], id("01ABC"), words("01DEF")),
        // The number of words decides, not how the first one looks.
        (&["-r", "0", "do it"][..], id("0"), words("do it")),
        (&["-r", "do", "it"][..], id("do"), words("it")),
        // Alone, a word that is not an id is the task it always was.
        (&["-r", "do it"][..], Some(Resume::Latest), words("do it")),
        (
            &["-r", "continue"][..],
            Some(Resume::Latest),
            words("continue"),
        ),
        (&["-r", "0"][..], Some(Resume::Latest), words("0")),
        (&["-r", "01"][..], Some(Resume::Latest), words("01")),
        (&["-r", "01ABC"][..], Some(Resume::Latest), words("01ABC")),
        (&["-r", "02ABCD"][..], Some(Resume::Latest), words("02ABCD")),
        (&["-r", "01ABCU"][..], Some(Resume::Latest), words("01ABCU")),
        (&["-r=01ABCD", "01DEFG"][..], id("01ABCD"), words("01DEFG")),
        (&["01ABCD"][..], None, words("01ABCD")),
        (
            &["-r", "007 is late"][..],
            Some(Resume::Latest),
            words("007 is late"),
        ),
        (
            &["-r", "-q", "do it"][..],
            Some(Resume::Latest),
            words("do it"),
        ),
        (&["-r", "-"][..], Some(Resume::Latest), Task::Stdin),
        (&["-r"][..], Some(Resume::Latest), Task::Missing),
    ] {
        let run = run_of(&[&["run"], argv].concat());
        assert_eq!((run.resume, run.task), (resume, task), "{argv:?}");
    }
}

/// Sent as a prompt, a lone id would start a turn in whichever session is the latest.
#[test]
fn a_lone_session_id_after_resume_is_not_sent_as_a_task() {
    for argv in [
        &["run", "-r", "01KABC"][..],
        &["run", "--resume", "01kabc", "--json"][..],
        &["run", "-r", "01ARZ3NDEKTSV4RRFFQ69G5FAV"][..],
        &["run", "01KABC", "-r"][..],
        &["run", "-r", "-q", "01KABC"][..],
    ] {
        let error = parse_args(argv).unwrap_err();
        assert!(
            error.problem.contains("looks like a session id"),
            "{argv:?}: {}",
            error.problem
        );
        assert!(
            error.hint.contains("write the id right after -r"),
            "{}",
            error.hint
        );
    }
}

#[test]
fn a_run_continues_one_session_with_one_task() {
    for (argv, said) in [
        // The id stands right after `-r`, so here it is a second task.
        (
            &["run", "-r", "-q", "01KABC", "do it"][..],
            "run takes one task",
        ),
        (
            &["run", "-r", "01ABC", "do", "it"][..],
            "run takes one task",
        ),
        (
            &["run", "-r=01ABC", "-r", "x"][..],
            "a run continues one session",
        ),
    ] {
        assert_eq!(parse_args(argv).unwrap_err().problem, said, "{argv:?}");
    }
}

/// The name rides on `=`, because the word after the flag is the task.
#[test]
fn worktree_takes_its_name_on_the_flag() {
    let bare = run_of(&["run", "--worktree", "fix"]);
    assert_eq!(bare.worktree, WorktreeChoice::New(None));
    assert_eq!(bare.task, Task::Text("fix".to_owned()));
    assert_eq!(
        run_of(&["run", "--worktree=fix", "do it"]).worktree,
        WorktreeChoice::New(Some("fix".to_owned()))
    );
    assert_eq!(
        run_of(&["run", "--no-worktree", "do it"]).worktree,
        WorktreeChoice::Off
    );
    assert_eq!(
        run_of(&["run", "do it"]).worktree,
        WorktreeChoice::Auto,
        "no flag leaves worktree.auto to decide"
    );
}

/// Asking for a worktree and for none at once, or for a worktree on a
/// resumed session that keeps its own, is a usage error rather than a guess.
#[test]
fn worktree_conflicts_are_usage_errors() {
    for argv in [
        &["run", "--worktree", "--no-worktree", "x"][..],
        &["run", "--no-worktree", "--worktree=fix", "x"][..],
    ] {
        let fail = parse_args(argv).expect_err("conflict");
        assert!(
            fail.to_string().contains("--no-worktree"),
            "{argv:?}: {fail}"
        );
    }
    for argv in [
        &["run", "--worktree", "-r", "x"][..],
        &["run", "--resume=01ABC", "--worktree=fix", "x"][..],
    ] {
        let fail = parse_args(argv).expect_err("resume");
        assert!(fail.to_string().contains("--resume"), "{argv:?}: {fail}");
        assert!(fail.message().contains("keeps"), "{}", fail.message());
    }
    let resumed = run_of(&["run", "--no-worktree", "-r", "x"]);
    assert_eq!(
        resumed.worktree,
        WorktreeChoice::Off,
        "staying put is no conflict"
    );
}

/// A checkout made outside the workspace is host-side work the sandbox
/// refuses, so a bash tool call cannot ask for one or read about it.
#[test]
fn an_agent_bash_call_cannot_ask_for_a_worktree() {
    for argv in [
        &["run", "--worktree", "x"][..],
        &["run", "--worktree=fix", "x"][..],
        &["run", "-r", "01ABC", "--fork", "x"][..],
    ] {
        let command = invoke(argv).unwrap();
        let fail = Access::AgentBash.denied(&command).expect("refused");
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{fail}"
        );
        assert!(Access::Human.denied(&command).is_none());
    }
    let staying = invoke(&["run", "--no-worktree", "x"]).unwrap();
    assert!(Access::AgentBash.denied(&staying).is_none());

    let agent = help(HelpTopic::Run, Access::AgentBash);
    assert!(!agent.contains("worktree"), "{agent}");
    assert!(agent.contains("--resume"), "{agent}");
    assert!(agent.contains("--approve POLICY"), "{agent}");
    let human = help(HelpTopic::Run, Access::Human);
    assert!(human.contains("--worktree[=<name>]"), "{human}");
    assert!(human.contains("--no-worktree"), "{human}");
}

#[test]
fn a_run_follows_one_agent_definition() {
    assert_eq!(run_of(&["run", "x"]).agent, None);
    for argv in [
        &["run", "--agent", "reviewer", "x"][..],
        &["run", "x", "--agent=reviewer"][..],
    ] {
        let args = run_of(argv);
        assert_eq!(args.agent.as_deref(), Some("reviewer"));
        assert_eq!(args.task, Task::Text("x".to_owned()));
        assert!(Access::AgentBash.denied(&invoke(argv).unwrap()).is_none());
    }
    let twice = invoke(&["run", "--agent", "a", "--agent", "b", "x"]).unwrap_err();
    assert!(
        twice.to_string().contains("one agent definition"),
        "{twice}"
    );
    assert!(
        invoke(&["run", "x", "--agent"]).is_err(),
        "a name is needed"
    );
}

/// What a command line that opens the terminal says about its session.
fn terminal_of(argv: &[&str]) -> TerminalArgs {
    match parse_args(argv).unwrap() {
        Command::Tui(args) | Command::Session(SessionArgs::Resume(args)) => *args,
        other => panic!("{argv:?} opens no terminal session: {other:?}"),
    }
}

fn reopened(words: &str) -> Option<Reopen> {
    Some(Reopen::Named(words.to_owned()))
}

#[test]
fn a_terminal_resume_reads_the_same_from_either_spelling() {
    for (argv, resume) in [
        (&["-r"][..], Some(Reopen::Latest)),
        (&["--resume"][..], Some(Reopen::Latest)),
        (&["session", "resume"][..], Some(Reopen::Latest)),
        (&["-r", "01ABC"][..], reopened("01ABC")),
        (&["--resume", "01ABC"][..], reopened("01ABC")),
        (&["-r=01ABC"][..], reopened("01ABC")),
        (&["--resume=01ABC"][..], reopened("01ABC")),
        (&["session", "resume", "01ABC"][..], reopened("01ABC")),
        (&["-r", "fix the login"][..], reopened("fix the login")),
        // The word after it is never a command.
        (&["-r", "doctor"][..], reopened("doctor")),
        (&["-r", "--permissions", "manual"][..], Some(Reopen::Latest)),
        (&["--permissions", "manual", "-r", "x"][..], reopened("x")),
        (&["-c", "a=1", "-r", "x"][..], reopened("x")),
    ] {
        assert_eq!(terminal_of(argv).resume, resume, "{argv:?}");
    }
    assert_eq!(terminal_of(&[]).resume, None);
    assert_eq!(
        terminal_of(&["-r", "x", "--permissions", "manual"]).permissions,
        Some(PermissionMode::Manual)
    );
}

#[test]
fn a_terminal_resume_takes_one_session_and_no_task() {
    for argv in [
        &["-r", "01ABC", "do it"][..],
        &["-r", "01ABC", "run", "do it"][..],
        &["-r", "fix", "the", "login"][..],
        &["-r", "01ABC", "--resume=01DEF"][..],
    ] {
        let error = parse_args(argv).unwrap_err();
        assert!(
            error.problem.contains("one session"),
            "{argv:?}: {}",
            error.problem
        );
        assert!(error.hint.contains("quote"), "{argv:?}: {}", error.hint);
    }
    let error = parse_args(&["session", "resume", "01ABC", "01DEF"]).unwrap_err();
    assert_eq!(error.problem, "session resume takes one session");
}

#[test]
fn a_terminal_session_takes_the_model_effort_and_worktree_run_takes() {
    let effort = |level| Some(ReasoningEffort::parse(level).unwrap());
    let asked = terminal_of(&["-m", "a/b", "--thinking", "high", "--worktree=fix"]);
    assert_eq!(asked.model.as_deref(), Some("a/b"));
    assert_eq!(asked.effort, effort("high"));
    assert_eq!(asked.worktree, WorktreeChoice::New(Some("fix".to_owned())));
    assert_eq!(asked.resume, None);
    assert_eq!(
        terminal_of(&["--worktree"]).worktree,
        WorktreeChoice::New(None)
    );
    assert_eq!(
        terminal_of(&["--no-worktree"]).worktree,
        WorktreeChoice::Off
    );
    assert_eq!(terminal_of(&[]), TerminalArgs::default());

    // Both spellings of a resume take them, before the session or after it.
    let resumed = TerminalArgs {
        resume: reopened("01ABC"),
        permissions: Some(PermissionMode::Manual),
        model: Some("a/b".to_owned()),
        effort: effort("low"),
        worktree: WorktreeChoice::Off,
        ..TerminalArgs::default()
    };
    let options = [
        "--permissions",
        "manual",
        "--model=a/b",
        "--effort",
        "low",
        "--no-worktree",
    ];
    for argv in [
        [&["-r", "01ABC"][..], &options].concat(),
        [&options[..], &["--resume=01ABC"]].concat(),
        [&["session", "resume", "01ABC"][..], &options].concat(),
        [&["session", "resume"][..], &options, &["01ABC"]].concat(),
    ] {
        assert_eq!(terminal_of(&argv), resumed, "{argv:?}");
    }
}

#[test]
fn a_terminal_session_refuses_options_that_disagree() {
    for (argv, problem) in [
        (
            &["--effort", "low", "--thinking", "high"][..],
            "conflicting reasoning efforts were given: low and high",
        ),
        (
            &["--worktree", "--no-worktree"][..],
            "--worktree and --no-worktree cannot be used together",
        ),
        (
            &["-r", "--worktree"][..],
            "--worktree cannot be used with --resume",
        ),
        (
            &["--worktree=x", "-r", "01ABC"][..],
            "--worktree cannot be used with --resume",
        ),
        (
            &["session", "resume", "--worktree"][..],
            "--worktree cannot be used with --resume",
        ),
        // They are about the session bare `servo` opens, and a command opens none.
        (
            &["-m", "a/b", "run", "x"][..],
            "--model before run is about no session",
        ),
        (
            &["--effort", "low", "doctor"][..],
            "--effort before doctor is about no session",
        ),
        (
            &["--worktree", "run", "x"][..],
            "--worktree before run is about no session",
        ),
        (
            &["--no-worktree", "run", "x"][..],
            "--no-worktree before run is about no session",
        ),
    ] {
        assert_eq!(
            parse_args(argv).unwrap_err().to_string(),
            problem,
            "{argv:?}"
        );
    }
    assert!(parse_args(&["-m"]).is_err());
    assert!(parse_args(&["--effort", ""]).is_err());
}

#[test]
fn a_failure_said_as_one_line_reads_back_as_two() {
    for (problem, hint) in [
        ("it broke", "fix it"),
        ("it (the thing) broke", "run servo (or not) again"),
    ] {
        let read = Fail::read(&Fail::new(problem, hint).message(), "other");
        assert_eq!((read.problem.as_str(), read.hint.as_str()), (problem, hint));
    }
    for text in [
        "no hint",
        "an open (bracket",
        "f(x)",
        "",
        "a) b",
        "Device not configured (os error 6)",
    ] {
        let read = Fail::read(text, "other");
        assert_eq!((read.problem.as_str(), read.hint.as_str()), (text, "other"));
    }
}

fn cwd_of(argv: &[&str]) -> Option<PathBuf> {
    invoke(argv)
        .unwrap_or_else(|fail| panic!("{argv:?}: {fail}"))
        .cwd
}

#[test]
fn cwd_comes_before_any_command_or_after_run() {
    let sub = Some(PathBuf::from("sub"));
    for argv in [
        &["--cwd", "sub"][..],
        &["--cwd=sub", "-c", "a=1", "session", "ls"][..],
        &["-c", "a=1", "--cwd", "sub", "run", "x"][..],
        &["run", "--cwd", "sub", "x"][..],
        &["run", "x", "--cwd=sub"][..],
        &["--cwd", "sub", "trust", "grant"][..],
        // Without a session named, it picks whose latest one comes back.
        &["--cwd", "sub", "-r"][..],
        &["--cwd", "sub", "session", "resume"][..],
        &["run", "--cwd", "sub", "-r", "x"][..],
    ] {
        assert_eq!(cwd_of(argv), sub, "{argv:?}");
    }
    assert_eq!(cwd_of(&["run", "x"]), None);
}

#[test]
fn cwd_is_one_folder_that_is_named() {
    for argv in [
        &["--cwd"][..],
        &["--cwd="][..],
        &["--cwd", "", "run", "x"][..],
        &["run", "x", "--cwd"][..],
    ] {
        let error = invoke(argv).unwrap_err();
        assert_eq!(error.problem, "--cwd takes a folder", "{argv:?}");
    }
    for argv in [
        &["--cwd", "a", "--cwd", "b"][..],
        &["--cwd", "a", "run", "--cwd", "b", "x"][..],
        &["run", "--cwd", "a", "x", "--cwd=a"][..],
    ] {
        let error = invoke(argv).unwrap_err();
        assert_eq!(error.problem, "servo runs in one folder", "{argv:?}");
    }
    // Only `run` reads it after the command.
    assert!(invoke(&["session", "ls", "--cwd", "a"]).is_err());
    assert!(invoke(&["-C", "a"]).is_err());
}

/// A session has a folder of its own, so another one for it is a contradiction.
#[test]
fn cwd_is_refused_with_a_session_that_is_named() {
    for argv in [
        &["--cwd", "sub", "-r", "01ABC"][..],
        &["-r", "the login", "--cwd", "sub"][..],
        &["--cwd", "sub", "session", "resume", "01ABC"][..],
        &["--cwd", "sub", "run", "-r=01ABC", "x"][..],
        &["run", "-r", "01ABC", "--cwd", "sub", "x"][..],
    ] {
        let error = invoke(argv).unwrap_err();
        assert!(
            error.problem.contains("--cwd cannot be used"),
            "{argv:?}: {}",
            error.problem
        );
    }
}

#[test]
fn an_agent_bash_call_cannot_name_a_folder_or_read_about_it() {
    for argv in [
        &["run", "--cwd", "sub", "x"][..],
        &["run", "x", "--cwd=sub"][..],
        &["--cwd", "sub", "session", "ls"][..],
    ] {
        let line = invoke(argv).unwrap();
        let refusal = Access::AgentBash.denies_cwd(&line).expect("refused");
        assert!(refusal.problem.contains("--cwd is not available"));
        assert!(refusal.hint.starts_with("cd to that folder"), "{argv:?}");
        assert!(Access::Human.denies_cwd(&line).is_none(), "{argv:?}");
    }
    // Words that only mention it are a task.
    for argv in [
        &["run", "--", "--cwd sub"][..],
        &["run", "explain --cwd sub"][..],
    ] {
        let line = invoke(argv).unwrap();
        assert!(Access::AgentBash.denies_cwd(&line).is_none(), "{argv:?}");
    }
    for topic in [HelpTopic::Root, HelpTopic::Run] {
        assert!(!help(topic, Access::AgentBash).contains("--cwd"));
    }
    assert!(help(HelpTopic::Root, Access::Human).contains("--cwd <dir>"));
    assert!(help(HelpTopic::Run, Access::Human).contains("--cwd <dir>"));
}

/// `servo -r "$ID"` with the variable unset asked for a session, not for the
/// latest one.
#[test]
fn an_empty_session_is_not_the_latest_one() {
    for argv in [
        &["-r", ""][..],
        &["-r="][..],
        &["--resume= "][..],
        &["session", "resume", ""][..],
    ] {
        let error = parse_args(argv).unwrap_err();
        assert_eq!(error.problem, "the session to resume is empty", "{argv:?}");
    }
}

#[test]
fn an_agent_bash_call_cannot_resume_in_the_terminal_or_read_about_it() {
    for argv in [
        &["-r"][..],
        &["--resume", "01ABC"][..],
        &["-r=x"][..],
        &["--on", "mini", "-r"][..],
        &["--on", "mini", "--cwd", "app"][..],
    ] {
        let fail = Access::AgentBash
            .denied(&invoke(argv).unwrap())
            .expect("refused");
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{argv:?}: {fail}"
        );
    }
    let agent = help(HelpTopic::Root, Access::AgentBash);
    assert!(!agent.contains("--resume"), "{agent}");
    assert!(!agent.contains("--permissions"), "{agent}");
    assert!(!agent.contains("--on"), "{agent}");
    assert!(agent.contains("--version"), "{agent}");
    let human = help(HelpTopic::Root, Access::Human);
    assert!(human.contains("-r, --resume [<session>]"), "{human}");
}

#[test]
fn a_command_is_not_a_run_mode() {
    let error = parse_args(&["run", "--cmd", "hello"]).unwrap_err();
    assert!(
        error.problem.contains("invalid option"),
        "{}",
        error.problem
    );
}

#[test]
fn a_removed_command_is_not_a_command() {
    for gone in ["sessions", "plugins", "inspect", "cmd", "resume"] {
        let error = parse_args(&[gone]).unwrap_err();
        assert!(
            error.problem.contains("not a command"),
            "{gone}: {}",
            error.problem
        );
    }
}

#[test]
fn help_is_reachable_bare_and_after_a_command() {
    assert_eq!(
        parse_args(&["--help"]).unwrap(),
        Command::Help(HelpTopic::Root)
    );
    assert_eq!(parse_args(&["-h"]).unwrap(), Command::Help(HelpTopic::Root));
    assert_eq!(
        parse_args(&["help"]).unwrap(),
        Command::Help(HelpTopic::Root)
    );
    assert_eq!(
        parse_args(&["run", "--help"]).unwrap(),
        Command::Help(HelpTopic::Run)
    );
    assert_eq!(
        parse_args(&["session", "--help"]).unwrap(),
        Command::Help(HelpTopic::Session)
    );
    assert_eq!(
        parse_args(&["session", "ls", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionLs)
    );
    assert_eq!(
        parse_args(&["session", "resume", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionResume)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "--system-prompt", "-h"]).unwrap(),
        Command::Help(HelpTopic::SessionInspect)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "request", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionInspectRequest)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "response", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionInspectResponse)
    );
}

#[test]
fn help_names_the_command_to_describe() {
    assert_eq!(
        parse_args(&["help", "run"]).unwrap(),
        Command::Help(HelpTopic::Run)
    );
    assert_eq!(
        parse_args(&["help", "session"]).unwrap(),
        Command::Help(HelpTopic::Session)
    );
    assert_eq!(
        parse_args(&["help", "session", "inspect", "request"]).unwrap(),
        Command::Help(HelpTopic::SessionInspectRequest)
    );
    let error = parse_args(&["help", "serve"]).unwrap_err();
    assert!(error.problem.contains("not a command"), "{}", error.problem);
    assert!(error.hint.contains("--help"));
    let error = parse_args(&["help", "run", "task"]).unwrap_err();
    assert!(error.problem.contains("not a subject"), "{}", error.problem);
}

#[test]
fn the_index_carries_no_command_options() {
    let index = help(HelpTopic::Root, Access::Human);
    assert!(index.contains("Commands:"));
    for flag in ["--json", "--no-stream", "--quiet", "--trust"] {
        assert!(!index.contains(flag), "root help mentions {flag}");
    }
    assert!(!index.contains("a small coding agent with one tool"));
}

/// A script reads the exit code before it reads anything else, so the help
/// names every one `run` can give, the budget's included.
#[test]
fn run_help_names_every_exit_code_a_run_can_give() {
    let run = help(HelpTopic::Run, Access::Human);
    let exits = run
        .split_once("Exits ")
        .map(|(_, exits)| exits.split_whitespace().collect::<Vec<_>>().join(" "))
        .expect("run help says what it exits with");
    for code in [
        "0 when the turn completed",
        "1 on a model or tool failure",
        "2 on a usage or config problem",
        "3 when interrupted",
        "4 when a budget or time limit stopped it",
        "6 when the answer does not fit --output-schema",
    ] {
        assert!(
            exits.contains(code),
            "run help is missing `{code}`: {exits}"
        );
    }
}

#[test]
fn a_command_help_lists_its_own_options_and_nothing_else() {
    let run = help(HelpTopic::Run, Access::Human);
    assert!(run.starts_with("Usage: servo run"));
    for flag in ["--json", "--no-stream", "--quiet", "--model", "--resume"] {
        assert!(run.contains(flag), "run help is missing {flag}");
    }
    assert!(!run.contains("--all "), "run help borrowed a sessions flag");
    assert!(!run.contains("--cmd"), "run help still offers --cmd");

    let session = help(HelpTopic::Session, Access::Human);
    assert!(session.starts_with("Usage: servo session"));
    for sub in ["ls", "resume", "fork", "rename", "inspect"] {
        assert!(session.contains(sub), "session help is missing {sub}");
    }

    let fork = help(HelpTopic::SessionFork, Access::Human);
    assert!(fork.starts_with("Usage: servo session fork <id> [--at <turn>] [--here]"));
    assert!(fork.contains("--at <turn>"));
    assert!(
        !session.contains("--all"),
        "the session index borrowed a ls flag"
    );

    let ls = help(HelpTopic::SessionLs, Access::Human);
    assert!(ls.starts_with("Usage: servo session ls"));
    assert!(ls.contains("--all"));
    assert!(!ls.contains("--no-stream"));

    for topic in [
        HelpTopic::Root,
        HelpTopic::Run,
        HelpTopic::Session,
        HelpTopic::SessionLs,
        HelpTopic::SessionResume,
        HelpTopic::SessionStop,
        HelpTopic::SessionSend,
        HelpTopic::SessionWait,
        HelpTopic::SessionFork,
        HelpTopic::SessionRename,
        HelpTopic::SessionInspect,
        HelpTopic::SessionInspectRequest,
    ] {
        let text = help(topic, Access::Human);
        assert!(text.starts_with("Usage: servo"), "{topic:?} has no usage");
        assert!(text.ends_with('\n'), "{topic:?} does not end in a newline");
    }
}

/// A failure is two lines for a person and one for a caller that has to hand
/// it on, so [`Fail::message`] carries both.
#[test]
fn a_failure_can_be_passed_on_with_its_hint_attached() {
    let error = Fail::new("`serve` is not a command", "run `servo --help`");
    assert_eq!(
        error.message(),
        "`serve` is not a command (run `servo --help`)"
    );
    assert_eq!(error.to_string(), "`serve` is not a command");
}

#[test]
fn a_flag_that_wants_a_value_says_so() {
    for argv in [
        &["run", "--model"][..],
        &["run", "--bash-verbosity"][..],
        &["run", "-m"][..],
    ] {
        let error = parse_args(argv).unwrap_err();
        assert_eq!(error.hint, "give it a value", "{argv:?}");
    }
}

/// Every argument eventually becomes a `String`, and a value that is not
/// text has to be refused where it was read rather than at the last moment.
#[cfg(unix)]
#[test]
fn a_value_that_is_not_text_is_refused_where_it_was_read() {
    use std::os::unix::ffi::OsStringExt as _;

    let bad = || std::ffi::OsString::from_vec(b"not-\xff-utf8".to_vec());
    let parse_os = |argv: Vec<std::ffi::OsString>| parse(argv);

    let error = parse_os(vec![bad()]).unwrap_err();
    assert_eq!(error.problem, "a command has to be text");

    let error = parse_os(vec!["run".into(), "-m".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "--model takes text");

    let error = parse_os(vec!["run".into(), "--bash-verbosity".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "--bash-verbosity takes a level");

    let mut resume = std::ffi::OsString::from("--resume=");
    resume.push(bad());
    let error = parse_os(vec!["run".into(), resume]).unwrap_err();
    assert_eq!(error.problem, "the session id has to be text");

    let error = parse_os(vec!["run".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "the task has to be text");

    let error = parse_os(vec!["session".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "a sub-command has to be text");

    let error = parse_os(vec!["session".into(), "resume".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "a session id or title has to be text");

    let error = parse_os(vec!["plugin".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "a sub-command has to be text");

    let error = parse_os(vec!["session".into(), "inspect".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "an inspect subject has to be text");

    let error = parse_os(vec![
        "session".into(),
        "inspect".into(),
        "request".into(),
        bad(),
    ])
    .unwrap_err();
    assert_eq!(error.problem, "arguments have to be text");

    let error = parse_os(vec!["help".into(), bad()]).unwrap_err();
    assert_eq!(error.problem, "arguments have to be text");
}

#[test]
fn an_option_at_the_root_is_refused_before_a_command() {
    let error = parse_args(&["--json"]).unwrap_err();
    assert!(error.problem.contains("--json"), "{}", error.problem);
    assert!(error.hint.contains("--help"));
}

#[test]
fn an_option_at_the_wrong_level_points_at_the_sub_command_help() {
    let error = parse_args(&["session", "-q"]).unwrap_err();
    assert!(error.hint.contains("sub-command"), "{}", error.hint);

    let error = parse_args(&["plugin", "-q"]).unwrap_err();
    assert!(error.hint.contains("sub-command"), "{}", error.hint);
}

#[test]
fn a_session_sub_command_that_is_not_one_is_refused() {
    let error = parse_args(&["session", "drop"]).unwrap_err();
    assert_eq!(error.problem, "session drop is not a sub-command");
    assert_eq!(
        error.hint,
        "the sub-commands are ls, search, resume, stop, send, wait, fork, take, move, export, archive, unarchive, keep, rm, rename, and inspect"
    );
}

#[test]
fn search_takes_words_and_its_options() {
    let search = |args: &[&str]| match parse_args(&[&["session", "search"], args].concat()) {
        Ok(Command::Session(SessionArgs::Search(args))) => Ok(args),
        Ok(other) => panic!("{other:?}"),
        Err(fail) => Err(fail.problem),
    };
    let plain = search(&["token", "bucket"]).expect("a search");
    assert_eq!(plain.text, "token bucket");
    assert!(!plain.here && !plain.json && plain.since.is_none() && plain.limit.is_none());
    let all = search(&[
        "--here",
        "--since",
        "2026-12-18",
        "--limit",
        "3",
        "--json",
        "x",
    ]);
    let all = all.expect("a search");
    assert!(all.here && all.json);
    assert_eq!(all.since.expect("a day").as_str(), "2026-12-18");
    assert_eq!(all.limit, Some(3));

    for (args, problem) in [
        (&[][..], "session search needs the words to look for"),
        (&["  "], "session search needs the words to look for"),
        (&["x", "--since", "May"], "--since May is not a date"),
        (
            &["x", "--since", "2026-12-18", "--since", "2026-12-19"],
            "--since was given twice",
        ),
        (
            &["x", "--limit", "0"],
            "--limit 0 is not a whole number of at least 1",
        ),
    ] {
        assert_eq!(search(args).unwrap_err(), problem);
    }
}

#[test]
fn fork_takes_an_id_and_an_optional_turn() {
    assert_eq!(
        parse_args(&["session", "fork", "01ABC"]).unwrap(),
        Command::Session(SessionArgs::Fork(ForkOpts::new("01ABC")))
    );
    for args in [
        &["session", "fork", "01ABC", "--at", "3"][..],
        &["session", "fork", "--at=3", "01ABC"][..],
    ] {
        assert_eq!(
            parse_args(args).unwrap(),
            Command::Session(SessionArgs::Fork(ForkOpts::new("01ABC").at(3))),
            "{args:?}"
        );
    }
    assert_eq!(
        parse_args(&["session", "fork", "01ABC", "--here"]).unwrap(),
        Command::Session(SessionArgs::Fork(ForkOpts::new("01ABC").with_here(true)))
    );
    assert_eq!(
        parse_args(&["session", "fork", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionFork)
    );
    assert_eq!(
        parse_args(&["help", "session", "fork"]).unwrap(),
        Command::Help(HelpTopic::SessionFork)
    );
}

#[test]
fn take_asks_unless_it_is_told_not_to() {
    let take = |how| {
        let id = "01ABC".to_owned();
        Command::Session(SessionArgs::Take { id, how })
    };
    for (args, how) in [
        (&["session", "take", "01ABC"][..], TakeHow::Ask),
        (&["session", "take", "--yes", "01ABC"][..], TakeHow::Yes),
        (&["session", "take", "01ABC", "--undo"][..], TakeHow::Undo),
    ] {
        assert_eq!(parse_args(args).unwrap(), take(how), "{args:?}");
    }
    for (args, problem) in [
        (&["take"][..], "session take needs the fork to take from"),
        (
            &["take", "01ABC", "01DEF"][..],
            "session take takes one session id",
        ),
        (
            &["take", "01ABC", "--yes", "--undo"][..],
            "--yes and --undo cannot be combined",
        ),
    ] {
        let line = [&["session"][..], args].concat();
        assert_eq!(parse_args(&line).unwrap_err().problem, problem);
    }
    assert_eq!(
        parse_args(&["session", "take", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionTake)
    );
}

#[test]
fn fork_takes_which_files_it_starts_with() {
    for (name, files) in [("turn", ForkFiles::Turn), ("now", ForkFiles::Now)] {
        assert_eq!(
            parse_args(&["session", "fork", "01ABC", "--files", name]).unwrap(),
            Command::Session(SessionArgs::Fork(
                ForkOpts::new("01ABC").with_files(Some(files))
            ))
        );
    }
    let error = parse_args(&["session", "fork", "01ABC", "--files", "then"]).unwrap_err();
    assert_eq!(error.problem, "--files then is not known");
    let both = ["session", "fork", "01ABC", "--here", "--files", "turn"];
    let error = parse_args(&both).unwrap_err();
    assert_eq!(error.problem, "--files turn does not go with --here");
    let both = ["session", "fork", "01ABC", "--here", "--files", "now"];
    assert!(parse_args(&both).is_ok());
}

#[test]
fn fork_refuses_what_is_not_an_id_and_a_turn() {
    let error = parse_args(&["session", "fork"]).unwrap_err();
    assert_eq!(error.problem, "session fork needs the session to copy");
    let error = parse_args(&["session", "fork", "01ABC", "01DEF"]).unwrap_err();
    assert_eq!(error.problem, "session fork takes one session id");
    for turn in ["0", "-1", "x", "4294967296"] {
        let error = parse_args(&["session", "fork", "01ABC", "--at", turn]).unwrap_err();
        assert_eq!(error.problem, format!("--at {turn} is not a turn"));
        assert_eq!(
            error.hint,
            "turns are counted from 1, in the order they ran"
        );
    }
    assert!(parse_args(&["session", "fork", "01ABC", "--at"]).is_err());
    assert!(parse_args(&["session", "fork", "01ABC", "--json"]).is_err());
}

#[test]
fn rename_takes_an_id_and_the_words_after_it_as_the_name() {
    assert_eq!(
        parse_args(&["session", "rename", "01ABC", "fix", "the", "parser"]).unwrap(),
        Command::Session(SessionArgs::Rename {
            id: "01ABC".to_owned(),
            name: "fix the parser".to_owned()
        })
    );
    assert_eq!(
        parse_args(&["session", "rename", "01ABC", "fix the parser"]).unwrap(),
        Command::Session(SessionArgs::Rename {
            id: "01ABC".to_owned(),
            name: "fix the parser".to_owned()
        })
    );
    assert_eq!(
        parse_args(&["session", "rename", "01ABC", "--", "--odd", "name"]).unwrap(),
        Command::Session(SessionArgs::Rename {
            id: "01ABC".to_owned(),
            name: "--odd name".to_owned()
        }),
        "a name that starts with a dash follows `--`"
    );
    assert_eq!(
        parse_args(&["session", "rename", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionRename)
    );
    assert_eq!(
        parse_args(&["help", "session", "rename"]).unwrap(),
        Command::Help(HelpTopic::SessionRename)
    );
}

#[test]
fn rename_refuses_a_missing_id_or_name_and_an_unknown_flag() {
    let error = parse_args(&["session", "rename"]).unwrap_err();
    assert_eq!(error.problem, "session rename needs the session to rename");
    let error = parse_args(&["session", "rename", "01ABC"]).unwrap_err();
    assert_eq!(error.problem, "session rename needs a name");
    assert_eq!(error.hint, "servo session rename <id> <name>");
    assert!(parse_args(&["session", "rename", "01ABC", "--json"]).is_err());
}

#[test]
fn rename_current_takes_every_word_as_the_name_wherever_the_flag_sits() {
    for line in [
        &["session", "rename", "--current", "fix", "the", "parser"][..],
        &["session", "rename", "fix", "--current", "the", "parser"],
        &["session", "rename", "fix the parser", "--current"],
    ] {
        assert_eq!(
            parse_args(line).unwrap(),
            Command::Session(SessionArgs::RenameCurrent {
                name: "fix the parser".to_owned()
            }),
            "{line:?}"
        );
    }
    let error = parse_args(&["session", "rename", "--current"]).unwrap_err();
    assert_eq!(error.problem, "session rename needs a name");
    assert_eq!(error.hint, "servo session rename --current <name>");
    let rename = invoke(&["session", "rename", "--current", "a name"]).unwrap();
    assert!(Access::AgentBash.denied(&rename).is_none());
}

#[test]
fn an_agent_may_rename_a_session() {
    let rename = invoke(&["session", "rename", "01ABC", "a name"]).unwrap();
    assert!(Access::AgentBash.denied(&rename).is_none());
    assert!(help(HelpTopic::Session, Access::AgentBash).contains("rename <id>"));
}

#[test]
fn an_agent_may_not_fork_a_session() {
    let fork = invoke(&["session", "fork", "01ABC"]).unwrap();
    let denied = Access::AgentBash.denied(&fork).expect("it is refused");
    assert!(
        denied
            .problem
            .contains("servo session fork is not available"),
        "{denied}"
    );
    assert!(!help(HelpTopic::Session, Access::AgentBash).contains("fork <id>"));
}

#[test]
fn inspect_refuses_a_subject_it_does_not_know() {
    let error = parse_args(&["session", "inspect", "transcript"]).unwrap_err();
    assert_eq!(error.problem, "session inspect transcript is not a subject");
    assert!(error.hint.contains("--system-prompt"));

    let error = parse_args(&["session", "inspect", "--bogus"]).unwrap_err();
    assert!(error.problem.contains("--bogus"), "{}", error.problem);
}

#[test]
fn inspect_request_refuses_arguments_that_are_not_just_two() {
    let error = parse_args(&["session", "inspect", "request", "01ABC", "7", "extra"]).unwrap_err();
    assert!(
        error.problem.contains("takes a session"),
        "{}",
        error.problem
    );

    let error = parse_args(&["session", "inspect", "request", "01ABC", "-q"]).unwrap_err();
    assert!(error.problem.contains("-q"), "{}", error.problem);
}

#[test]
fn inspect_response_takes_a_session_seq_and_json_flag() {
    assert_eq!(
        parse_args(&["session", "inspect", "response", "01ABC", "12"]).unwrap(),
        Command::Session(SessionArgs::Inspect(InspectArgs::Response {
            session: "01ABC".to_owned(),
            seq: 12,
            json: false,
        }))
    );
    assert_eq!(
        parse_args(&["session", "inspect", "response", "01ABC", "12", "--json"]).unwrap(),
        Command::Session(SessionArgs::Inspect(InspectArgs::Response {
            session: "01ABC".to_owned(),
            seq: 12,
            json: true,
        }))
    );
}

#[test]
fn inspect_response_refuses_a_non_numeric_seq_and_wrong_arity() {
    let error = parse_args(&["session", "inspect", "response", "01ABC", "later"]).unwrap_err();
    assert!(
        error.problem.contains("not an event number"),
        "{}",
        error.problem
    );

    let error = parse_args(&["session", "inspect", "response", "01ABC"]).unwrap_err();
    assert!(
        error.problem.contains("takes a session"),
        "{}",
        error.problem
    );

    let error = parse_args(&["session", "inspect", "response", "01ABC", "12", "-q"]).unwrap_err();
    assert!(error.problem.contains("-q"), "{}", error.problem);
}

/// A resume reads a child's spawn spec back from the logs of the sessions above
/// it, and refuses a child whose ancestor is gone, so the two places that tell a
/// person a child resumes by its id say it only holds while its parent is stored.
#[test]
fn the_resume_help_says_a_child_resumes_by_id_only_while_its_parent_is_stored() {
    let stored = "by its id while the session that started it is still stored";
    for (topic, said) in [
        (HelpTopic::Run, format!("(a child resumes {stored})")),
        (
            HelpTopic::SessionResume,
            format!("a child session resumes {stored}."),
        ),
    ] {
        let text = help(topic, Access::Human);
        // The help is wrapped to a column, so the sentence is read unwrapped.
        let unwrapped = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(unwrapped.contains(&said), "{text}");
    }
}

#[test]
fn the_session_help_of_each_sub_command_is_reachable() {
    assert_eq!(
        parse_args(&["session", "--help"]).unwrap(),
        Command::Help(HelpTopic::Session)
    );
    assert_eq!(
        parse_args(&["session", "ls", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionLs)
    );
    assert_eq!(
        parse_args(&["session", "resume", "-h"]).unwrap(),
        Command::Help(HelpTopic::SessionResume)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionInspect)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "--system-prompt", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionInspect)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "request", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionInspectRequest)
    );
    assert_eq!(
        parse_args(&["session", "inspect", "response", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionInspectResponse)
    );
    assert_eq!(
        parse_args(&["plugin", "ls", "--help"]).unwrap(),
        Command::Help(HelpTopic::PluginLs)
    );
}

#[test]
fn help_refuses_a_subject_of_a_command_that_has_none() {
    let error = parse_args(&["help", "run", "ls"]).unwrap_err();
    assert_eq!(
        error.problem,
        "ls is not a subject of the command before it"
    );

    let error = parse_args(&["help", "--json"]).unwrap_err();
    assert!(error.problem.contains("--json"), "{}", error.problem);
}

#[test]
fn sandbox_status_takes_json_and_nothing_else() {
    assert_eq!(
        parse_args(&["sandbox", "status"]).unwrap(),
        Command::Sandbox(SandboxArgs::Status { json: false })
    );
    assert_eq!(
        parse_args(&["sandbox", "status", "--json"]).unwrap(),
        Command::Sandbox(SandboxArgs::Status { json: true })
    );
    assert_eq!(
        parse_args(&["sandbox"]).unwrap(),
        Command::Sandbox(SandboxArgs::Status { json: false })
    );
    assert_eq!(
        parse_args(&["sandbox", "--json"]).unwrap(),
        Command::Sandbox(SandboxArgs::Status { json: true })
    );
    let error = parse_args(&["sandbox", "inspect"]).unwrap_err();
    assert_eq!(error.problem, "sandbox inspect is not a command");
    assert_eq!(error.hint, "the command is status");
    let error = parse_args(&["sandbox", "status", "--all"]).unwrap_err();
    assert!(error.problem.contains("--all"), "{}", error.problem);
}

#[test]
fn every_sandbox_help_text_is_reachable() {
    assert_eq!(
        parse_args(&["sandbox", "--help"]).unwrap(),
        Command::Help(HelpTopic::Sandbox)
    );
    assert_eq!(
        parse_args(&["sandbox", "status", "--help"]).unwrap(),
        Command::Help(HelpTopic::SandboxStatus)
    );
    assert_eq!(
        parse_args(&["help", "sandbox", "status"]).unwrap(),
        Command::Help(HelpTopic::SandboxStatus)
    );
    assert!(help(HelpTopic::Root, Access::Human).contains("sandbox <cmd>"));
    assert!(help(HelpTopic::SandboxStatus, Access::Human).contains("--json"));
}

fn add_request(name: &str, flags: &[(&str, &str)], program: &[&str]) -> AddRequest {
    let mut request = AddRequest::new(name);
    for (flag, value) in flags {
        request
            .flag(flag, value)
            .expect("a flag the request accepts");
    }
    request.program(program.iter().map(|word| (*word).to_owned()).collect());
    request
}

#[test]
fn every_mcp_listing_form_parses_and_its_aliases_resolve() {
    let listing = |json| Command::Mcp(McpArgs::Ls { json });
    assert_eq!(parse_args(&["mcp"]).unwrap(), listing(false));
    assert_eq!(parse_args(&["mcp", "ls"]).unwrap(), listing(false));
    assert_eq!(parse_args(&["mcp", "list"]).unwrap(), listing(false));
    assert_eq!(parse_args(&["mcp", "--json"]).unwrap(), listing(true));
    assert_eq!(parse_args(&["mcp", "ls", "--json"]).unwrap(), listing(true));
    assert_eq!(
        parse_args(&["mcp", "tools", "github"]).unwrap(),
        Command::Mcp(McpArgs::Tools {
            name: "github".to_owned(),
            json: false
        })
    );
    assert_eq!(
        parse_args(&["mcp", "tools", "github", "--json"]).unwrap(),
        Command::Mcp(McpArgs::Tools {
            name: "github".to_owned(),
            json: true
        })
    );
    assert_eq!(
        parse_args(&["mcp", "login", "linear"]).unwrap(),
        Command::Mcp(McpArgs::Login {
            name: "linear".to_owned()
        })
    );
    assert_eq!(
        parse_args(&["mcp", "approve", "linear"]).unwrap(),
        Command::Mcp(McpArgs::Approve {
            name: "linear".to_owned()
        })
    );
}

#[test]
fn mcp_rm_defaults_to_the_user_scope_and_takes_every_alias() {
    for sub in ["rm", "remove", "delete"] {
        assert_eq!(
            parse_args(&["mcp", sub, "github"]).unwrap(),
            Command::Mcp(McpArgs::Rm {
                name: "github".to_owned(),
                scope: ConfigScope::User
            }),
            "mcp {sub}"
        );
    }
    assert_eq!(
        parse_args(&["mcp", "rm", "github", "--scope", "project"]).unwrap(),
        Command::Mcp(McpArgs::Rm {
            name: "github".to_owned(),
            scope: ConfigScope::Project
        })
    );
    assert_eq!(
        parse_args(&["mcp", "rm", "--scope=project", "github"]).unwrap(),
        Command::Mcp(McpArgs::Rm {
            name: "github".to_owned(),
            scope: ConfigScope::Project
        })
    );
}

#[test]
fn mcp_add_collects_the_flags_the_name_and_the_program_after_the_dashes() {
    let command = parse_args(&[
        "mcp",
        "add",
        "github",
        "--scope",
        "project",
        "--env",
        "MODE=ro",
        "--env-secret=TOKEN=github-pat",
        "--",
        "gh-mcp",
        "stdio",
    ])
    .unwrap();
    assert_eq!(
        command,
        Command::Mcp(McpArgs::Add(Box::new(add_request(
            "github",
            &[
                ("scope", "project"),
                ("env", "MODE=ro"),
                ("env-secret", "TOKEN=github-pat")
            ],
            &["gh-mcp", "stdio"]
        ))))
    );
}

#[test]
fn mcp_add_reads_a_remote_server_with_its_flags_in_any_order() {
    let command = parse_args(&[
        "mcp",
        "add",
        "--url",
        "https://mcp.example.com/mcp",
        "linear",
        "--header-secret",
        "X-Api-Key=linear-key",
        "--oauth-scope",
        "read",
        "--oauth-scope",
        "write",
    ])
    .unwrap();
    assert_eq!(
        command,
        Command::Mcp(McpArgs::Add(Box::new(add_request(
            "linear",
            &[
                ("url", "https://mcp.example.com/mcp"),
                ("header-secret", "X-Api-Key=linear-key"),
                ("oauth-scope", "read"),
                ("oauth-scope", "write"),
            ],
            &[]
        ))))
    );
}

#[test]
fn mcp_add_takes_insecure_as_a_boolean_opt_in_without_swallowing_the_next_flag() {
    let command = parse_args(&[
        "mcp",
        "add",
        "local",
        "--insecure",
        "--url",
        "http://127.0.0.1:9000/mcp",
    ])
    .unwrap();
    assert_eq!(
        command,
        Command::Mcp(McpArgs::Add(Box::new(add_request(
            "local",
            &[("insecure", "true"), ("url", "http://127.0.0.1:9000/mcp")],
            &[]
        ))))
    );
}

/// Everything after `--` belongs to the program, flags and `--help` included.
#[test]
fn mcp_add_leaves_what_follows_the_dashes_to_the_program() {
    let command = parse_args(&[
        "mcp", "add", "x", "--", "prog", "--scope", "project", "--help", "-h", "--",
    ])
    .unwrap();
    assert_eq!(
        command,
        Command::Mcp(McpArgs::Add(Box::new(add_request(
            "x",
            &[],
            &["prog", "--scope", "project", "--help", "-h", "--"]
        ))))
    );
}

#[test]
fn mcp_add_without_a_program_still_parses_so_the_request_can_say_what_is_missing() {
    let command = parse_args(&["mcp", "add", "github"]).unwrap();
    assert_eq!(
        command,
        Command::Mcp(McpArgs::Add(Box::new(add_request("github", &[], &[]))))
    );
}

#[test]
fn the_mcp_forms_refuse_what_they_cannot_read() {
    for (argv, problem) in [
        (&["mcp", "bogus"][..], "mcp bogus is not a sub-command"),
        (&["mcp", "ls", "extra"][..], "extra"),
        (&["mcp", "ls", "--bogus"][..], "--bogus"),
        (&["mcp", "tools"][..], "mcp tools needs a server name"),
        (&["mcp", "tools", "a", "b"][..], "one server name"),
        (&["mcp", "rm"][..], "mcp rm needs a server name"),
        (&["mcp", "rm", "a", "b"][..], "one server name"),
        (
            &["mcp", "rm", "a", "--scope", "global"][..],
            "global is not a scope",
        ),
        (&["mcp", "rm", "a", "--scope"][..], "--scope"),
        (
            &["mcp", "rm", "a", "--scope", "user", "--scope", "user"][..],
            "--scope",
        ),
        (&["mcp", "login"][..], "mcp login needs a server name"),
        (&["mcp", "logout"][..], "mcp logout needs a server name"),
        (&["mcp", "logout", "a", "b"][..], "one server name"),
        (&["mcp", "add-json"][..], "mcp add-json needs"),
        (
            &["mcp", "add-json", "a", "{}", "--scope", "global"][..],
            "global is not a scope",
        ),
        (&["mcp", "add-json", "a", "{}", "--bogus"][..], "--bogus"),
        (&["mcp", "login", "a", "b"][..], "one server name"),
        (&["mcp", "approve"][..], "mcp approve needs a server name"),
        (&["mcp", "approve", "a", "b"][..], "one server name"),
        (&["mcp", "add"][..], "mcp add needs a server name"),
        (
            &["mcp", "add", "--", "prog"][..],
            "mcp add needs a server name",
        ),
        (
            &["mcp", "add", "a", "b", "--", "prog"][..],
            "one server name",
        ),
        (
            &["mcp", "add", "a", "--token", "x", "--", "p"][..],
            "--token is not a flag",
        ),
        (
            &["mcp", "add", "a", "--env", "NOEQUALS", "--", "p"][..],
            "KEY=VALUE",
        ),
        (
            &["mcp", "add", "a", "--scope", "global", "--", "p"][..],
            "global is not a scope",
        ),
        (&["mcp", "add", "a", "--env"][..], "--env"),
        (&["mcp", "add", "a", "-e", "--", "p"][..], "-e"),
    ] {
        let error = parse_args(argv).expect_err(&format!("{argv:?} is refused"));
        assert!(
            error.problem.contains(problem),
            "{argv:?}: {} / {}",
            error.problem,
            error.hint
        );
        assert!(!error.hint.is_empty(), "{argv:?} has no hint");
    }
}

#[test]
fn every_mcp_help_topic_is_reachable() {
    for (argv, topic) in [
        (&["mcp", "--help"][..], HelpTopic::Mcp),
        (&["mcp", "-h"][..], HelpTopic::Mcp),
        (&["mcp", "ls", "--help"][..], HelpTopic::McpLs),
        (&["mcp", "list", "-h"][..], HelpTopic::McpLs),
        (&["mcp", "tools", "--help"][..], HelpTopic::McpTools),
        (&["mcp", "add", "--help"][..], HelpTopic::McpAdd),
        (&["mcp", "add", "x", "-h"][..], HelpTopic::McpAdd),
        (&["mcp", "rm", "--help"][..], HelpTopic::McpRm),
        (&["mcp", "remove", "-h"][..], HelpTopic::McpRm),
        (&["mcp", "login", "--help"][..], HelpTopic::McpLogin),
        (&["mcp", "logout", "--help"][..], HelpTopic::McpLogout),
        (&["mcp", "add-json", "--help"][..], HelpTopic::McpAddJson),
        (&["help", "mcp", "logout"][..], HelpTopic::McpLogout),
        (&["help", "mcp", "add-json"][..], HelpTopic::McpAddJson),
        (&["help", "mcp"][..], HelpTopic::Mcp),
        (&["help", "mcp", "ls"][..], HelpTopic::McpLs),
        (&["help", "mcp", "list"][..], HelpTopic::McpLs),
        (&["help", "mcp", "tools"][..], HelpTopic::McpTools),
        (&["help", "mcp", "add"][..], HelpTopic::McpAdd),
        (&["help", "mcp", "rm"][..], HelpTopic::McpRm),
        (&["help", "mcp", "delete"][..], HelpTopic::McpRm),
        (&["help", "mcp", "login"][..], HelpTopic::McpLogin),
        (&["mcp", "approve", "--help"][..], HelpTopic::McpApprove),
        (&["mcp", "approve", "x", "-h"][..], HelpTopic::McpApprove),
        (&["help", "mcp", "approve"][..], HelpTopic::McpApprove),
    ] {
        assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
    }
    let error = parse_args(&["help", "mcp", "frobnicate"]).unwrap_err();
    assert!(error.problem.contains("not a subject"), "{}", error.problem);
}

#[test]
fn the_index_lists_mcp_and_each_mcp_page_says_what_it_takes() {
    let index = help(HelpTopic::Root, Access::Human);
    assert!(index.contains("mcp <cmd>"), "{index}");

    for (topic, usage) in [
        (HelpTopic::Mcp, "Usage: servo mcp <cmd>"),
        (HelpTopic::McpLs, "Usage: servo mcp ls [options]"),
        (
            HelpTopic::McpTools,
            "Usage: servo mcp tools <name> [options]",
        ),
        (HelpTopic::McpAdd, "Usage: servo mcp add <name>"),
        (HelpTopic::McpRm, "Usage: servo mcp rm <name> [options]"),
        (HelpTopic::McpLogin, "Usage: servo mcp login <name>"),
        (HelpTopic::McpLogout, "Usage: servo mcp logout <name>"),
        (HelpTopic::McpAddJson, "Usage: servo mcp add-json [<name>]"),
        (HelpTopic::McpApprove, "Usage: servo mcp approve <name>"),
    ] {
        let text = help(topic, Access::Human);
        assert!(text.starts_with(usage), "{topic:?}: {text}");
        assert!(text.ends_with('\n'), "{topic:?} does not end in a newline");
    }
    let add = help(HelpTopic::McpAdd, Access::Human);
    for flag in [
        "--scope",
        "--description",
        "--env ",
        "--env-secret",
        "--type",
        "--url",
        "--insecure",
        "--header ",
        "--header-secret",
        "--oauth-client-id",
        "--oauth-client-secret",
        "--oauth-scope",
        "--oauth-callback-port",
    ] {
        assert!(add.contains(flag), "`mcp add` help is missing {flag}");
    }
    assert!(help(HelpTopic::McpLs, Access::Human).contains("--json"));
    assert!(help(HelpTopic::McpTools, Access::Human).contains("--json"));
    assert!(
        help(HelpTopic::Mcp, Access::Human).contains("list"),
        "an alias is shown"
    );
    assert!(
        help(HelpTopic::Mcp, Access::Human).contains("delete"),
        "an alias is shown"
    );
}

#[test]
fn an_agent_bash_call_can_list_servers_and_their_tools() {
    for argv in [
        &["mcp"][..],
        &["mcp", "ls"][..],
        &["mcp", "list", "--json"][..],
        &["mcp", "tools", "github"][..],
        &["mcp", "tools", "github", "--json"][..],
        &["mcp", "--help"][..],
        &["mcp", "ls", "--help"][..],
        &["mcp", "tools", "--help"][..],
        &["help", "mcp"][..],
        &["help", "mcp", "tools"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        assert!(
            Access::AgentBash.denied(&command).is_none(),
            "{argv:?} is still available"
        );
    }
}

#[test]
fn an_agent_bash_call_cannot_change_approve_or_log_in_to_a_server_or_read_about_doing_so() {
    for argv in [
        &["mcp", "add", "x", "--", "y"][..],
        &["mcp", "add", "x", "--url", "https://example.com/mcp"][..],
        &["mcp", "rm", "x"][..],
        &["mcp", "remove", "x", "--scope", "project"][..],
        &["mcp", "login", "x"][..],
        &["mcp", "logout", "x"][..],
        &["mcp", "add-json", "x", "{}"][..],
        &["mcp", "logout", "--help"][..],
        &["help", "mcp", "add-json"][..],
        &["mcp", "approve", "x"][..],
        &["mcp", "add", "--help"][..],
        &["mcp", "rm", "--help"][..],
        &["mcp", "login", "--help"][..],
        &["mcp", "approve", "--help"][..],
        &["help", "mcp", "add"][..],
        &["help", "mcp", "rm"][..],
        &["help", "mcp", "login"][..],
        &["help", "mcp", "approve"][..],
    ] {
        let command = invoke(argv).expect("a parsed command");
        let fail = Access::AgentBash
            .denied(&command)
            .unwrap_or_else(|| panic!("{argv:?} should be refused"));
        assert!(
            fail.to_string()
                .contains("not available from a bash tool call"),
            "{argv:?}: {fail}"
        );
        assert!(
            !fail.hint.is_empty() && fail.hint.contains("ask the user"),
            "{argv:?}: {}",
            fail.hint
        );
        assert!(
            Access::Human.denied(&command).is_none(),
            "a person may run {argv:?}"
        );
    }
}

#[test]
fn an_agent_bash_call_does_not_see_how_to_change_approve_or_log_in_in_help() {
    let root = help(HelpTopic::Root, Access::AgentBash);
    assert!(root.contains("mcp <cmd>"), "{root}");
    assert!(!root.contains("add, or remove MCP"), "{root}");
    assert!(root.contains("List MCP servers and their tools"), "{root}");

    let mcp = help(HelpTopic::Mcp, Access::AgentBash);
    assert!(mcp.contains("ls [options]"), "{mcp}");
    assert!(mcp.contains("tools <name>"), "{mcp}");
    for hidden in [
        "add <name>",
        "add-json",
        "rm <name>",
        "login <name>",
        "logout <name>",
        "approve <name>",
    ] {
        assert!(!mcp.contains(hidden), "{hidden} shown: {mcp}");
    }
    assert!(mcp.ends_with('\n'), "{mcp:?}");

    let human = help(HelpTopic::Mcp, Access::Human);
    for shown in [
        "add <name>",
        "add-json",
        "rm <name>",
        "login <name>",
        "logout <name>",
        "approve <name>",
    ] {
        assert!(human.contains(shown), "{shown} missing: {human}");
    }
    assert!(
        help(HelpTopic::Root, Access::Human).contains("add, or remove MCP"),
        "a person still reads the whole index"
    );
}

#[test]
fn the_mcp_help_pages_read_as_written() {
    let mut pages = String::new();
    for (name, topic, access) in [
        (
            "root, as an agent sees it",
            HelpTopic::Root,
            Access::AgentBash,
        ),
        ("mcp", HelpTopic::Mcp, Access::Human),
        (
            "mcp, as an agent sees it",
            HelpTopic::Mcp,
            Access::AgentBash,
        ),
        ("mcp ls", HelpTopic::McpLs, Access::Human),
        ("mcp tools", HelpTopic::McpTools, Access::Human),
        ("mcp add", HelpTopic::McpAdd, Access::Human),
        ("mcp add-json", HelpTopic::McpAddJson, Access::Human),
        ("mcp rm", HelpTopic::McpRm, Access::Human),
        ("mcp login", HelpTopic::McpLogin, Access::Human),
        ("mcp logout", HelpTopic::McpLogout, Access::Human),
        ("mcp approve", HelpTopic::McpApprove, Access::Human),
    ] {
        pages.push_str(&format!("=== {name} ===\n{}\n", help(topic, access)));
    }
    insta::assert_snapshot!(pages);
}

#[test]
fn an_output_schema_comes_from_a_file_or_from_stdin() {
    let source = |argv: &[&str]| run_of(argv).output_schema;
    let file = Some(SchemaSource::File(PathBuf::from("s.json")));
    assert_eq!(source(&["run", "--output-schema", "s.json", "do it"]), file);
    assert_eq!(source(&["run", "do it", "--output-schema=s.json"]), file);
    assert_eq!(
        source(&["run", "--output-schema", "-", "do it"]),
        Some(SchemaSource::Stdin)
    );
    assert_eq!(source(&["run", "do it"]), None);
}

#[test]
fn an_output_schema_is_refused_twice_without_a_file_or_beside_a_task_on_stdin() {
    let refusal = |argv: &[&str]| parse_args(argv).unwrap_err().to_string();
    assert_eq!(
        refusal(&["run", "--output-schema", "a", "--output-schema", "b", "x"]),
        "an answer is held to one schema"
    );
    assert_eq!(
        refusal(&["run", "x", "--output-schema"]),
        "--output-schema takes a file"
    );
    assert_eq!(
        refusal(&["run", "--output-schema", "-", "-"]),
        "the task and the schema cannot both come from stdin"
    );
}

#[test]
fn a_run_is_saved_unless_it_is_told_not_to_be() {
    assert!(!run_of(&["run", "do it"]).no_session);
    assert!(run_of(&["run", "--no-session", "do it"]).no_session);
    for argv in [
        ["run", "--no-session", "-r", "go on"],
        ["run", "--resume=01ABC", "--no-session", "go on"],
    ] {
        assert_eq!(
            parse_args(&argv).unwrap_err().to_string(),
            "--no-session cannot be used with --resume"
        );
    }
}

#[test]
fn a_run_takes_one_limit_of_each_kind() {
    let limits = run_of(&[
        "run",
        "--max-requests",
        "20",
        "--max-tokens=5000",
        "--max-cost",
        "0.50",
        "do it",
    ])
    .limits;
    let wanted = SpendLimits::default()
        .with_requests(Some(20))
        .with_tokens(Some(5000))
        .with_cost_micros(Some(500_000));
    assert_eq!(limits, wanted);
    assert!(run_of(&["run", "do it"]).limits.is_empty());
}

#[test]
fn a_limit_that_is_none_or_given_twice_is_refused() {
    let refusal = |argv: &[&str]| parse_args(argv).unwrap_err().to_string();
    for (flag, values, what) in [
        (
            "--max-requests",
            ["0", "1.5", "-1", "many"],
            "a whole number of at least 1",
        ),
        (
            "--max-tokens",
            ["0", "1.5", "-1", "many"],
            "a whole number of at least 1",
        ),
        (
            "--max-cost",
            ["0", "-1", "NaN", "$5"],
            "an amount of US dollars above 0",
        ),
    ] {
        for value in values {
            assert_eq!(
                refusal(&["run", &format!("{flag}={value}"), "x"]),
                format!("{flag} is {value}, which is not {what}")
            );
        }
        assert_eq!(
            refusal(&["run", "x", flag]),
            format!("{flag} takes an amount")
        );
        assert_eq!(
            refusal(&["run", flag, "1", flag, "2", "x"]),
            "a run has one limit of each kind"
        );
    }
}

#[test]
fn a_first_message_opens_the_terminal() {
    let prompt = |argv: &[&str]| match parse_args(argv).unwrap() {
        Command::Tui(args) | Command::Session(SessionArgs::Resume(args)) => args.prompt,
        other => panic!("expected the terminal, got {other:?}"),
    };
    let said = Some("fix the test".to_owned());
    for argv in [
        &["-p", "fix the test"][..],
        &["--prompt", "fix the test"][..],
        &["--prompt=fix the test", "-m", "a/b"][..],
        &["-r", "-p", "fix the test"][..],
        &["-r", "01ABC", "--prompt=fix the test"][..],
        &["session", "resume", "01ABC", "-p", "fix the test"][..],
    ] {
        assert_eq!(prompt(argv), said, "{argv:?}");
    }
    assert_eq!(prompt(&["-p", "/help"]), Some("/help".to_owned()));
    assert_eq!(prompt(&["-p", "--cwd"]), Some("--cwd".to_owned()));
    assert_eq!(prompt(&[]), None);
}

#[test]
fn a_first_message_is_one_text_and_no_command_follows_it() {
    for (argv, said) in [
        (&["-p"][..], "--prompt takes the message"),
        (&["-p", "  "][..], "--prompt takes the message"),
        (&["--prompt="][..], "--prompt takes the message"),
        (&["-p", "a", "--prompt", "b"][..], "one first message"),
        (&["-p", "a", "run", "b"][..], "no command can follow it"),
        (&["-p", "a", "b"][..], "no command can follow it"),
    ] {
        let error = parse_args(argv).unwrap_err();
        assert!(error.problem.contains(said), "{argv:?}: {}", error.problem);
    }
    assert!(parse_args(&["run", "-p", "a"]).is_err());
    assert!(!help(HelpTopic::Root, Access::AgentBash).contains("--prompt"));
    assert!(help(HelpTopic::Root, Access::Human).contains("-p, --prompt <text>"));
}

#[test]
fn a_time_limit_is_a_whole_number_with_a_unit() {
    for (typed, seconds) in [("1s", 1), ("90s", 90), ("30m", 1800), ("2h", 7200)] {
        let limit = run_of(&["run", "--max-time", typed, "do it"])
            .max_time
            .expect("a limit");
        assert_eq!(limit.after.as_secs(), seconds, "{typed}");
        assert_eq!(limit.typed, typed);
    }
    assert!(
        run_of(&["run", "--max-time=5m", "do it"])
            .max_time
            .is_some()
    );
    assert_eq!(run_of(&["run", "do it"]).max_time, None);
}

#[test]
fn a_time_limit_in_any_other_form_is_refused() {
    for typed in [
        "90",
        "0s",
        "0h",
        "1.5h",
        "-1s",
        "+5s",
        "1d",
        "m",
        "",
        "1h30m",
        "5S",
        "9999999999999999999h",
    ] {
        let fail = parse_args(&["run", "--max-time", typed, "do it"]).unwrap_err();
        assert!(
            fail.message().contains("is not a time of at least 1s"),
            "{typed}: {}",
            fail.message()
        );
    }
    let twice = ["run", "--max-time", "1m", "--max-time", "2m", "do it"];
    let fail = parse_args(&twice).unwrap_err();
    assert!(fail.message().contains("only once"), "{}", fail.message());
    let fail = parse_args(&["run", "do it", "--max-time"]).unwrap_err();
    assert!(
        fail.message().contains("takes a time"),
        "{}",
        fail.message()
    );
}

#[test]
fn usage_of_a_project_is_not_usage_of_a_session() {
    for argv in [&["usage", "--here"][..], &["usage", "--here", "--json"][..]] {
        assert!(
            matches!(
                parse_args(argv).unwrap(),
                Command::Usage(UsageArgs { here: true, .. })
            ),
            "{argv:?}"
        );
    }
    let fail = parse_args(&["usage", "--here", "--session", "01A"]).unwrap_err();
    assert!(
        fail.message().contains("pass one of them"),
        "{}",
        fail.message()
    );
}

#[test]
fn mcp_enable_and_disable_take_a_name_and_a_scope() {
    let switch = |name: &str, scope, disabled| {
        Command::Mcp(McpArgs::Switch {
            name: name.to_owned(),
            scope,
            disabled,
        })
    };
    assert_eq!(
        parse_args(&["mcp", "disable", "github"]).unwrap(),
        switch("github", ConfigScope::User, true)
    );
    assert_eq!(
        parse_args(&["mcp", "enable", "github", "--scope", "project"]).unwrap(),
        switch("github", ConfigScope::Project, false)
    );
    for argv in [
        &["mcp", "disable"][..],
        &["mcp", "enable", "a", "b"][..],
        &["mcp", "disable", "a", "--scope", "global"][..],
    ] {
        assert!(parse_args(argv).is_err(), "{argv:?}");
    }
}

#[test]
fn stop_takes_sessions_by_id_or_all_of_them() {
    let stop = |ids: &[&str], all| {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        Command::Session(SessionArgs::Stop { ids, all })
    };
    assert_eq!(
        parse_args(&["session", "stop", "01AB"]).unwrap(),
        stop(&["01AB"], false)
    );
    assert_eq!(
        parse_args(&["session", "stop", "01AB", "01CD"]).unwrap(),
        stop(&["01AB", "01CD"], false)
    );
    assert_eq!(
        parse_args(&["session", "stop", "--all"]).unwrap(),
        stop(&[], true)
    );
    assert_eq!(
        parse_args(&["session", "stop", "01AB", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionStop)
    );
    let none = parse_args(&["session", "stop"]).unwrap_err();
    assert_eq!(none.problem, "session stop needs the sessions to stop");
    assert!(none.hint.contains("--all"), "{none:?}");
    let both = parse_args(&["session", "stop", "--all", "01AB"]).unwrap_err();
    assert!(both.problem.contains("--all"), "{both:?}");
    // It would name every session there is.
    let empty = parse_args(&["session", "stop", ""]).unwrap_err();
    assert_eq!(empty.problem, "session stop needs the sessions to stop");
}

fn sent(argv: &[&str]) -> SendArgs {
    match parse_args(&[&["session", "send"], argv].concat()).unwrap() {
        Command::Session(SessionArgs::Send(args)) => args,
        other => panic!("{other:?}"),
    }
}

#[test]
fn send_takes_a_session_a_message_and_what_goes_with_it() {
    let plain = SendArgs {
        id: "01AB".to_owned(),
        message: Task::Text("carry on".to_owned()),
        steer: false,
        attach: Vec::new(),
        from: None,
        wait: false,
    };
    assert_eq!(sent(&["01AB", "carry on"]), plain);
    assert_eq!(
        sent(&["01AB", "-"]),
        SendArgs {
            message: Task::Stdin,
            ..plain
        }
    );
    let everything = [
        "--steer",
        "01AB",
        "--attach",
        "a.png",
        "--from=acme/app#7",
        "see @this and /that",
        "--attach=b.pdf",
        "--wait",
    ];
    assert_eq!(
        sent(&everything),
        SendArgs {
            id: "01AB".to_owned(),
            message: Task::Text("see @this and /that".to_owned()),
            steer: true,
            attach: vec!["a.png".into(), "b.pdf".into()],
            from: Some("acme/app#7".to_owned()),
            wait: true,
        }
    );
    // A message that starts with a dash.
    assert_eq!(
        sent(&["01AB", "--", "--no"]).message,
        Task::Text("--no".to_owned())
    );
    assert_eq!(
        parse_args(&["session", "send", "01AB", "hi", "--help"]).unwrap(),
        Command::Help(HelpTopic::SessionSend)
    );
}

#[test]
fn send_says_what_it_lacks_and_what_it_cannot_take() {
    let refused = |argv: &[&str]| {
        let fail = parse_args(&[&["session", "send"], argv].concat()).unwrap_err();
        assert!(!fail.hint.is_empty(), "{fail:?}");
        fail.to_string()
    };
    for none in [&[][..], &["01AB"], &["", "hi"]] {
        assert_eq!(
            refused(none),
            "session send needs a session and a message",
            "{none:?}"
        );
    }
    assert_eq!(refused(&["01AB", "hi", "there"]), "send takes one message");
    assert_eq!(
        refused(&["01AB", "hi", "--attach"]),
        "--attach takes a file"
    );
    assert_eq!(
        refused(&["01AB", "hi", "--from"]),
        "--from takes the name of where the text came from"
    );
    assert_eq!(
        refused(&["01AB", "hi", "--from", "a", "--from", "b"]),
        "text comes from one place"
    );
    assert!(refused(&["01AB", "hi", "--timeout", "5"]).contains("--timeout"));
}

#[test]
fn where_text_came_from_is_named_in_a_few_plain_characters() {
    let forty = "a".repeat(40);
    for name in ["acme/app#7", "mail", "A-z_0.9/#:", &forty] {
        let Command::Run(run) = parse_args(&["run", "fix it", "--from", name]).unwrap() else {
            panic!("a run");
        };
        assert_eq!(run.from.as_deref(), Some(name));
        assert_eq!(sent(&["01AB", "hi", "--from", name]).from, run.from);
    }
    let long = "a".repeat(41);
    for name in ["", "two words", "a\nb", "issue]", "\u{e9}", &long] {
        for argv in [
            ["run", "fix it", "--from", name].as_slice(),
            &["session", "send", "01AB", "hi", "--from", name],
        ] {
            let fail = parse_args(argv).unwrap_err();
            assert!(fail.to_string().contains("at most 40"), "{fail:?}");
            assert!(fail.hint.contains("--from"), "{fail:?}");
        }
    }
    let Command::Run(run) = parse_args(&["run", "fix it"]).unwrap() else {
        panic!("a run");
    };
    assert_eq!(run.from, None);
    assert!(help(HelpTopic::Run, Access::Human).contains("--from <name>"));
}

#[test]
fn a_run_can_be_named_and_left_to_itself() {
    for flag in ["-d", "--detach"] {
        let run = run_of(&["run", flag, "--name", "Fix  it", "fix it"]);
        assert!(run.detach);
        assert_eq!(run.name.as_deref(), Some("Fix  it"));
        assert_eq!(run.task, Task::Text("fix it".to_owned()));
    }
    let long = "a".repeat(90);
    let resumed = run_of(&["run", "-r=01AB", "--name", &long, "go on"]);
    assert_eq!((resumed.name, resumed.detach), (Some(long), false));

    for (argv, why) in [
        (&["--no-session", "-d"][..], "cannot be used with --detach"),
        (
            &["--no-session", "--name", "x"],
            "cannot be used with --name",
        ),
        (&["--name", " "], "at least one character"),
        (&["--name", "a\nb"], "control character"),
        (&["--name"], "takes a title"),
        (&["--name", "x", "--name", "y"], "one name"),
    ] {
        let fail = parse_args(&[&["run", "fix it"], argv].concat()).unwrap_err();
        assert!(fail.to_string().contains(why), "{argv:?}: {fail:?}");
    }
}

#[test]
fn an_agent_bash_call_cannot_leave_a_run_to_itself() {
    let detached = invoke(&["run", "-d", "x"]).unwrap();
    assert!(Access::AgentBash.denied(&detached).is_some());
    assert!(Access::Human.denied(&detached).is_none());
    assert!(!help(HelpTopic::Run, Access::AgentBash).contains("--detach"));
    let human = help(HelpTopic::Run, Access::Human);
    assert!(human.contains("--detach") && human.contains("--name <name>"));
}

#[test]
fn wait_takes_a_session_a_limit_and_how_to_say_it() {
    let waits = |argv: &[&str]| match parse_args(&[&["session", "wait"], argv].concat()).unwrap() {
        Command::Session(SessionArgs::Wait(args)) => args,
        other => panic!("{other:?}"),
    };
    let plain = WaitArgs {
        id: "01AB".to_owned(),
        timeout: None,
        progress: false,
        json: false,
    };
    assert_eq!(waits(&["01AB"]), plain);
    assert_eq!(
        waits(&["--timeout", "90", "--progress", "01AB", "--json"]),
        WaitArgs {
            id: "01AB".to_owned(),
            timeout: Some(std::time::Duration::from_secs(90)),
            progress: true,
            json: true,
        }
    );
    assert_eq!(
        parse_args(&["session", "wait", "-h"]).unwrap(),
        Command::Help(HelpTopic::SessionWait)
    );
    for argv in [&[][..], &[""], &["--json"]] {
        let fail = parse_args(&[&["session", "wait"], argv].concat()).unwrap_err();
        assert_eq!(fail.to_string(), "session wait needs a session", "{argv:?}");
    }
    let fail = parse_args(&["session", "wait", "01AB", "01CD"]).unwrap_err();
    assert_eq!(fail.to_string(), "wait takes one session");
    for time in [
        "0",
        "-1",
        "+5",
        "1.5",
        "30s",
        "soon",
        "",
        "99999999999999999999",
    ] {
        let time = format!("--timeout={time}");
        let fail = parse_args(&["session", "wait", "01AB", &time]).unwrap_err();
        assert!(fail.to_string().contains("at least 1"), "{time}: {fail:?}");
    }
}

#[test]
fn a_run_reads_the_further_start_options() {
    let run = run_of;
    let args = run(&[
        "run",
        "--read-only",
        "--simple",
        "--trust",
        "--plugin",
        "one",
        "--plugin=two",
        "--allow",
        "git  push",
        "--allow=npm test",
        "--deny",
        "rm *",
        "do it",
    ]);
    assert!(args.read_only && args.simple && args.trust);
    assert_eq!(args.plugins, [PathBuf::from("one"), "two".into()]);
    assert_eq!(args.allow, ["git push", "npm test"]);
    assert_eq!(args.deny, ["rm *"]);

    let args = run(&["run", "--worktree=fix", "--base", "origin/main", "do it"]);
    assert_eq!(args.worktree, WorktreeChoice::New(Some("fix".to_owned())));
    assert_eq!(args.base.as_deref(), Some("origin/main"));

    assert!(run(&["run", "-r", "01ABC", "--fork", "do it"]).fork);
}

#[test]
fn the_terminal_reads_the_further_start_options() {
    let started = terminal_of(&[
        "--agent",
        "reviewer",
        "--attach",
        "shot.png",
        "--attach=spec.pdf",
        "--name",
        "Login page",
        "--read-only",
        "--simple",
        "--plugin",
        "deploys",
    ]);
    assert_eq!(
        started,
        TerminalArgs {
            agent: Some("reviewer".to_owned()),
            attach: vec!["shot.png".into(), "spec.pdf".into()],
            name: Some("Login page".to_owned()),
            read_only: true,
            simple: true,
            plugins: vec!["deploys".into()],
            ..TerminalArgs::default()
        }
    );
    for argv in [
        &["-r", "01ABC", "--fork", "--read-only"][..],
        &["session", "resume", "--fork", "--read-only", "01ABC"][..],
    ] {
        let resumed = terminal_of(argv);
        assert_eq!(resumed.resume, reopened("01ABC"), "{argv:?}");
        assert!(resumed.fork && resumed.read_only, "{argv:?}");
    }
}

#[test]
fn start_options_that_do_not_fit_together_are_refused_with_what_to_type() {
    for (argv, why, hint) in [
        (&["run", "--fork", "go"][..], "--fork needs --resume", "-r"),
        (&["--fork"][..], "--fork needs --resume", "-r"),
        (
            &["run", "--base", "main", "go"][..],
            "--base needs --worktree",
            "--worktree --base",
        ),
        (
            &["--base", "main"][..],
            "--base needs --worktree",
            "--worktree --base",
        ),
        (
            &["--worktree", "--base", "main", "--base", "dev"][..],
            "one commit",
            "only once",
        ),
        (
            &["--worktree", "--base", ""][..],
            "--base takes a commit",
            "origin/main",
        ),
        (
            &["run", "--read-only", "--worktree", "go"][..],
            "--read-only cannot be used with --worktree",
            "drop one",
        ),
        (
            &["--read-only", "--worktree"][..],
            "--read-only cannot be used with --worktree",
            "drop one",
        ),
        (
            &["-r", "01ABC", "--name", "Login"][..],
            "--name cannot be used with --resume",
            "servo session rename",
        ),
        (
            &["session", "resume", "01ABC", "--name", "Login"][..],
            "--name cannot be used with --resume",
            "servo session rename",
        ),
        (&["--name", " "][..], "", "one line"),
        (&["--name", "a", "--name", "b"][..], "one name", "only once"),
        (
            &["--name", "Login", "run", "go"][..],
            "--name",
            "servo session rename",
        ),
        (
            &["--agent", "a", "--agent", "b"][..],
            "one agent",
            "only once",
        ),
        (&["--attach"][..], "--attach takes a file", "shot.png"),
        (
            &["run", "--allow", "git push", "--deny", "git  push", "go"][..],
            "both --allow and --deny",
            "one of them",
        ),
        (
            &["run", "--allow", " ", "go"][..],
            "not a command",
            "git push",
        ),
        (&["run", "--deny"][..], "--deny takes a command", "git push"),
    ] {
        let refused = parse_args(argv).expect_err("refused");
        assert!(refused.problem.contains(why), "{argv:?}: {refused:?}");
        assert!(refused.hint.contains(hint), "{argv:?}: {refused:?}");
    }
}

/// What only plain `servo` takes is not silently dropped in front of a command.
#[test]
fn a_terminal_start_option_in_front_of_a_command_is_refused() {
    for argv in [
        &["--agent", "a", "run", "go"][..],
        &["--attach", "a.png", "run", "go"][..],
        &["--read-only", "run", "go"][..],
        &["--simple", "run", "go"][..],
        &["--plugin", "deploys", "run", "go"][..],
        &["--fork", "session", "resume"][..],
        &["--base", "main", "run", "go"][..],
    ] {
        parse_args(argv).expect_err(&format!("{argv:?}"));
    }
}

#[test]
fn a_bash_call_may_narrow_a_run_and_not_widen_it() {
    let denied = |argv: &[&str]| {
        let raw = argv.iter().map(OsString::from);
        Access::AgentBash.denied(&parse_invocation(raw).unwrap())
    };
    for (flag, argv) in [
        ("--fork", &["run", "-r", "01ABC", "--fork", "go"][..]),
        ("--simple", &["run", "--simple", "go"][..]),
        ("--plugin", &["run", "--plugin", "deploys", "go"][..]),
        ("--trust", &["run", "--trust", "go"][..]),
        ("--allow", &["run", "--allow", "git push", "go"][..]),
    ] {
        let failure = denied(argv).expect("refused").to_string();
        assert!(
            failure.contains(&format!("{flag} is not available from a bash tool call")),
            "{failure}"
        );
        assert!(!help(HelpTopic::Run, Access::AgentBash).contains(&format!(" {flag}")));
        assert!(help(HelpTopic::Run, Access::Human).contains(&format!(" {flag}")));
    }
    for argv in [
        &["run", "--deny", "git push", "go"][..],
        &["run", "--read-only", "go"][..],
    ] {
        assert_eq!(denied(argv).map(|fail| fail.to_string()), None, "{argv:?}");
    }
}

#[test]
fn a_session_listing_takes_a_limit_of_at_least_one() {
    let limited = Command::Session(SessionArgs::Ls {
        all: false,
        running: false,
        archived: false,
        unreadable: false,
        json: false,
        limit: Some(3),
    });
    for argv in [
        &["session", "ls", "--limit", "3"][..],
        &["session", "ls", "--limit=3"],
        &["session", "--limit", "3"],
        &["session", "--limit=3"],
    ] {
        assert_eq!(parse_args(argv).unwrap(), limited, "{argv:?}");
    }
    for argv in [
        &["session", "ls", "--limit", "0"][..],
        &["session", "ls", "--limit=-1"],
        &["session", "ls", "--limit", "few"],
        &["session", "ls", "--limit"],
        &["session", "--limit", "1", "--limit", "2"],
    ] {
        let error = parse_args(argv).expect_err(&format!("{argv:?} is refused"));
        assert!(error.problem.contains("--limit"), "{argv:?}: {error}");
        assert!(!error.hint.is_empty(), "{argv:?}");
    }
}

#[test]
fn mcp_add_json_takes_the_json_last_and_a_name_before_it() {
    let added = |name: Option<&str>, json: &str, scope| {
        Command::Mcp(McpArgs::AddJson {
            name: name.map(str::to_owned),
            json: json.to_owned(),
            scope,
        })
    };
    assert_eq!(
        parse_args(&["mcp", "add-json", "{}"]).unwrap(),
        added(None, "{}", ConfigScope::User)
    );
    assert_eq!(
        parse_args(&["mcp", "add-json", "github", "-", "--scope", "project"]).unwrap(),
        added(Some("github"), "-", ConfigScope::Project)
    );
    // An unquoted object reaches the program as several words.
    let split = parse_args(&["mcp", "add-json", "a", "{", "}"]).unwrap_err();
    assert!(split.hint.contains("quote the JSON"), "{split}");
}

#[test]
fn resolved_is_for_reading_config_and_not_for_changing_it() {
    let list = |json| {
        config(ConfigArgs::List {
            json,
            resolved: true,
        })
    };
    assert_eq!(parse_args(&["config", "--resolved"]).unwrap(), list(false));
    assert_eq!(
        parse_args(&["config", "ls", "--json", "--resolved"]).unwrap(),
        list(true)
    );
    let get = config(ConfigArgs::Get {
        key: "model".to_owned(),
        resolved: true,
    });
    for argv in [
        ["config", "get", "--resolved", "model"],
        ["config", "get", "model", "--resolved"],
    ] {
        assert_eq!(parse_args(&argv).unwrap(), get, "{argv:?}");
    }
    assert!(parse_args(&["config", "unset", "model", "--resolved"]).is_err());
}

/// `servo session` alone is the list on a terminal and what `ls` prints anywhere else.
#[test]
fn a_bare_session_is_a_list_to_look_at_or_to_print() {
    let read = |args: &[&str], browse| {
        let args = args.iter().map(std::ffi::OsString::from);
        let mut invocation = parse_invocation(args).expect("it parses");
        invocation.browses(browse);
        invocation.command
    };
    let list = Command::Tui(Box::new(TerminalArgs {
        sessions: true,
        ..TerminalArgs::default()
    }));
    let printed = parse_args(&["session", "ls"]).unwrap();
    assert_eq!(read(&["session"], true), list);
    assert_eq!(read(&["session"], false), printed);
    assert_eq!(read(&["--cwd", "/work", "session"], true), list);
    for args in [&["session", "ls"][..], &["session", "--all"]] {
        assert_eq!(read(args, true), parse_args(args).unwrap(), "{args:?}");
    }
    for args in [&["-s"][..], &["--sessions"], &["-s", "--cwd", "/work"]] {
        assert_eq!(read(args, false), list, "{args:?}");
    }
}

#[test]
fn the_list_of_sessions_takes_no_other_option_and_no_command() {
    for args in [
        &["-s", "-m", "a/model"][..],
        &["-r", "-s"],
        &["-s", "--simple"],
        &["-s", "-p", "fix it"],
        &["--name", "docs", "--sessions"],
    ] {
        let error = parse_args(args).unwrap_err();
        assert!(
            error.problem.contains("only --cwd goes with it"),
            "{args:?}: {}",
            error.problem
        );
    }
    let error = parse_args(&["-s", "run", "fix it"]).unwrap_err();
    assert!(
        error.problem.contains("no command can follow it"),
        "{}",
        error.problem
    );
}

#[test]
fn storage_reads_its_options_and_refuses_what_does_not_fit_together() {
    let trim = |args: StorageTrimArgs| Command::Storage(StorageArgs::Trim(args));
    let parsed = |line: &str| {
        parse_invocation(line.split_whitespace().map(OsString::from))
            .map(|invocation| invocation.command)
            .map_err(|fail| fail.message())
    };
    assert_eq!(
        parsed("storage --json"),
        Ok(Command::Storage(StorageArgs::Show { json: true }))
    );
    assert_eq!(parsed("storage trim"), Ok(trim(StorageTrimArgs::default())));
    assert_eq!(
        parsed("storage trim --yes --dry-run --older-than 14 outputs jobs outputs"),
        Ok(trim(StorageTrimArgs {
            dry_run: true,
            yes: true,
            older_than: Some(14),
            session: None,
            kinds: vec!["outputs".to_owned(), "jobs".to_owned()],
        }))
    );
    assert_eq!(
        parsed("session keep 01MAN5 --off"),
        Ok(Command::Session(SessionArgs::Keep {
            id: "01MAN5".to_owned(),
            off: true,
        }))
    );
    for (line, problem) in [
        ("storage rm", "storage rm is not a sub-command"),
        ("storage trim --older-than soon", "not a number of days"),
        ("storage trim --session a --older-than 1", "together"),
        ("storage trim --force", "--force"),
        ("session keep", "takes a session id"),
        ("session keep a b", "b"),
    ] {
        let refused = parsed(line).expect_err(line);
        assert!(refused.contains(problem), "{line}: {refused}");
    }
}

#[test]
fn import_reads_its_tool_and_its_options() {
    let parsed = |line: &str| {
        parse_invocation(line.split_whitespace().map(OsString::from))
            .map(|invocation| invocation.command)
            .map_err(|fail| fail.message())
    };
    let args = |only: Option<&str>, dry_run, yes| {
        let only = only.map(str::to_owned);
        Ok(Command::Import(ImportArgs { only, dry_run, yes }))
    };
    assert_eq!(parsed("import"), args(None, false, false));
    assert_eq!(
        parsed("import codex --dry-run"),
        args(Some("codex"), true, false)
    );
    assert_eq!(parsed("import -y pi"), args(Some("pi"), false, true));
    for (line, problem) in [
        ("import vim", "does not know vim"),
        ("import codex pi", "pi"),
        ("import --yes --dry-run", "together"),
        ("import --json", "--json"),
    ] {
        let refused = parsed(line).expect_err(line);
        assert!(refused.contains(problem), "{line}: {refused}");
    }
}

#[test]
fn update_and_uninstall_read_their_options() {
    let parsed = |line: &str| {
        parse_invocation(line.split_whitespace().map(OsString::from))
            .map(|invocation| invocation.command)
            .map_err(|fail| fail.message())
    };
    for version in ["0.21.0-rc.1", "v0.21.0-rc.1"] {
        assert_eq!(
            parsed(&format!("update --version {version} --yes --json")),
            Ok(Command::Update(UpdateArgs {
                check: false,
                version: Version::parse("0.21.0-rc.1"),
                yes: true,
                json: true,
            }))
        );
    }
    assert_eq!(
        parsed("uninstall --data --dry-run --yes"),
        Ok(Command::Uninstall(UninstallArgs {
            data: true,
            dry_run: true,
            yes: true,
        }))
    );
    for (line, problem) in [
        ("update --version newest", "not a version"),
        ("update --version ../0.20.0", "not a version"),
        ("update --check --version 0.20.0", "together"),
        ("update 0.20.0", "0.20.0"),
        ("uninstall --force", "--force"),
    ] {
        let refused = parsed(line).expect_err(line);
        assert!(refused.contains(problem), "{line}: {refused}");
    }
}

#[test]
fn sessions_are_archived_and_brought_back_by_their_ids() {
    for (verb, archived) in [("archive", true), ("unarchive", false)] {
        assert_eq!(
            parse_args(&["session", verb, "01MAN5", "01MAN6"]).unwrap(),
            Command::Session(SessionArgs::Archive {
                ids: vec!["01MAN5".to_owned(), "01MAN6".to_owned()],
                archived,
            })
        );
        for none in [&["session", verb][..], &["session", verb, "a", ""]] {
            let refused = parse_args(none).expect_err("no id");
            assert!(refused.problem.contains(verb), "{}", refused.problem);
        }
    }
    for args in [
        &["session", "ls", "--archived"][..],
        &["session", "--archived"],
    ] {
        let parsed = parse_args(args).unwrap();
        assert!(matches!(
            parsed,
            Command::Session(SessionArgs::Ls { archived: true, .. })
        ));
    }
}

#[test]
fn the_unreadable_sessions_are_asked_for_on_their_own() {
    for args in [
        &["session", "ls", "--unreadable"][..],
        &["session", "--unreadable"],
        &["session", "ls", "--all", "--unreadable"],
    ] {
        assert!(matches!(
            parse_args(args).unwrap(),
            Command::Session(SessionArgs::Ls {
                unreadable: true,
                ..
            })
        ));
    }
    for other in ["--running", "--archived"] {
        let refused = parse_args(&["session", "ls", "--unreadable", other]).expect_err("both");
        assert!(refused.problem.contains(other), "{}", refused.problem);
    }
}

#[test]
fn sessions_are_deleted_by_their_ids() {
    for verb in ["rm", "remove", "delete"] {
        for (line, yes) in [
            (&["session", verb, "01MAN5", "01MAN6"][..], false),
            (&["session", verb, "--yes", "01MAN5", "01MAN6"], true),
        ] {
            let ids = vec!["01MAN5".to_owned(), "01MAN6".to_owned()];
            let rm = Command::Session(SessionArgs::Rm { ids, yes });
            assert_eq!(parse_args(line).unwrap(), rm);
        }
    }
    for none in [&["session", "rm"][..], &["session", "rm", "a", ""]] {
        let refused = parse_args(none).expect_err("no id");
        assert!(refused.problem.contains("ids of sessions"));
    }
}

#[test]
fn an_export_names_one_session_and_at_most_one_file() {
    let export = |id: &str, out: Option<&str>, json, thinking| {
        Command::Session(SessionArgs::Export(ExportArgs {
            id: id.to_owned(),
            out: out.map(PathBuf::from),
            json,
            thinking,
        }))
    };
    assert_eq!(
        parse_args(&["session", "export", "01MAN5"]).unwrap(),
        export("01MAN5", None, false, false)
    );
    let every = "session export --json --out a.jsonl 01MAN5 --thinking";
    assert_eq!(
        parse_args(&every.split(' ').collect::<Vec<_>>()).unwrap(),
        export("01MAN5", Some("a.jsonl"), true, true)
    );
    for refused in [
        &[][..],
        &[""],
        &["a", "b"],
        &["a", "--out", ""],
        &["a", "--out", "b", "--out", "c"],
    ] {
        let line = [&["session", "export"], refused].concat();
        parse_args(&line).expect_err("it is refused");
    }
}

#[test]
fn a_run_starts_a_workflow_in_place_of_a_task() {
    let argv = [
        "run",
        "--workflow",
        "fix",
        "--input",
        "a=b c",
        "--input",
        "a=d",
        "-q",
    ];
    let run = run_of(&argv);
    assert_eq!(run.workflow.as_deref(), Some("fix"));
    assert_eq!(run.inputs, ["a=b c", "a=d"]);
    assert_eq!(run.task, Task::Missing);
    let raw = argv.iter().map(OsString::from);
    let refused = Access::AgentBash.denied(&parse_invocation(raw).unwrap());
    let refused = refused.expect("refused").to_string();
    assert!(refused.contains("--workflow is not available"), "{refused}");

    for (more, why) in [
        (&["go"][..], "cannot be used with a task"),
        (&["-r"], "cannot be used with --resume"),
        (&["-A", "judge"], "cannot be used with --agent"),
        (&["-i", "a.png"], "cannot be used with --attach"),
        (&["-F", "mail"], "cannot be used with --from"),
        (&["-d"], "cannot be used with --detach"),
        (&["-R"], "cannot be used with --read-only"),
        (&["--workflow", "more"], "starts one workflow"),
        (&["--input"], "takes an input"),
        (&["--input", ""], "takes an input"),
    ] {
        let fail = parse_args(&[&["run", "--workflow", "fix"], more].concat()).unwrap_err();
        assert!(fail.to_string().contains(why), "{more:?}: {fail:?}");
    }
    let fail = parse_args(&["run", "go", "--input", "a=b"]).unwrap_err();
    assert!(fail.to_string().contains("is for a workflow"), "{fail:?}");
}

#[test]
fn on_opens_a_session_of_the_machine_that_is_named() {
    for argv in [
        &["--on", "mini", "-r"][..],
        &["--on=mini", "-r", "01ABC"][..],
        &["-r", "the login", "--on", "mini"][..],
        &["--on", "mini", "--cwd", "~/code/app"][..],
        &["--cwd=code/app", "-P", "auto", "--on", "mini"][..],
        &["--cwd", "app", "--on", "mini", "-r"][..],
        &["--on", "mini"][..],
        &["--sessions", "--on", "mini"][..],
    ] {
        assert_eq!(terminal_of(argv).on.as_deref(), Some("mini"), "{argv:?}");
    }
    let there = invoke(&["--on", "me@mini.local", "--cwd", "app"]).unwrap();
    assert_eq!(there.cwd, None, "it is no folder of this machine");
    let Command::Tui(args) = there.command else {
        panic!("it opens the terminal")
    };
    assert_eq!(args.folder, Some(PathBuf::from("app")));
    assert_eq!(terminal_of(&["-r"]).on, None);
    assert!(terminal_of(&["--on", "mini"]).lists_there());
    assert!(terminal_of(&["--on", "mini", "-s"]).lists_there());
    assert!(!terminal_of(&["--on", "mini", "-r"]).lists_there());
    assert!(!terminal_of(&["-s"]).lists_there());
}

#[test]
fn on_takes_one_name_that_is_no_option_of_ssh() {
    for argv in [
        &["--on"][..],
        &["--on=", "-r"][..],
        &["--on", "-r"][..],
        &["--on=-oProxyCommand=evil", "-r"][..],
        &["--on", "mini evil", "-r"][..],
        &["--on", "mini\nevil", "-r"][..],
    ] {
        let error = invoke(argv).unwrap_err();
        assert_eq!(
            error.problem, "--on takes the name of a machine",
            "{argv:?}"
        );
    }
    assert!(invoke(&["--on", "mini", "--on", "maxi", "-r"]).is_err());
}

#[test]
fn the_sessions_of_another_machine_are_printed_for_a_person() {
    let there = invoke(&[
        "session",
        "ls",
        "--on",
        "mini",
        "-j",
        "--running",
        "-l",
        "3",
    ])
    .unwrap();
    let asked = SessionArgs::LsThere {
        machine: "mini".to_owned(),
        running: true,
        archived: false,
        json: true,
        limit: Some(3),
    };
    assert_eq!(there.command, Command::Session(asked));
    assert!(invoke(&["session", "--on", "mini"]).is_ok());
    let error = invoke(&["session", "ls", "--on", "mini", "--unreadable"]).unwrap_err();
    assert_eq!(error.problem, "--unreadable cannot be used with --on");
    let refused = Access::AgentBash.denied(&there).expect("refused");
    assert!(refused.to_string().contains("--on is not available"));
    assert!(!help(HelpTopic::SessionLs, Access::AgentBash).contains("--on"));
}

#[test]
fn on_says_what_it_cannot_do() {
    for (argv, said) in [
        (
            &["--on", "mini", "-m", "a/b"][..],
            "--on mini needs a session or a folder",
        ),
        (
            &["--on", "mini", "--cwd", "app", "-r", "01ABC"][..],
            "--cwd cannot be used with a session you name",
        ),
        (
            &["--on", "mini", "-r", "01ABC", "--fork"][..],
            "--fork cannot be used with --on",
        ),
        (
            &["--on", "mini", "--simple", "-r"][..],
            "--simple cannot be used with --on",
        ),
        (
            &["--on", "mini", "--plugin", "deploys", "-r"][..],
            "--plugin cannot be used with --on",
        ),
        (
            &["--on", "mini", "--cwd", "app", "--sessions"][..],
            "--sessions opens the list of sessions, and only --cwd goes with it",
        ),
    ] {
        assert_eq!(invoke(argv).unwrap_err().problem, said, "{argv:?}");
    }
    assert!(invoke(&["--on", "mini", "run", "x"]).is_err());
    assert!(invoke(&["--on", "mini", "session", "ls"]).is_err());
}

#[test]
fn every_path_of_a_command_is_found_from_the_folder_of_the_caller() {
    let here = std::env::current_dir().expect("a working directory");
    let resolved = |line: &[&str]| {
        let line = line.iter().map(std::ffi::OsString::from);
        let mut command = parse_invocation(line).expect("parses").command;
        super::paths_from_here(&mut command).expect("resolves");
        format!("{command:?}")
    };
    for line in [
        &["session", "export", "01ABC", "--out", "notes.md"][..],
        &["plugin", "add", "./notes.md"],
        &["workflow", "check", "./notes.md"],
    ] {
        let found = here.join("notes.md").display().to_string();
        assert!(resolved(line).contains(&found), "{line:?}");
    }
    assert!(!resolved(&["plugin", "add", "owner/repo"]).contains(&here.display().to_string()));
}

/// What a bash call is refused, its help does not offer.
#[test]
fn the_agents_page_of_run_names_no_option_that_it_is_refused() {
    let page = help(HelpTopic::Run, Access::AgentBash);
    for flag in [
        "--worktree",
        "--fork",
        "--detach",
        "--workflow",
        "--input",
        "--simple",
        "--plugin",
        "--trust",
        "--allow",
    ] {
        assert!(!page.contains(flag), "{flag}");
    }
}

#[test]
fn an_address_at_the_end_of_a_problem_is_not_taken_for_its_hint() {
    let fail = Fail::read(
        "error sending request for url (https://host/v1)",
        "check the key",
    );
    assert_eq!(
        fail.problem(),
        "error sending request for url (https://host/v1)"
    );
    assert_eq!(fail.hint(), "check the key");
}

#[test]
fn a_failure_keeps_its_two_lines_across_the_sdk() {
    let fail = Fail::of(&Fail::new("no key (here)", "set one").into_error(), "other");
    assert_eq!((fail.problem(), fail.hint()), ("no key (here)", "set one"));

    let address = "error sending request for url (https://host/v1 again)";
    let fail = Fail::of(&Error::Connect(address.to_owned()), "check the address");
    assert_eq!(
        (fail.problem(), fail.hint()),
        (address, "check the address")
    );
}
