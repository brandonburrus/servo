//! What a verb takes after its name: the column of the verb table that shell
//! completions read. The tests in [`crate::completions`] hold it to the parsers
//! and to the help pages, so a flag that only one of them has is a failure there.

/// What a word or a flag's value names, which decides what completes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    /// Words of the person's own, which nothing completes.
    Text,
    File,
    Dir,
    /// One of these words.
    OneOf(&'static [&'static str]),
    /// A stored session's id.
    Session,
    /// The id of one that is archived.
    Archived,
    /// A model the config names.
    Model,
    /// A provider the config names.
    Provider,
    /// A provider Servo has a preset for.
    Preset,
    /// A reasoning level the model takes.
    Effort,
    /// An agent definition.
    Agent,
    Skill,
    Workflow,
    /// A memory of the project here, or for every project.
    Memory,
    McpServer,
    /// A plugin that can be turned off.
    Plugin,
    /// An Agent Plugin that is installed.
    Package,
    /// A worktree Servo made.
    Worktree,
    /// One of the owner's automations.
    Automation,
    /// The name of a stored secret.
    Secret,
    /// A key the user config file sets.
    ConfigKey,
    /// The root of a trusted project.
    Project,
    /// A page of the manual.
    Page,
    /// The words that name a command.
    Command,
}

/// How a flag takes its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Given {
    /// It takes none.
    Never,
    /// Attached with `=`, or left out.
    Attached(Value),
    /// Attached, or the next word when that is not a flag, or left out.
    Optional(Value),
    /// Attached, or the next word whatever it is.
    Always(Value),
}

/// One flag, under every spelling that means it.
#[derive(Debug)]
pub(crate) struct Flag {
    /// With their dashes, the one to offer first.
    pub(crate) names: &'static [&'static str],
    pub(crate) value: Given,
}

/// Everything a verb takes, `--help` aside, which every one does.
#[derive(Debug)]
pub(crate) struct Takes {
    /// The words that are not flags, in order. What follows the last is [`Value::Text`].
    pub(crate) words: &'static [Value],
    pub(crate) flags: &'static [Flag],
}

/// Nothing but `--help`.
pub(crate) const NO_WORDS: Takes = takes(&[], &[]);
/// A listing with `--json`.
pub(crate) const ONLY_JSON: Takes = takes(&[], &[JSON]);

/// The listing of sessions.
pub(crate) const LISTS_SESSIONS: Takes = takes(
    &[],
    &[
        switch(&["--all", "-a"]),
        switch(&["--running"]),
        switch(&["--archived"]),
        switch(&["--unreadable"]),
        always(&["--on"], Value::Text),
        JSON,
        always(&["--limit", "-l"], Value::Text),
    ],
);

pub(crate) const JSON: Flag = switch(&["--json", "-j"]);
pub(crate) const HELP: Flag = switch(&["--help", "-h"]);
pub(crate) const CWD: Flag = always(&["--cwd"], Value::Dir);
pub(crate) const MODEL: Flag = always(&["--model", "-m"], Value::Model);
pub(crate) const EFFORT: Flag = always(&["--effort", "-e", "--thinking"], Value::Effort);
pub(crate) const RESUME: Flag = Flag {
    names: &["--resume", "-r"],
    value: Given::Optional(Value::Session),
};
pub(crate) const SESSIONS: Flag = switch(&["--sessions", "-s"]);
pub(crate) const WORKTREE: Flag = Flag {
    names: &["--worktree", "-w"],
    value: Given::Attached(Value::Text),
};
pub(crate) const NO_WORKTREE: Flag = switch(&["--no-worktree", "-W"]);
pub(crate) const BASE: Flag = always(&["--base", "-b"], Value::Text);
pub(crate) const FORK: Flag = switch(&["--fork", "-f"]);
pub(crate) const AGENT: Flag = always(&["--agent", "-A"], Value::Agent);
pub(crate) const ATTACH: Flag = always(&["--attach", "-i"], Value::File);
pub(crate) const NAME: Flag = always(&["--name", "-n"], Value::Text);
pub(crate) const FROM: Flag = always(&["--from", "-F"], Value::Text);
pub(crate) const READ_ONLY: Flag = switch(&["--read-only", "-R"]);
pub(crate) const SIMPLE: Flag = switch(&["--simple", "-S"]);
pub(crate) const PLUGIN: Flag = always(&["--plugin"], Value::File);
pub(crate) const PERMISSIONS: Flag = always(&["--permissions", "-P"], PERMISSION_MODE);
pub(crate) const PROMPT: Flag = always(&["--prompt", "-p"], Value::Text);
pub(crate) const SCOPE: Flag = always(&["--scope", "-s"], Value::OneOf(&["user", "project"]));
pub(crate) const APIS: Value = Value::OneOf(&[
    "chat_completions",
    "messages",
    "responses",
    "generate_content",
    "interactions",
    "systemone",
]);
/// The tools of [`servo_agent_plugin_sdk::IMPORT_TOOLS`].
pub(crate) const IMPORT_FROM: Value =
    Value::OneOf(&["claude", "codex", "cursor", "copilot", "opencode", "pi"]);
pub(crate) const PERMISSION_MODE: Value = Value::OneOf(&["all", "auto", "manual"]);

pub(crate) const fn takes(words: &'static [Value], flags: &'static [Flag]) -> Takes {
    Takes { words, flags }
}

pub(crate) const fn switch(names: &'static [&'static str]) -> Flag {
    Flag {
        names,
        value: Given::Never,
    }
}

pub(crate) const fn always(names: &'static [&'static str], value: Value) -> Flag {
    Flag {
        names,
        value: Given::Always(value),
    }
}
