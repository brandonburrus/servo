use servo_agent_plugin_sdk::{Contributions, PriceTable};

use super::*;

fn registered(settings: serde_json::Value) -> Result<Contributions> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    let mut registry = Registry::new(ID);
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &PluginConfig::new(map)))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

#[test]
fn the_manifest_names_the_commands_entry() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "commands");
    assert!(Manifest::is_valid_id(&manifest.id));
    assert!(!manifest.description.is_empty());
}

/// They are for the session, so none is registered for the surface it is typed in.
#[test]
fn it_adds_the_sessions_slash_commands_and_nothing_else() {
    let contributions = registered(serde_json::json!({})).expect("registers");

    let slash: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(
        slash,
        [
            "fork",
            "rename",
            "model",
            "inspect",
            "effort",
            "provider",
            "import",
            "plugin",
            "permissions",
            "sandbox",
            "storage",
            "config",
            "reload",
            "update",
        ]
    );
    for registered in contributions.slash_commands() {
        let entry = registered.item();
        assert_eq!(
            entry.is_for_surface(),
            matches!(entry.name(), "import" | "model" | "provider" | "update"),
            "/{}",
            entry.name()
        );
        assert!(!entry.yields(), "/{}", entry.name());
        assert_eq!(entry.kind(), None, "/{}", entry.name());
    }
    assert!(contributions.hooks().is_empty());
    assert!(contributions.commands().is_empty());
    assert!(contributions.context_policies().is_empty());
}

#[test]
fn a_setting_it_never_asked_for_stops_it_registering() {
    for bad in [
        serde_json::json!({"typo": true}),
        serde_json::json!({"model": "a/b"}),
    ] {
        assert!(registered(bad.clone()).is_err(), "{bad}");
    }
}

/// The other spelling of a listing is where `/help <name>` explains the command, not
/// only accepted: a spelling nobody can find is a hidden one.
#[test]
fn each_command_that_lists_names_list_in_its_details() {
    let commands = builtins(PriceTable::default());
    for name in ["plugin", "permissions", "config"] {
        let command = testing::named(&commands, name).expect("a command");
        assert!(
            command.details().contains("`list`"),
            "/{name}: {}",
            command.details()
        );
    }
}

/// `/help` shows both for each command: the summary on one row of its table, and the
/// details on a page of their own.
#[test]
fn every_command_says_what_help_shows_of_it() {
    for command in builtins(PriceTable::default()) {
        let name = command.name();
        assert!(!command.summary().is_empty(), "/{name}");
        assert!(!command.summary().contains('\n'), "/{name}");
        assert!(!command.details().is_empty(), "/{name}");
    }
}

/// Every form `/help` lists and answers for, with its other spellings and what it takes.
/// The terminal's tests read stand-ins for these commands, so only this one sees a form
/// go missing from the real ones.
#[test]
fn help_reads_every_form_with_its_spellings_and_arguments() {
    let mut read = Vec::new();
    for command in builtins(PriceTable::default()) {
        let name = command.name();
        read.push((
            name.to_owned(),
            command.aliases().join(" "),
            command.usage().to_owned(),
        ));
        for form in command.subcommands() {
            read.push((
                format!("{name} {}", form.name),
                form.aliases.join(" "),
                form.usage,
            ));
        }
    }
    let read: Vec<(&str, &str, &str)> = read
        .iter()
        .map(|(form, spellings, takes)| (&**form, &**spellings, &**takes))
        .collect();
    assert_eq!(
        read,
        [
            (
                "fork",
                "",
                "[turn] [--here] [--files turn|now] | take [session] [--undo]"
            ),
            ("rename", "", "[name]"),
            ("model", "", "[provider/model]"),
            ("inspect", "", ""),
            ("effort", "thinking", "[level]"),
            ("provider", "", "[add | rm | test]"),
            ("provider add", "", ""),
            ("provider rm", "", "<name>"),
            ("provider test", "", "<name>"),
            ("import", "", "[tool]"),
            ("plugin", "", "[command]"),
            ("plugin ls", "list", ""),
            ("plugin add", "", "<source> [name]"),
            ("plugin update", "", "[name]"),
            ("plugin rm", "", "<name>"),
            ("plugin enable", "", "<name>"),
            ("plugin disable", "", "<name>"),
            ("permissions", "", "[command]"),
            ("permissions ls", "list", ""),
            ("permissions all", "", ""),
            ("permissions auto", "", ""),
            ("permissions manual", "", ""),
            (
                "permissions forget",
                "rm remove delete",
                "<glob> | <port> | --all"
            ),
            ("sandbox", "", ""),
            ("storage", "", "[sessions | trim]"),
            ("storage sessions", "", ""),
            ("storage trim", "", "[--older-than <days>] [<kind>...]"),
            ("config", "", "[command]"),
            ("config ls", "list", ""),
            ("config get", "", "<key>"),
            ("config set", "", "<key> <value>"),
            ("config unset", "", "<key>"),
            ("reload", "", ""),
            ("update", "", "[auto [on | off]]"),
            ("update auto", "", "[on | off]"),
        ]
    );
}
