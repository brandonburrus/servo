//! The key tree a config file must fit into.
//!
//! This build reads a strict subset of the keys the spec defines: a key it does
//! not read is an error rather than a silent no-op, so a typo or a mistaken belief
//! about a setting shows up at startup instead of as puzzling behavior later.
//!
//! The walk produces paths like `providers.openai.base_url` because that is what a
//! person needs to see to fix the file.

use serde_json::Value;
use servo_agent_plugin_sdk::ConfigApply;

use super::error::ConfigError;
use ConfigApply::{NextSession, Reload, Restart};
use Default::{Json, None as Unset, Required, Text};
use Scope::{NarrowOnly, Project, TrustGated, UserOnly};

pub use json::config_json_schema;

/// The top-level core domains, as [`ROOTS`] lists them. Anything else at the root
/// is a plugin/built-in entry keyed by plugin id, except the documented legacy
/// roots, which get their own hints before plugin lookup.
pub(crate) const CORE_ROOTS: &[&str] = &names::<{ ROOTS.len() }>(ROOTS);

const fn names<const N: usize>(entries: &[Entry]) -> [&'static str; N] {
    let mut names = [""; N];
    let mut index = 0;
    while index < N {
        names[index] = entries[index].name;
        index += 1;
    }
    names
}

/// Removed or renamed roots that get their relocation hint instead of a plugin
/// lookup.
const LEGACY_ROOTS: &[&str] = &["prompt", "log", "reasoning", "keybinds", "executor"];

/// Replaced wrapper forms that get a relocation hint in every config layer.
const WRAPPER_ROOTS: &[&str] = &["plugin", "plugins"];

/// Whether a top-level key belongs to core config (current or legacy) rather
/// than a plugin id.
///
/// The documented shared roots are `tui` and `sandbox`, which their plugins may
/// claim while core keeps the settings each owns.
pub(crate) fn is_reserved_root(key: &str) -> bool {
    CORE_ROOTS.contains(&key) || LEGACY_ROOTS.contains(&key) || WRAPPER_ROOTS.contains(&key)
}

/// One key of the tree: its name, the shape of its value, what a project file may
/// do with it, when a change to it reaches a running `servo`, and what the
/// reference says about it. A new key has to state all of them.
pub(super) struct Entry {
    pub(super) name: &'static str,
    pub(super) node: Node,
    pub(super) scope: Scope,
    pub(super) applies: ConfigApply,
    pub(super) doc: Doc,
}

/// What the configuration reference says about a key.
pub(super) struct Doc {
    pub(super) default: Default,
    pub(super) text: &'static str,
}

/// What a key is when no layer sets it.
pub(super) enum Default {
    /// A value that, written in a config, loads the same as leaving the key out.
    /// A test holds each one to that.
    Json(&'static str),
    /// A default no one value states, such as one that depends on the platform.
    Text(&'static str),
    /// The key must be there when its block is.
    Required,
    /// Unset.
    None,
}

const fn entry(
    name: &'static str,
    scope: Scope,
    applies: ConfigApply,
    doc: Doc,
    node: Node,
) -> Entry {
    Entry {
        name,
        node,
        scope,
        applies,
        doc,
    }
}

const fn doc(default: Default, text: &'static str) -> Doc {
    Doc { default, text }
}

/// What a project file may do with a key. User config may set every key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// Refused, trusted or not, along with everything under it.
    UserOnly,
    /// Taken as written; inside a block, each field decides for itself.
    Project,
    /// Taken only where it narrows the user's value. The rule for each such key
    /// is written in `narrow_project_bash`, `narrow_project_sandbox`, or
    /// `narrow_project_permissions`; declaring this alone enforces nothing.
    NarrowOnly,
    /// Taken once the project is trusted. `files::strip_gated` knows how to drop
    /// one under a provider or a plugin root, not under another core root.
    TrustGated,
}

/// The allowed shape of one key's value.
///
/// Static and recursive so the whole tree is one `const`, and the error message
/// can list the keys an object does accept.
pub(super) enum Node {
    /// A JSON string.
    String,
    /// A JSON string that is one of these. It is walked as any string is: the
    /// extractor owns the check and the message.
    OneOf(&'static [&'static str]),
    /// A JSON number that is a non-negative integer.
    Integer,
    /// A JSON number that is finite and not negative, whole or not.
    Number,
    /// A JSON boolean.
    Bool,
    /// An array of non-negative whole numbers.
    Integers,
    /// An array of strings.
    Strings,
    /// An array of strings, each one of these. It is walked as any array of strings
    /// is: the extractor owns the check and the message.
    StringsOf(&'static [&'static str]),
    /// Any JSON value. The extractor owns the check, for a key whose valid forms
    /// (a string or an object, a number of either sign, a token with a hint of its
    /// own) the walk cannot say. The form is stated for the config's JSON Schema.
    Any(Form),
    /// An object with exactly these keys.
    Object(&'static [Entry]),
    /// One of these strings, or a time such as `10m`. The extractor owns the check, as it
    /// does for `OneOf`.
    OneOfOrTime(&'static [&'static str]),
    /// One of these strings, or an object with exactly these keys. The extractor
    /// owns the check of the string, as it does for `OneOf`.
    OneOfOrObject(&'static [&'static str], &'static [Entry]),
    /// An object with any keys; these ones, when present, must match.
    OpenObject(&'static [Entry]),
    /// An object whose every value must match the inner node, and shares the
    /// scope and timing of the entry that holds the map.
    Map(&'static Node),
}

/// What a [`Node::Any`] key takes.
#[derive(Clone, Copy)]
pub(super) enum Form {
    /// One of these strings.
    Token(&'static [&'static str]),
    /// A whole number of either sign.
    SignedInteger,
    /// `"text"`, `"json_object"`, or a `json_schema` object.
    ResponseFormat,
    /// A number of columns, or `"full"`.
    Width,
    /// The name of a theme, or an object with one for each page.
    Theme,
    /// A list of templates and programs.
    RowEntries,
    /// A text, a secret, or a variable of the environment, for a program of a package.
    Grant,
}

/// The `reasoning.echo` tokens, held to the extractor's by a test.
const ECHOES: &[&str] = &[
    "reasoning_content",
    "reasoning",
    "reasoning_details",
    "none",
];

/// What `tui.notifications.on` can name.
pub(super) const NOTIFIED_OF: &[&str] = &["needs_you", "error", "finished"];

/// The `caching.mode` tokens, held to [`CacheMode`](super::CacheMode) by a test.
const CACHE_MODES: &[&str] = &["prefix", "markers", "none"];

/// The `request_params` tokens, held to [`RequestParam`](super::RequestParam) by a test.
const REQUEST_PARAMS: &[&str] = &[
    "tool_choice",
    "parallel_tool_calls",
    "response_format",
    "strict_tools",
    "max_completion_tokens",
    "seed",
];

/// What a provider or one of its models charges, in USD per million tokens.
const PRICING: Node = Node::Object(&[
    entry(
        "input_per_mtok",
        UserOnly,
        Reload,
        doc(Required, "USD per million input tokens."),
        Node::Number,
    ),
    entry(
        "output_per_mtok",
        UserOnly,
        Reload,
        doc(Required, "USD per million output tokens."),
        Node::Number,
    ),
]);

/// Whether to cache a prefix, and what a cache read and write cost in USD per
/// million tokens.
const CACHING: Node = Node::Object(&[
    entry(
        "mode",
        UserOnly,
        Reload,
        doc(
            Text("`markers` for the `messages` API, else `prefix`"),
            "How the endpoint's prompt cache is fed.",
        ),
        Node::OneOf(CACHE_MODES),
    ),
    entry(
        "ttl",
        UserOnly,
        Reload,
        doc(
            Text("`5m`"),
            "How long the `messages` API keeps a cache entry: `5m` or `1h`.",
        ),
        Node::String,
    ),
    entry(
        "read_per_mtok",
        UserOnly,
        Reload,
        doc(Unset, "USD per million tokens read from the cache."),
        Node::Number,
    ),
    entry(
        "write_per_mtok",
        UserOnly,
        Reload,
        doc(Unset, "USD per million tokens written to the cache."),
        Node::Number,
    ),
]);

/// The `capabilities` block, which a provider and a model each take.
const CAPABILITIES: Node = Node::Object(&[
    entry(
        "reasoning",
        UserOnly,
        Reload,
        doc(Unset, "How reasoning is asked for and returned."),
        // `echo` is Any, so a boolean or a misspelled token gets the extractor's
        // hint naming the four echo shapes rather than only "a string".
        Node::Object(&[
            entry(
                "efforts",
                UserOnly,
                Reload,
                doc(Unset, "The reasoning levels accepted."),
                Node::Strings,
            ),
            entry(
                "echo",
                UserOnly,
                Reload,
                doc(Unset, "How reasoning is sent back to the endpoint."),
                Node::Any(Form::Token(ECHOES)),
            ),
        ]),
    ),
    entry(
        "parts",
        UserOnly,
        Reload,
        doc(Unset, "The kinds of input accepted."),
        Node::StringsOf(&super::Part::TOKENS),
    ),
    entry(
        "system_role",
        UserOnly,
        Reload,
        doc(Unset, "The role the system prompt is sent under."),
        Node::OneOf(&["system", "developer"]),
    ),
    entry(
        "request_params",
        UserOnly,
        Reload,
        doc(Unset, "The request knobs accepted."),
        Node::StringsOf(REQUEST_PARAMS),
    ),
]);

/// The typed request knobs a model profile sends. Only a model has them.
const REQUEST: Node = Node::Object(&[
    entry(
        "tool_choice",
        UserOnly,
        Reload,
        doc(
            Unset,
            "Whether the model may, must, or must not call a tool.",
        ),
        Node::OneOf(&super::ToolChoice::TOKENS),
    ),
    entry(
        "parallel_tool_calls",
        UserOnly,
        Reload,
        doc(Unset, "Whether one response may call several tools."),
        Node::Bool,
    ),
    entry(
        "response_format",
        UserOnly,
        Reload,
        doc(Unset, "The shape the answer takes."),
        Node::Any(Form::ResponseFormat),
    ),
    entry(
        "strict_tools",
        UserOnly,
        Reload,
        doc(Unset, "Whether tool arguments must match the tool schema."),
        Node::Bool,
    ),
    entry(
        "max_completion_tokens",
        UserOnly,
        Reload,
        doc(Unset, "The most tokens one response may produce."),
        Node::Integer,
    ),
    entry(
        "seed",
        UserOnly,
        Reload,
        doc(Unset, "The sampling seed."),
        Node::Any(Form::SignedInteger),
    ),
]);

const MODEL_PROFILE: Node = Node::Object(&[
    entry(
        "capabilities",
        UserOnly,
        Reload,
        doc(Unset, "What this model accepts, over the provider's."),
        CAPABILITIES,
    ),
    entry(
        "request",
        UserOnly,
        Reload,
        doc(Unset, "Request knobs sent with every call to this model."),
        REQUEST,
    ),
    entry(
        "default_reasoning_effort",
        UserOnly,
        Reload,
        doc(
            Unset,
            "The reasoning level asked for unless a session picks one.",
        ),
        Node::String,
    ),
    entry(
        "display_name",
        UserOnly,
        Reload,
        doc(
            Text("The model's own name, when Servo knows it, else its ID"),
            "What Servo calls the model where a person reads it, such as the status line.",
        ),
        Node::String,
    ),
    entry(
        "backup",
        UserOnly,
        Reload,
        doc(
            Text("`model.backup`"),
            "Models to go on with, in order, when this one's provider is down or limits the \
             rate. An empty list means none.",
        ),
        Node::Strings,
    ),
    entry(
        "context_window",
        UserOnly,
        Reload,
        doc(Unset, "The model's context window in tokens."),
        Node::Integer,
    ),
    entry(
        "pricing",
        UserOnly,
        Reload,
        doc(Unset, "What this model charges, over the provider's."),
        PRICING,
    ),
    entry(
        "caching",
        UserOnly,
        Reload,
        doc(
            Unset,
            "This model's cache mode and rates, over the provider's.",
        ),
        CACHING,
    ),
    entry(
        "flag_above",
        UserOnly,
        Reload,
        doc(
            Text("`0.22` for Jev and `0.2` for any other decision model"),
            "For a decision model that reviews commands: the probability from which its \
             answer counts as a risk, above 0 and at most 0.5. An answer that excuses \
             something counts from one minus it.",
        ),
        Node::Number,
    ),
]);

const PROVIDER: Node = Node::Object(&[
    entry(
        "preset",
        UserOnly,
        Reload,
        doc(
            Text(
                "The built-in provider at `base_url`, when `api` is unset too and Servo has \
                 one there",
            ),
            "The built-in provider this entry takes its API, address, and caching from. \
             Any key beside it wins. `servo provider add` lists the names.",
        ),
        Node::String,
    ),
    entry(
        "display_name",
        UserOnly,
        Reload,
        doc(
            Text("The provider's own name, when Servo knows it"),
            "What Servo calls the provider where a person reads it. Commands, flags, and this \
             file keep its name here.",
        ),
        Node::String,
    ),
    entry(
        "api",
        UserOnly,
        Reload,
        doc(
            Text("What the built-in provider prefers, else `chat_completions`"),
            "The encoder that speaks this endpoint's dialect.",
        ),
        Node::String,
    ),
    entry(
        "api_by_model",
        UserOnly,
        Reload,
        doc(
            Json("{}"),
            "The API of the models a pattern matches, over `api`. `*` is any run of \
             characters, `/` included, and the pattern with the most other characters wins.",
        ),
        Node::Map(&Node::String),
    ),
    entry(
        "base_url",
        UserOnly,
        Reload,
        doc(
            Text("The built-in provider's, when `preset` names one"),
            "The endpoint root, including its API prefix.",
        ),
        Node::String,
    ),
    entry(
        "base_url_by_api",
        UserOnly,
        Reload,
        doc(
            Json("{}"),
            "The endpoint root of one API, for a provider that serves each at its own.",
        ),
        Node::Map(&Node::String),
    ),
    entry(
        "api_key_env",
        UserOnly,
        Reload,
        doc(Unset, "The environment variable holding the key."),
        Node::String,
    ),
    entry(
        "api_key_secret",
        UserOnly,
        Reload,
        doc(
            Text(
                "`provider/<name>` when `api_key_env` is unset too, and no key for a \
                 built-in provider on this machine or the `api` of a harness plugin",
            ),
            "The secret name holding the key.",
        ),
        Node::String,
    ),
    entry(
        "extra_body",
        TrustGated,
        Reload,
        doc(Json("{}"), "Merged into every request body."),
        Node::OpenObject(&[]),
    ),
    entry(
        "headers",
        UserOnly,
        Reload,
        doc(Json("{}"), "Extra headers on every request."),
        Node::Map(&Node::String),
    ),
    entry(
        "pricing",
        UserOnly,
        Reload,
        doc(Unset, "What every model of this provider charges."),
        PRICING,
    ),
    entry(
        "capabilities",
        UserOnly,
        Reload,
        doc(Unset, "What this provider's models accept."),
        CAPABILITIES,
    ),
    entry(
        "caching",
        UserOnly,
        Reload,
        doc(Unset, "The cache mode and rates of this endpoint."),
        CACHING,
    ),
    entry(
        "models",
        Project,
        Reload,
        doc(Unset, "Per-model profiles keyed by model id."),
        Node::Map(&MODEL_PROFILE),
    ),
]);

/// Top-level plugin/built-in entry: host-reserved keys are typed here, the rest
/// of the block belongs to the plugin and waits for trust.
static PLUGIN: Entry = entry(
    "<id>",
    TrustGated,
    Reload,
    doc(Unset, "The block of the plugin with this id."),
    Node::OpenObject(&[
        entry(
            "disabled",
            UserOnly,
            Reload,
            doc(Json("false"), "Turns the plugin off."),
            Node::Bool,
        ),
        entry(
            "hook_timeout_s",
            UserOnly,
            Reload,
            doc(
                Text("`5`, unless the plugin declares its own"),
                "Seconds a hook may run before it is disabled for the session.",
            ),
            Node::Integer,
        ),
    ]),
);

/// The keys of a line: three lists, or the program that prints all of it.
const fn row_line(left: &'static str, right: &'static str) -> [Entry; 8] {
    [
        entry(
            "left",
            Project,
            Reload,
            doc(
                Json(left),
                "Templates at the left edge, such as `\"{model}\"`, or programs.",
            ),
            Node::Any(Form::RowEntries),
        ),
        entry(
            "center",
            Project,
            Reload,
            doc(Json("[]"), "Templates in the middle, or programs."),
            Node::Any(Form::RowEntries),
        ),
        entry(
            "right",
            Project,
            Reload,
            doc(Json(right), "Templates at the right edge, or programs."),
            Node::Any(Form::RowEntries),
        ),
        entry(
            "command",
            UserOnly,
            Reload,
            doc(
                Unset,
                "The absolute path of a program that prints the whole line, in place of the \
                 three lists.",
            ),
            Node::String,
        ),
        entry(
            "args",
            UserOnly,
            Reload,
            doc(Unset, "The arguments of that program."),
            Node::Strings,
        ),
        entry(
            "refresh_s",
            UserOnly,
            Reload,
            doc(
                Unset,
                "The fewest seconds between two runs, 1 to 3600. 5 when left out.",
            ),
            Node::Integer,
        ),
        entry(
            "every_s",
            UserOnly,
            Reload,
            doc(
                Unset,
                "Run it again after this many seconds though nothing it reads has changed, 1 to \
                 3600.",
            ),
            Node::Integer,
        ),
        entry(
            "timeout_s",
            UserOnly,
            Reload,
            doc(
                Unset,
                "The seconds after which a run is stopped, 1 to 30. 2 when left out.",
            ),
            Node::Integer,
        ),
    ]
}

const APP: Node = Node::Object(&[
    entry(
        "bash_verbosity",
        UserOnly,
        Reload,
        doc(
            Json(r#""command""#),
            "How much of a command block is shown by default: what the command is for, the \
             command too, or also what it printed.",
        ),
        Node::OneOf(&["description", "command", "output"]),
    ),
    entry(
        "transcript_verbosity",
        UserOnly,
        Reload,
        doc(
            Json(r#""condensed""#),
            "`condensed` folds finished work next to each other into one line; `full` shows \
             each thought and command.",
        ),
        Node::OneOf(&["full", "condensed"]),
    ),
]);

const BROWSER: Node = Node::Object(&[entry(
    "sites",
    NarrowOnly,
    Reload,
    doc(
        Unset,
        "Sites that the model may open in the browser of the Mac app without asking, and sites \
         that it may never open, such as `{\"*.example.com\": \"allow\", \"ads.example\": \
         \"deny\"}`. A project file may only deny.",
    ),
    Node::Map(&Node::OneOf(&["allow", "deny"])),
)]);

const TUI: Node = Node::Object(&[
    entry(
        "bash_verbosity",
        Project,
        NextSession,
        doc(
            Json(r#""command""#),
            "How much of a command block is shown by default. A failed command shows its \
             output at every level. `servo run --bash-verbosity LEVEL` overrides it for \
             one run.",
        ),
        Node::OneOf(&["description", "command", "output"]),
    ),
    entry(
        "transcript_verbosity",
        Project,
        NextSession,
        doc(
            Json(r#""condensed""#),
            "How the interactive transcript groups work. In `condensed`, contiguous pure \
             thoughts, working or succeeded commands, loaded skills, MCP tool calls, and \
             the agents that were started or completed fold into one summary row, keeping \
             the current action visible until the next arrives; \
             `full` draws every block normally. Prose, notes, failures, and user turns \
             always stay visible.",
        ),
        Node::OneOf(&["full", "condensed"]),
    ),
    entry(
        "submit_while_running",
        UserOnly,
        NextSession,
        doc(
            Json(r#""steer""#),
            "What `Enter` does with a line typed while a turn runs: `steer` delivers it \
             to the running turn, which reads it at its next step; `queue` holds it for \
             the next turn. `Ctrl+Enter` (or `Alt+Enter`) does the other one. Read when a \
             session opens.",
        ),
        Node::OneOf(&["steer", "queue"]),
    ),
    entry(
        "editing_mode",
        UserOnly,
        NextSession,
        doc(
            Json(r#""default""#),
            "How keys edit the line in the prompt field. `vim` gives it an INSERT and a \
             NORMAL mode, where plain characters are commands. Read when a session opens.",
        ),
        Node::OneOf(&["default", "vim"]),
    ),
    entry(
        "diff_tint",
        UserOnly,
        NextSession,
        doc(
            Json("true"),
            "Whether `/diff` fills added and removed lines with a color. It does only where \
             the terminal has full color. Read when a session opens.",
        ),
        Node::Bool,
    ),
    entry(
        "start",
        UserOnly,
        NextSession,
        doc(
            Json(r#""new""#),
            "What `servo` with nothing after it opens: `new` starts a session, and `sessions` \
             shows the list of sessions, where `Ctrl+N` starts one. It opens a new session \
             when an option or a prompt comes with it.",
        ),
        Node::OneOf(&["new", "sessions"]),
    ),
    entry(
        "thinking_verbosity",
        Project,
        Reload,
        doc(
            Json(r#""line""#),
            "How much of a thought shows while the model has it. `line` keeps to one row and \
             shows the start of the thought's newest line; `block` shows the thought as it \
             arrives, in at most half the height of the terminal.",
        ),
        Node::OneOf(&["line", "block"]),
    ),
    entry(
        "max_width",
        UserOnly,
        Reload,
        doc(
            Json("120"),
            "The most columns the conversation takes, 60 or more. In a wider terminal it sits \
             in the middle. `\"full\"` takes the whole width. A screen that a command opens, \
             such as `/diff`, always takes the whole width.",
        ),
        Node::Any(Form::Width),
    ),
    entry(
        "tips",
        UserOnly,
        Reload,
        doc(
            Json("true"),
            "Whether a new session shows a tip above the prompt until the first message.",
        ),
        Node::Bool,
    ),
    entry(
        "motion",
        UserOnly,
        Reload,
        doc(
            Json("true"),
            "Whether the terminal fades new text in and old news out, and keeps a short step \
             on screen long enough to read. A terminal without 24-bit color never fades.",
        ),
        Node::Bool,
    ),
    entry(
        "tab_status",
        UserOnly,
        Reload,
        doc(
            Json("true"),
            "Whether the terminal's tab shows the session's name and whether Servo works (`●`), \
             needs you (`?`) or is done (`✓`), with the terminal's own progress bar where it has \
             one.",
        ),
        Node::Bool,
    ),
    entry(
        "spelling",
        UserOnly,
        Reload,
        doc(
            Json("true"),
            "Whether misspelled English words in a message are underlined while you write it. \
             The check runs on your computer, and leaves out what looks like code.",
        ),
        Node::Bool,
    ),
    entry(
        "prompt_lights",
        UserOnly,
        Reload,
        doc(
            Json(r#""monotone""#),
            "The two lights that go around the border of the prompt. `monotone` gives them a \
             trail of their own color while Servo works, `rainbow` one of many colors, and \
             `none` leaves the border plain. They need 24-bit color.",
        ),
        Node::OneOf(&["none", "monotone", "rainbow"]),
    ),
    entry(
        "logo",
        UserOnly,
        Reload,
        doc(
            Json(r#""moving""#),
            "What a new session shows behind the empty conversation until the first message. \
             `moving` is the Servo mark, swaying and turning. `still` is the mark in one pose. \
             `off` is nothing.",
        ),
        Node::OneOf(&["moving", "still", "off"]),
    ),
    entry(
        "key_names",
        UserOnly,
        Reload,
        doc(
            Json(r#""auto""#),
            "How the terminal names the keys it teaches, in `/keybinds` and under the prompt. \
             `symbols` draws Ctrl and Option as `⌃` and `⌥`, as in `⌃O`, and writes a key held \
             with Shift in words. `words` writes `Ctrl+O`. `auto` is `symbols` on a Mac and `words` \
             elsewhere.",
        ),
        Node::OneOf(&["auto", "symbols", "words"]),
    ),
    entry(
        "max_completions",
        UserOnly,
        Reload,
        doc(
            Json("8"),
            "The most options the list over the prompt shows at once while you type a command, \
             a skill, or a file, up to 32. The rest scroll. `0` turns the list off.",
        ),
        Node::Integer,
    ),
    entry(
        "components",
        Project,
        Reload,
        doc(
            Unset,
            "What the title line and the status line show. A project may arrange values, and \
             only user config may name a program.",
        ),
        Node::Object(&[
            entry(
                "titleline",
                Project,
                Reload,
                doc(Unset, "The first row of the terminal."),
                Node::Object(&row_line(
                    r#"["{cwd} {branch}"]"#,
                    r#"["{context.percent} context", "{cost}"]"#,
                )),
            ),
            entry(
                "statusline",
                Project,
                Reload,
                doc(Unset, "The last row of the terminal."),
                Node::Object(&row_line(
                    r#"["{vim}", "{model}", "{effort}"]"#,
                    r#"["{hints}"]"#,
                )),
            ),
        ]),
    ),
    entry(
        "notifications",
        UserOnly,
        NextSession,
        doc(
            Unset,
            "How you are told that a session wants you while you look elsewhere.",
        ),
        Node::Object(&[
            entry(
                "method",
                UserOnly,
                NextSession,
                doc(
                    Json(r#""auto""#),
                    "How the terminal tells you while it is not in front. `auto` shows a \
                     notification in Ghostty, kitty, WezTerm, and iTerm2, and rings the bell \
                     in any other; `bell` always rings the bell; `off` does nothing.",
                ),
                Node::OneOf(&["auto", "bell", "off"]),
            ),
            entry(
                "on",
                UserOnly,
                NextSession,
                doc(
                    Json(r#"["needs_you", "error", "finished"]"#),
                    "What you are told of: that something waits for your answer, that a turn \
                     failed or was stopped, or that the work is done.",
                ),
                Node::StringsOf(NOTIFIED_OF),
            ),
            entry(
                "min_work_s",
                UserOnly,
                NextSession,
                doc(
                    Json("30"),
                    "Seconds the work has to take for `finished` to tell you. Work in which \
                     an agent ran always does.",
                ),
                Node::Integer,
            ),
            entry(
                "detached",
                UserOnly,
                NextSession,
                doc(
                    Json(r#""system""#),
                    "What tells you that a session that no terminal shows needs you, stopped \
                     with an error, or finished. `system` shows a notification of the \
                     system, with `osascript` on macOS and `notify-send` on Linux; `off` \
                     shows none.",
                ),
                Node::OneOf(&["system", "off"]),
            ),
        ]),
    ),
    entry(
        "disabled",
        UserOnly,
        NextSession,
        doc(
            Json("false"),
            "Turns off the `tui` plugin. Host-owned key stripped before the plugin reads \
             its settings.",
        ),
        Node::Bool,
    ),
    entry(
        "hook_timeout_s",
        UserOnly,
        Reload,
        doc(
            Json("5"),
            "Seconds a hook may run before it is disabled for the session.",
        ),
        Node::Integer,
    ),
]);

const MODEL: Node = Node::Object(&[
    entry(
        "default",
        Project,
        NextSession,
        doc(Required, "The session's primary work."),
        Node::String,
    ),
    entry(
        "summarizer",
        Project,
        Reload,
        doc(Text("the default model"), "Summarization calls."),
        Node::String,
    ),
    entry(
        "decision",
        Project,
        Reload,
        doc(
            Text("the default model"),
            "Lightweight decision calls. It takes a decision model too, which is one asked \
             over the `systemone` API.",
        ),
        Node::String,
    ),
    entry(
        "permissions",
        UserOnly,
        Reload,
        doc(
            Text(
                "your own `model.decision`, then the small model of your default model's \
                 provider, then your default model",
            ),
            "The model that reviews commands when `permissions.mode` is `auto`. It takes a \
             decision model too. What a project file sets for the other roles is not used \
             for this.",
        ),
        Node::String,
    ),
    entry(
        "backup",
        UserOnly,
        Reload,
        doc(
            Unset,
            "Models to go on with, in order, when the provider of the one in use is down or \
             limits the rate. A model's own `backup` list is used instead of this one.",
        ),
        Node::Strings,
    ),
    entry(
        "backup_switch",
        UserOnly,
        Reload,
        doc(
            Json(r#""auto""#),
            "`auto` goes on with a backup model by itself. `ask` asks you first, and does not \
             switch when nobody can answer.",
        ),
        Node::OneOf(&["auto", "ask"]),
    ),
]);

const BUDGETS: Node = Node::Object(&[entry(
    "system_prompt_warn_limit",
    Project,
    Reload,
    doc(
        Json("10000"),
        "Estimated-token threshold for a soft warning naming the top prompt contributors. \
         `0` is rejected. The session still starts and the prompt is not trimmed.",
    ),
    Node::Integer,
)]);

const SANDBOX: Node = Node::Object(&[
    entry(
        "disabled",
        UserOnly,
        Reload,
        doc(
            Json("false"),
            "Turns off the `sandbox` plugin. Host-owned key stripped before the plugin \
             reads its settings.",
        ),
        Node::Bool,
    ),
    entry(
        "hook_timeout_s",
        UserOnly,
        Reload,
        doc(
            Json("5"),
            "Seconds a hook may run before it is disabled for the session.",
        ),
        Node::Integer,
    ),
    entry(
        "mode",
        NarrowOnly,
        Reload,
        doc(
            Text(
                r#"`"macos"` on macOS, `"linux"` on Linux where bubblewrap runs, `"none"` elsewhere"#,
            ),
            "Executor id registered by an enabled plugin factory. `none` runs commands \
             unconfined. `macos` runs them under `sandbox-exec` with a generated Seatbelt \
             profile; it is available only on macOS when `/usr/bin/sandbox-exec` exists. \
             `linux` runs them under bubblewrap; it is available only on Linux where \
             bubblewrap is installed and can start. \
             An unknown or unavailable id is validated after plugins load and is an error \
             naming the key and registered executors.",
        ),
        Node::String,
    ),
    entry(
        "read_deny",
        NarrowOnly,
        Reload,
        doc(
            Text("credential and history paths (below)"),
            "Paths the confined executor denies reads to. Each entry is `~`, `~/...`, or \
             an absolute path, non-empty and without control characters or `..`. Setting \
             it replaces the defaults. Protected paths (`~/.ssh`, `~/.gnupg`, keychains, \
             the user config file, and Servo state) stay protected whatever this list \
             holds.",
        ),
        Node::Strings,
    ),
    entry(
        "env_allow",
        NarrowOnly,
        Reload,
        doc(
            Text("standard shell/toolchain list (below)"),
            "Environment variables a `bash` command may inherit. Each entry is a variable \
             name or a prefix ending in `*`; the name is non-empty ASCII letters, digits, \
             or `_`. Setting it replaces the defaults. Servo's own variables are set after \
             this filter and cannot be removed by it.",
        ),
        Node::Strings,
    ),
    entry(
        "network",
        Project,
        Reload,
        doc(Unset, "What the network is to a command."),
        Node::Object(&[
            entry(
                "mode",
                NarrowOnly,
                Reload,
                doc(
                    Json(r#""open""#),
                    "How much outbound network commands may use. When it is not set and \
                     `network.allow` or `network.deny` has a rule, it is `\"allowlist\"`. \
                     `\"deny\"` is an accepted \
                     alias for `\"off\"`. `\"open\"` cannot be combined with a non-empty \
                     `network.deny`.",
                ),
                Node::OneOf(&["off", "allowlist", "open", "deny"]),
            ),
            entry(
                "allow",
                NarrowOnly,
                Reload,
                doc(
                    Json("[]"),
                    "Destinations reachable in `allowlist` mode. Each rule is `host`, \
                     `host:port`, or `[ipv6]:port`; a leading `*.` matches strict \
                     subdomains. Port `0` is rejected.",
                ),
                Node::Strings,
            ),
            entry(
                "deny",
                NarrowOnly,
                Reload,
                doc(
                    Json("[]"),
                    "Destinations always denied. Deny wins over allow. Non-empty rules \
                     require a mode that can enforce them; `open` is a configuration \
                     error.",
                ),
                Node::Strings,
            ),
            entry(
                "listen",
                UserOnly,
                Reload,
                doc(
                    Json("[]"),
                    "Ports on this computer that a job may listen on without asking. Each is \
                     a whole number from 1 to 65535; ports under 1024 and Servo's own port \
                     stay refused when a job asks. User configuration only.",
                ),
                Node::Integers,
            ),
            entry(
                "connect",
                UserOnly,
                Reload,
                doc(
                    Json("[]"),
                    "Ports on this computer that commands may connect to. Each is a whole \
                     number from 1 to 65535; Servo's own port stays refused when it is listed. \
                     User configuration only.",
                ),
                Node::Integers,
            ),
        ]),
    ),
]);

const BASH: Node = Node::Object(&[
    entry(
        "default_timeout_s",
        NarrowOnly,
        Reload,
        doc(
            Json("120"),
            "Seconds a command gets when the model names no timeout. It then goes on as a background \
             job, or is killed when the `jobs` plugin is off.",
        ),
        Node::Integer,
    ),
    entry(
        "max_timeout_s",
        NarrowOnly,
        Reload,
        doc(
            Json("3600"),
            "Ceiling every requested timeout is clamped to.",
        ),
        Node::Integer,
    ),
    entry(
        "inline_output_bytes",
        NarrowOnly,
        Reload,
        doc(Json("16384"), "Bytes of command output returned inline."),
        Node::Integer,
    ),
    entry(
        "inline_output_lines",
        NarrowOnly,
        Reload,
        doc(Json("400"), "Lines of command output returned inline."),
        Node::Integer,
    ),
    entry(
        "max_output_bytes",
        NarrowOnly,
        Reload,
        doc(
            Json("67108864"),
            "Most bytes a spilled `outputs/bash-<n>.txt` may save; must be positive.",
        ),
        Node::Integer,
    ),
    entry(
        "env_strip",
        UserOnly,
        Reload,
        doc(
            Json("[]"),
            "Variables removed from every command's environment.",
        ),
        Node::Strings,
    ),
]);

const TELEMETRY: Node = Node::Object(&[entry(
    "otlp",
    UserOnly,
    Restart,
    doc(Unset, "OTLP trace export. Absent, tracing is off."),
    Node::Object(&[
        entry(
            "endpoint",
            UserOnly,
            Restart,
            doc(
                Required,
                "Absolute `http://` or `https://` collector URL, required when `otlp` is \
                 present. Userinfo is rejected. For gRPC, an authority or root path with \
                 no query or fragment. For HTTP, the full traces URL, used verbatim; Servo \
                 never appends `/v1/traces`. Redirects are not followed.",
            ),
            Node::String,
        ),
        entry(
            "protocol",
            UserOnly,
            Restart,
            doc(
                Text("inferred from the endpoint"),
                "When omitted, a path ending in `/v1/traces` selects `http`; every other \
                 endpoint defaults to `grpc`.",
            ),
            Node::OneOf(&["grpc", "http"]),
        ),
        entry(
            "include_content",
            UserOnly,
            NextSession,
            doc(
                Json("false"),
                "Allow interaction content in span attributes. Credentials are never \
                 exported, even when true.",
            ),
            Node::Bool,
        ),
    ]),
)]);

const LOGGING: Node = Node::Object(&[
    entry(
        "level",
        UserOnly,
        NextSession,
        doc(
            Json(r#""info""#),
            "Minimum level written locally. `SERVO_LOG_LEVEL` overrides it.",
        ),
        Node::OneOf(&["error", "warn", "info", "debug", "trace", "off"]),
    ),
    entry(
        "include_content",
        UserOnly,
        NextSession,
        doc(
            Json("false"),
            "Write interaction content locally. Credentials are never written. \
             Independent of `telemetry.otlp.include_content`.",
        ),
        Node::Bool,
    ),
]);

const UPDATE: Node = Node::Object(&[
    entry(
        "check",
        UserOnly,
        Restart,
        doc(
            Json("true"),
            "Look for a newer Servo when a terminal starts, at most once a day, and say so in \
             one line. It is one request to GitHub, which sends nothing about you or your \
             version. A Servo built from source never looks.",
        ),
        Node::Bool,
    ),
    entry(
        "auto",
        UserOnly,
        Restart,
        doc(
            Json("false"),
            "Install the newer Servo that the daily look finds, also when `check` is off. Only \
             a Servo that came from a release can replace itself.",
        ),
        Node::Bool,
    ),
]);

const AUTO_UPDATE: Entry = entry(
    "auto_update",
    UserOnly,
    Reload,
    doc(
        Json("false"),
        "Looks for updates once a day when a terminal starts, and installs those that change \
         nothing about what runs outside the sandbox. The others wait for you.",
    ),
    Node::Bool,
);
const MIN_AGE_DAYS: Entry = entry(
    "min_age_days",
    UserOnly,
    Reload,
    doc(
        Json("7"),
        "How many days Servo has to have known a version before an update takes it, from 0 to \
         365. `servo plugin update --latest` does not wait.",
    ),
    Node::Integer,
);

const PACKAGES: Node = Node::Object(&[
    AUTO_UPDATE,
    MIN_AGE_DAYS,
    entry(
        "overrides",
        UserOnly,
        Reload,
        doc(Unset, "Settings of single Agent Plugins, by name."),
        Node::Map(&Node::Object(&[
            entry(
                "disabled",
                UserOnly,
                Reload,
                doc(
                    Json("false"),
                    "Turns the Agent Plugin off, and keeps it installed.",
                ),
                Node::Bool,
            ),
            entry(
                "auto_update",
                UserOnly,
                Reload,
                doc(
                    Unset,
                    "What counts for it instead of `packages.auto_update`.",
                ),
                Node::Bool,
            ),
            entry(
                "min_age_days",
                UserOnly,
                Reload,
                doc(
                    Unset,
                    "What counts for it instead of `packages.min_age_days`.",
                ),
                Node::Integer,
            ),
            entry(
                "env",
                UserOnly,
                Reload,
                doc(
                    Unset,
                    "Variables that its programs get besides the few that every program does. Each is \
                 text, `{ \"secret\": \"name\" }` for a stored secret, or `{ \"env\": \"NAME\" }` for \
                 a variable of the environment that Servo runs in.",
                ),
                Node::Map(&Node::Any(Form::Grant)),
            ),
        ])),
    ),
]);

/// What a storage pass does over the limit, held to
/// [`OverLimit`](super::OverLimit) by a test.
pub(super) const OVER_LIMIT: &[&str] = &["trim", "delete", "warn"];

const SESSION: Node = Node::Object(&[
    entry(
        "auto_title",
        Project,
        NextSession,
        doc(
            Json("true"),
            "Title a new session from its first message. The message is sent once to the \
             `summarizer` model role (the default model when none is set) for a title of a few \
             words, which a listing shows instead of the first line of the message. `false` \
             makes no request.",
        ),
        Node::Bool,
    ),
    entry(
        "storage",
        UserOnly,
        Restart,
        doc(
            Unset,
            "How much disk space stored sessions may take, and what Servo removes to stay \
             under it. Conversations stay unless `over_limit` is `delete`.",
        ),
        Node::Object(&[
            entry(
                "limit",
                UserOnly,
                Restart,
                doc(
                    Json(r#""16GiB""#),
                    "The most that all stored sessions may take together, or `none`. A size is a \
                     number with `KB`, `MB`, `GB`, or `TB` (powers of 1000) or `KiB`, `MiB`, \
                     `GiB`, or `TiB` (powers of 1024).",
                ),
                Node::String,
            ),
            entry(
                "session_limit",
                UserOnly,
                Restart,
                doc(
                    Json(r#""1GiB""#),
                    "The most that one session and its agents may take of what `trim` can \
                     name, also while the session is open, or `none`. Over it, the files \
                     of the oldest turns go first, then the oldest checkpoints, then the \
                     saved output and job logs of agents that have ended.",
                ),
                Node::String,
            ),
            entry(
                "over_limit",
                UserOnly,
                Restart,
                doc(
                    Json(r#""trim""#),
                    "`trim` removes what `trim` lists, first by age and then from the least \
                     recently used sessions until the total is under `limit`. `delete` does the same, \
                     and when that is not enough deletes whole sessions with their \
                     conversations, the least recently used first, but none that you keep or \
                     that holds unmerged or uncommitted work. `warn` removes \
                     none of it by itself, whatever its age, and says when the total is over.",
                ),
                Node::OneOf(OVER_LIMIT),
            ),
            entry(
                "trim",
                UserOnly,
                Restart,
                doc(
                    Json(r#"["checkpoints", "snapshots", "outputs", "jobs", "plan", "scratch"]"#),
                    "What may be removed from a stored session, in this order. `checkpoints` is \
                     what `/undo` goes back to, `snapshots` is the files of each turn for a fork \
                     that starts there, `outputs` is command output that was too long to \
                     show the model, `jobs` is the logs of background jobs, and `plan` and \
                     `scratch` are the files that the model keeps for a session. What is not \
                     listed is never removed by itself.",
                ),
                Node::Strings,
            ),
            entry(
                "trim_after_days",
                UserOnly,
                Restart,
                doc(
                    Json("30"),
                    "Remove what `trim` lists from every session unused for this many days, even \
                     under the limit. `0` turns this off.",
                ),
                Node::Integer,
            ),
        ]),
    ),
    entry(
        "on_disconnect",
        UserOnly,
        Reload,
        doc(
            Json(r#""detach""#),
            "What a session that runs in a process of its own does when its last terminal is \
             lost: its window is closed, its connection drops, or it is killed. `detach` goes \
             on without a terminal. `finish_turn` lets the turn that is running end, refuses \
             whatever it asks you, then stops the jobs and agents and ends the session. `stop` \
             ends it at once. The conversation is kept in every case.",
        ),
        Node::OneOf(&["detach", "finish_turn", "stop"]),
    ),
    entry(
        "on_ask_detached",
        UserOnly,
        Reload,
        doc(
            Json(r#""wait""#),
            "What becomes of a question for you while no terminal shows its session, which then \
             runs in a process of its own: permission to run a command, a rerun that the sandbox \
             refused, or what the model, one of its agents, or an MCP server asks. `wait` keeps \
             it open until you answer. `refuse` refuses it at once, and also one that is open \
             when the last terminal goes. A time in `s`, `m`, or `h`, such as `10m`, keeps it \
             open that long and then refuses it. It counts from when the last terminal went, or \
             from the question if that came later. A terminal that comes back stops it, and it \
             starts over when that one goes. The time a computer sleeps does not count, and it \
             does not run out while you preview the session in `/sessions`. The model is told \
             that nobody is there to answer, and goes on without it. A script that is connected \
             is no terminal.",
        ),
        Node::OneOfOrTime(&["wait", "refuse"]),
    ),
    entry(
        "output_instructions",
        UserOnly,
        Reload,
        doc(
            Unset,
            "What the system prompt tells the model last about how to write its replies, in \
             place of the default line, which asks for plain language in Markdown with Mermaid \
             diagrams. An empty string says nothing. Agents are told the same.",
        ),
        Node::String,
    ),
]);

const TRUST: Node = Node::Object(&[entry(
    "deny_behavior",
    UserOnly,
    Restart,
    doc(
        Json(r#""quit""#),
        "What bare `servo` does after you decline the startup trust question in the TUI \
         for an untrusted project workspace (a repository or a directory with project \
         config): exit without starting, or start with every layer of the untrusted \
         project's config skipped and a warning that names its keys. Headless runs \
         always refuse with the grant hint, and a child session inherits its parent \
         surface's policy.",
    ),
    Node::OneOf(&["quit", "no_config"]),
)]);

/// What a permission entry can say.
const VERDICTS: &[&str] = &["allow", "ask", "deny"];

const PERMISSIONS: Node = Node::Object(&[
    entry(
        "mode",
        NarrowOnly,
        Reload,
        doc(
            Json(r#""auto""#),
            "What happens to a command no entry decides. `all` runs it, `auto` \
             has a model review it, and `manual` asks you first. A project can choose \
             `manual`, and nothing else.",
        ),
        Node::OneOf(&["all", "auto", "manual"]),
    ),
    entry(
        "commands",
        NarrowOnly,
        Reload,
        doc(
            Json("{}"),
            "What happens to the commands a glob names: `allow`, `ask`, or `deny`. \
             `\"git push\": \"ask\"` covers `git push` and whatever follows it, and `*` \
             matches any characters. When several entries match, the strictest wins. A \
             project can add `ask` and `deny` entries, but not `allow`.",
        ),
        Node::Map(&Node::OneOf(VERDICTS)),
    ),
    entry(
        "files",
        NarrowOnly,
        Reload,
        doc(
            Json("{}"),
            "What happens to the files a glob names. `allow`, `ask`, or `deny` covers \
             writing them, and an object with `read`, `write`, or both says each. `*` \
             stays within one part of a path and `**` crosses them. A relative glob \
             starts at the root of the checkout, and `~/` at your home directory. When \
             several entries match, the strictest wins. A project can add `ask` and `deny` \
             entries, but not `allow`.",
        ),
        Node::Map(&Node::OneOfOrObject(
            VERDICTS,
            &[
                entry(
                    "read",
                    NarrowOnly,
                    Reload,
                    doc(Unset, "What happens when a command reads them."),
                    Node::OneOf(VERDICTS),
                ),
                entry(
                    "write",
                    NarrowOnly,
                    Reload,
                    doc(Unset, "What happens when a command writes them."),
                    Node::OneOf(VERDICTS),
                ),
            ],
        )),
    ),
    entry(
        "read_only_commands",
        NarrowOnly,
        Reload,
        doc(
            Json("true"),
            "Whether `auto` and `manual` run a short built-in list of commands that cannot change \
             anything, such as `ls` and `git status`, without asking. A project can turn it \
             off, but not back on.",
        ),
        Node::Bool,
    ),
    entry(
        "auto",
        Project,
        Reload,
        doc(Unset, "How commands are reviewed when `mode` is `auto`."),
        Node::Object(&[
            entry(
                "context",
                UserOnly,
                Reload,
                doc(
                    Json(r#""commands""#),
                    "What the reviewing model sees. `minimal` is the command, what you typed, \
                     and facts about the project. `commands` adds the earlier commands of the \
                     session, and `scripts` adds the text of a script the command runs.",
                ),
                Node::OneOf(&["minimal", "commands", "scripts"]),
            ),
            entry(
                "allow",
                UserOnly,
                Reload,
                doc(
                    Json("[]"),
                    "What is fine, in plain words, such as `Pushing to feature branches`. It is \
                     advice the reviewer interprets. At most 50 entries of 500 characters.",
                ),
                Node::Strings,
            ),
            entry(
                "flag",
                Project,
                Reload,
                doc(
                    Json("[]"),
                    "What to be careful about, in plain words. It wins over `allow`. A project \
                     can add entries. To stop a command whatever the reviewer says, use `deny` \
                     in `permissions.commands`. At most 50 entries of 500 characters.",
                ),
                Node::Strings,
            ),
        ]),
    ),
    entry(
        "approval",
        UserOnly,
        Reload,
        doc(
            Unset,
            "What a session with nobody to ask may approve by itself.",
        ),
        Node::Object(&[
            entry(
                "headless",
                UserOnly,
                Reload,
                doc(
                    Json(r#""never""#),
                    "How a request to [rerun a command the sandbox refused](/docs/use/sandbox/#approve-a-rerun-of-a-refused-command) \
                     is answered when there is nobody to ask: `servo run` and child sessions. \
                     `always` reruns once with a narrow grant only when it lies within \
                     `approval.roots` and `approval.hosts`; it never opens the network or runs \
                     unsandboxed. `servo run --approve` overrides the policy for one run and \
                     still uses these bounds.",
                ),
                Node::OneOf(&["never", "always"]),
            ),
            entry(
                "roots",
                UserOnly,
                Reload,
                doc(
                    Json("[]"),
                    "Folders a headless `always` narrow write grant must stay within. Empty \
                     covers nothing. Each entry is absolute and contains no `..`.",
                ),
                Node::Strings,
            ),
            entry(
                "hosts",
                UserOnly,
                Reload,
                doc(
                    Json("[]"),
                    "Destinations a headless `always` narrow network grant must be covered \
                     by. Empty covers nothing. Rules take the same `host`, `host:port`, and \
                     `[ipv6]:port` form as `sandbox.network`; `*.` patterns are not offered \
                     host grants. An open network is never granted.",
                ),
                Node::Strings,
            ),
        ]),
    ),
]);

/// Every core domain.
const ROOTS: &[Entry] = &[
    // What an editor reads to complete and check the file. Servo only takes it as
    // written, so naming a schema never asks a project for trust.
    entry(
        "$schema",
        Project,
        Reload,
        doc(Unset, "The JSON Schema an editor checks the file against."),
        Node::String,
    ),
    entry(
        "model",
        Project,
        NextSession,
        doc(Unset, "Which model each role uses."),
        MODEL,
    ),
    entry(
        "providers",
        Project,
        Reload,
        doc(Unset, "Endpoints keyed by provider name."),
        Node::Map(&PROVIDER),
    ),
    entry(
        "budgets",
        Project,
        Reload,
        doc(Unset, "Soft limits that warn."),
        BUDGETS,
    ),
    entry(
        "bash",
        Project,
        Reload,
        doc(Unset, "Limits for the `bash` tool."),
        BASH,
    ),
    entry(
        "sandbox",
        Project,
        Reload,
        doc(Unset, "How confined a command runs."),
        SANDBOX,
    ),
    entry(
        "tui",
        Project,
        NextSession,
        doc(Unset, "What the terminal surfaces show."),
        TUI,
    ),
    entry(
        "app",
        UserOnly,
        Reload,
        doc(Unset, "What the conversations of the Mac app show."),
        APP,
    ),
    entry(
        "browser",
        Project,
        Reload,
        doc(
            Unset,
            "What the model may open in the browser of the Mac app.",
        ),
        BROWSER,
    ),
    // Open by design: `experimental.rs` applies what this build takes of it.
    entry(
        "experimental",
        UserOnly,
        Restart,
        doc(
            Unset,
            "The same settings as the root of the file, and ones that are still experimental. \
             The root wins over them, and one that this version of Servo does not take is \
             ignored.",
        ),
        Node::OpenObject(&[]),
    ),
    entry(
        "telemetry",
        UserOnly,
        Restart,
        doc(Unset, "Operational trace export."),
        TELEMETRY,
    ),
    entry(
        "logging",
        UserOnly,
        NextSession,
        doc(Unset, "The local diagnostic log."),
        LOGGING,
    ),
    entry(
        "update",
        UserOnly,
        Restart,
        doc(Unset, "Looking for newer versions of Servo."),
        UPDATE,
    ),
    entry(
        "packages",
        UserOnly,
        Reload,
        doc(Unset, "Settings of the Agent Plugins that are installed."),
        PACKAGES,
    ),
    entry(
        "trust",
        UserOnly,
        Restart,
        doc(Unset, "Project-trust preferences."),
        TRUST,
    ),
    entry(
        "permissions",
        Project,
        Reload,
        doc(Unset, "Which commands and files need your permission."),
        PERMISSIONS,
    ),
    entry(
        "session",
        Project,
        NextSession,
        doc(Unset, "How a session behaves."),
        SESSION,
    ),
    entry(
        "session_messages",
        UserOnly,
        Reload,
        doc(
            Json(r#""on""#),
            "Whether the model of one session can reach your other sessions. `on` lets it ask \
             them, write to them, and wait for them. With `named` it writes only to a session that \
             you named with `&` in your latest message. With `off` a session has no `session` \
             command, and no other session can find, ask, or write to it.",
        ),
        Node::OneOf(&["on", "named", "off"]),
    ),
    entry(
        "session_message_limit",
        UserOnly,
        Reload,
        doc(
            Json("20"),
            "How many questions to one session, or messages between two, before you have to write \
             again, from 1 to 1,000.",
        ),
        Node::Integer,
    ),
    // The name of the theme to draw with; what it names is checked where it is read.
    entry(
        "theme",
        UserOnly,
        Restart,
        doc(
            Json(r#""auto""#),
            "The theme Servo draws with. `auto` is `dark` or `light`, whichever the terminal's \
             background is, and an object with `dark` and `light` names two themes of your own \
             for them.",
        ),
        Node::Any(Form::Theme),
    ),
];

/// The `mcp` plugin block, whose per-server keys that the tree names state
/// their own scope and timing. The plugin checks the values.
static MCP: Entry = entry(
    "mcp",
    TrustGated,
    Reload,
    doc(Unset, "The block of the MCP client plugin."),
    Node::OpenObject(&[
        entry(
            "disabled",
            UserOnly,
            Reload,
            doc(Json("false"), "Turns the plugin off."),
            Node::Bool,
        ),
        entry(
            "hook_timeout_s",
            UserOnly,
            Reload,
            doc(
                Json("5"),
                "Seconds a hook may run before it is disabled for the session.",
            ),
            Node::Integer,
        ),
        entry(
            "servers",
            TrustGated,
            Reload,
            doc(Unset, "The MCP servers, keyed by name."),
            Node::Map(&Node::OpenObject(&[entry(
                "timeout_s",
                TrustGated,
                Reload,
                doc(Unset, "Seconds a call to this server may take."),
                Node::Integer,
            )])),
        ),
    ]),
);

fn find<'a>(entries: &'a [Entry], name: &str) -> Option<&'a Entry> {
    entries.iter().find(|entry| entry.name == name)
}

/// The entry for a top-level key: a core domain, or else any plugin id. `None`
/// for a root core reserves but no longer reads.
fn root_entry(root: &str) -> Option<&'static Entry> {
    find(ROOTS, root).or_else(|| match root {
        "mcp" => Some(&MCP),
        _ => (!is_reserved_root(root)).then_some(&PLUGIN),
    })
}

/// The deepest entry `key` reaches: a segment the tree does not name stays with
/// the entry above it.
pub(super) fn deepest(key: &[String]) -> Option<&'static Entry> {
    let (root, rest) = key.split_first()?;
    let mut entry = root_entry(root)?;
    let mut node = &entry.node;
    for segment in rest {
        match node {
            Node::Object(fields) | Node::OneOfOrObject(_, fields) | Node::OpenObject(fields) => {
                match find(fields, segment) {
                    Some(field) => (entry, node) = (field, &field.node),
                    None => break,
                }
            }
            Node::Map(inner) => node = inner,
            _ => break,
        }
    }
    Some(entry)
}

/// The words that `key` can be set to, as the tree lists them.
pub(super) fn words(key: &[String]) -> &'static [&'static str] {
    match deepest(key).map(|entry| &entry.node) {
        Some(Node::OneOf(words) | Node::StringsOf(words)) => words,
        _ => &[],
    }
}

/// The names of the settings in the block at `key`.
#[cfg(test)]
pub(super) fn names_below(key: &[String]) -> Vec<&'static str> {
    match deepest(key).map(|entry| &entry.node) {
        Some(Node::Object(fields)) => fields.iter().map(|field| field.name).collect(),
        _ => Vec::new(),
    }
}

/// Where a key a person typed lands: in a core block, or in the block of the
/// plugin whose id is its first segment.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyOwner {
    /// A key core reads, under one of its own roots.
    Core,
    /// A key under a plugin/built-in entry; the id is the caller's to look up,
    /// and the plugin owns everything below `disabled` and `hook_timeout_s`.
    Plugin(String),
}

/// Whether `key` names a place in the config this build reads.
///
/// The walk follows the same tree [`check_layer`] does, so a key it accepts is a
/// key a file may set, and a misspelled one is refused with the keys that block
/// does accept.
pub fn locate(key: &[String]) -> Result<KeyOwner, ConfigError> {
    let Some((root, rest)) = key.split_first() else {
        return Err(ConfigError::global(
            "no key was named",
            "name a key such as model.default",
        ));
    };
    let Some(entry) = root_entry(root) else {
        return Err(not_a_key(key, &[]));
    };
    locate_in(&entry.node, rest, key, 1)?;
    Ok(if CORE_ROOTS.contains(&root.as_str()) {
        KeyOwner::Core
    } else {
        KeyOwner::Plugin(root.clone())
    })
}

/// Walk `rest` down from `node`; `depth` is how much of `key` is already walked.
fn locate_in(
    node: &Node,
    rest: &[String],
    key: &[String],
    depth: usize,
) -> Result<(), ConfigError> {
    let Some((segment, rest)) = rest.split_first() else {
        return Ok(());
    };
    let child = match node {
        Node::Object(fields) | Node::OneOfOrObject(_, fields) => match find(fields, segment) {
            Some(field) => &field.node,
            None => {
                let names: Vec<&str> = fields.iter().map(|field| field.name).collect();
                return Err(not_a_key(&key[..=depth], &names));
            }
        },
        Node::OpenObject(reserved) => match find(reserved, segment) {
            Some(field) => &field.node,
            None => return Ok(()),
        },
        Node::Map(inner) => inner,
        Node::Any(Form::Theme) if matches!(&**segment, "dark" | "light") => &Node::String,
        Node::String
        | Node::OneOf(_)
        | Node::OneOfOrTime(_)
        | Node::Integer
        | Node::Number
        | Node::Bool
        | Node::Integers
        | Node::Strings
        | Node::StringsOf(_)
        | Node::Any(_) => {
            return Err(not_a_key(&key[..=depth], &[]));
        }
    };
    locate_in(child, rest, key, depth + 1)
}

/// The refusal for a key this build does not read; `accepted` names the keys its
/// parent block does take, when it has a fixed set.
fn not_a_key(key: &[String], accepted: &[&str]) -> ConfigError {
    let shown = super::keys::display(key);
    let parent = super::keys::display(&key[..key.len() - 1]);
    let hint = match removed_hint(&key.join(".")) {
        Some(hint) => hint.to_owned(),
        None if accepted.is_empty() => {
            "check its spelling; a key this build does not read would silently do nothing"
                .to_owned()
        }
        None => format!(
            "use one of: {}",
            accepted
                .iter()
                .map(|name| join(&parent, name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    ConfigError::global(format!("{shown} is not a key this build reads"), hint)
}

/// Check one user layer against the shape this build reads.
///
/// Project layers are checked by [`scan_project`] so their trust-gated keys can
/// be separated from the keys a project may never set. This entry point folds a
/// gated key into a hard error for callers that have no trust context.
pub(super) fn check_layer(
    value: &Value,
    source: &std::path::Path,
    is_project: bool,
) -> Result<(), ConfigError> {
    if is_project {
        let gated = scan_project(value, source)?;
        if let Some(first) = gated.first() {
            let key = first.join(".");
            return Err(ConfigError::file(
                source,
                format!("sets {key}, which requires project trust"),
                format!(
                    "run servo trust grant in the project root to trust this project's config before it sets {key}"
                ),
            ));
        }
        return Ok(());
    }
    let root = value
        .as_object()
        .expect("files check the root object first");
    check_wrappers_and_model(root, source)?;
    for (key, value) in root {
        if is_project_plugin_root(key) {
            reject_subprocess_fields(key, value, source)?;
        }
    }
    walk_root(root, source, true)
}

/// Validate a project layer and return the key paths that need trust.
///
/// Security-owned keys and external plugin fields are rejected in every mode,
/// before any trust question. Everything a trusted project may set is validated
/// here too; only plugin/built-in entries wait for [`check_trusted_project`].
pub(super) fn scan_project(
    value: &Value,
    source: &std::path::Path,
) -> Result<Vec<Vec<String>>, ConfigError> {
    let root = value
        .as_object()
        .expect("files check the root object first");
    check_wrappers_and_model(root, source)?;
    let gated_core = check_project_security(root, source)?;

    for (key, value) in root {
        if is_project_plugin_root(key) {
            reject_subprocess_fields(key, value, source)?;
        }
    }

    let mut gated = Vec::new();
    for (key, value) in root {
        if !is_project_plugin_root(key) {
            continue;
        }
        match value.as_object() {
            Some(block) if !block.is_empty() => {
                for field in block.keys() {
                    gated.push(vec![key.clone(), field.clone()]);
                }
            }
            _ => gated.push(vec![key.clone()]),
        }
    }
    gated.extend(gated_core);

    walk_root(root, source, false)?;
    Ok(gated)
}

/// Validate the plugin/built-in entry shape once the project is trusted.
pub(super) fn check_trusted_project(
    value: &Value,
    source: &std::path::Path,
    gated: &[Vec<String>],
) -> Result<(), ConfigError> {
    let root = value
        .as_object()
        .expect("files check the root object first");
    for path in gated {
        let Some(id) = path.first() else {
            continue;
        };
        // Core roots, including provider `extra_body`, were shape-checked by
        // `scan_project`; only plugin/built-in blocks wait for trust.
        if id == "providers" {
            continue;
        }
        if let Some(block) = root.get(id) {
            walk(block, &PLUGIN.node, id, source)?;
        }
    }
    Ok(())
}

fn check_wrappers_and_model(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    // Legacy wrapper forms get a relocation hint in every layer, project
    // included; they are not a user-only security question.
    for &legacy in WRAPPER_ROOTS {
        if root.contains_key(legacy) {
            return Err(unknown_key("", legacy, &[], source));
        }
    }
    if let Some(model) = root.get("model")
        && !model.is_object()
    {
        return Err(ConfigError::file(
            source,
            "sets model to a value that is not an object",
            "write model as an object with a required model.default, for example \
             { \"default\": \"<provider>/<model-id>\" }",
        ));
    }
    Ok(())
}

/// Reject keys a project may never set, trusted or not, in document order, and
/// return the core key paths that need trust.
fn check_project_security(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
) -> Result<Vec<Vec<String>>, ConfigError> {
    let mut gated = Vec::new();
    for (key, value) in root {
        let mut path = vec![key.clone()];
        if let Some(entry) = find(ROOTS, key) {
            check_project_entry(entry, value, &mut path, source, &mut gated)?;
        } else if is_project_plugin_root(key) {
            // `scan_project` gates the block; only its host-owned fields are
            // refused here.
            check_project_fields(&PLUGIN.node, value, &mut path, source, &mut gated)?;
        }
    }
    Ok(gated)
}

fn check_project_entry(
    entry: &Entry,
    value: &Value,
    path: &mut Vec<String>,
    source: &std::path::Path,
    gated: &mut Vec<Vec<String>>,
) -> Result<(), ConfigError> {
    match entry.scope {
        Scope::UserOnly => Err(user_only_error(source, &refused_key(path, value))),
        Scope::TrustGated => {
            gated.push(path.clone());
            Ok(())
        }
        Scope::Project | Scope::NarrowOnly => {
            check_project_fields(&entry.node, value, path, source, gated)
        }
    }
}

fn check_project_fields(
    node: &Node,
    value: &Value,
    path: &mut Vec<String>,
    source: &std::path::Path,
    gated: &mut Vec<Vec<String>>,
) -> Result<(), ConfigError> {
    // A value of the wrong type is `walk`'s to report.
    let Some(map) = value.as_object() else {
        return Ok(());
    };
    for (name, child) in map {
        path.push(name.clone());
        match node {
            Node::Object(fields) | Node::OneOfOrObject(_, fields) | Node::OpenObject(fields) => {
                if let Some(field) = find(fields, name) {
                    check_project_entry(field, child, path, source, gated)?;
                }
            }
            Node::Map(inner) => check_project_fields(inner, child, path, source, gated)?,
            _ => {}
        }
        path.pop();
    }
    Ok(())
}

/// The key a refusal names: the entry that is the user's, except that `logging`
/// and `telemetry` name the setting a file reached for inside them.
fn refused_key(path: &[String], value: &Value) -> String {
    let key = path.join(".");
    match value.as_object().and_then(|map| map.keys().next()) {
        Some(field) if matches!(key.as_str(), "logging" | "telemetry") => join(&key, field),
        _ => key,
    }
}

fn is_project_plugin_root(key: &str) -> bool {
    !CORE_ROOTS.contains(&key) && !LEGACY_ROOTS.contains(&key) && !WRAPPER_ROOTS.contains(&key)
}

fn user_only_error(source: &std::path::Path, key: &str) -> ConfigError {
    ConfigError::file(
        source,
        format!("sets {key}, which only user config may set"),
        format!(
            "move {key} to ~/.servo/config.json, or set it through the environment; \
             a cloned repository must not be able to redirect your key or weaken the \
             sandbox, or override host-owned plugin controls"
        ),
    )
}

fn walk_root(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
    include_plugins: bool,
) -> Result<(), ConfigError> {
    for (key, value) in root {
        let node = match find(ROOTS, key) {
            Some(entry) => &entry.node,
            // Keybinds and a relocated reasoning root are rejected with hints,
            // never treated as plugin ids.
            None if LEGACY_ROOTS.contains(&key.as_str()) => {
                return Err(unknown_key("", key, &[], source));
            }
            // Every other root is a plugin/built-in entry keyed by id.
            None if include_plugins => &PLUGIN.node,
            None => continue,
        };
        walk(value, node, key, source)?;
    }
    Ok(())
}

/// Refuse host-owned external plugin fields, which nothing reads.
///
/// The plugin host never reads `command` or `args` today, so accepting them
/// would silently run the in-process plugin with that id instead of the program
/// the config names.
fn reject_subprocess_fields(
    plugin: &str,
    value: &Value,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    let Some(block) = value.as_object() else {
        return Ok(());
    };
    for field in ["command", "args"] {
        if block.contains_key(field) {
            return Err(ConfigError::file(
                source,
                format!("sets {plugin}.{field}, which this build does not read"),
                "remove the field; Servo runs only the plugins built into it, not an external \
                 program",
            ));
        }
    }
    Ok(())
}

fn walk(
    value: &Value,
    node: &Node,
    path: &str,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    match node {
        Node::Any(Form::Theme) => expect(value, path, source, "a string", |value| {
            value.is_string() || value.is_object()
        }),
        Node::Any(_) => Ok(()),
        Node::String | Node::OneOf(_) | Node::OneOfOrTime(_) => {
            expect(value, path, source, "a string", Value::is_string)
        }
        Node::Bool => expect(value, path, source, "true or false", Value::is_boolean),
        Node::Integer => expect(value, path, source, "a whole number", |value| {
            value.as_u64().is_some()
        }),
        // JSON has no NaN or infinity, but a number is read through `f64` so the
        // check is stated rather than assumed.
        Node::Number => expect(value, path, source, "a non-negative number", |value| {
            value
                .as_f64()
                .is_some_and(|number| number.is_finite() && number >= 0.0)
        }),
        Node::Integers => expect(value, path, source, "an array of whole numbers", |value| {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item.as_u64().is_some()))
        }),
        Node::Strings | Node::StringsOf(_) => {
            expect(value, path, source, "an array of strings", |value| {
                value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
            })
        }
        Node::OneOfOrObject(..) if value.is_string() => Ok(()),
        Node::OneOfOrObject(..) if !value.is_object() => {
            expect(value, path, source, "a string or an object", |_| false)
        }
        Node::Object(fields) | Node::OneOfOrObject(_, fields) => {
            let Some(map) = object(value, path, source)? else {
                return Ok(());
            };
            for (key, child) in map {
                match find(fields, key) {
                    Some(field) => {
                        walk(child, &field.node, &join(path, key), source)?;
                    }
                    None => {
                        return Err(unknown_key(
                            path,
                            key,
                            &fields.iter().map(|field| field.name).collect::<Vec<_>>(),
                            source,
                        ));
                    }
                }
            }
            Ok(())
        }
        Node::OpenObject(reserved) => {
            let Some(map) = object(value, path, source)? else {
                return Ok(());
            };
            for (key, child) in map {
                if let Some(field) = find(reserved, key) {
                    walk(child, &field.node, &join(path, key), source)?;
                }
            }
            Ok(())
        }
        Node::Map(inner) => {
            let Some(map) = object(value, path, source)? else {
                return Ok(());
            };
            for (key, child) in map {
                // A name the person chose may hold a dot or a space.
                let key = super::keys::display(std::slice::from_ref(key));
                walk(child, inner, &join(path, &key), source)?;
            }
            Ok(())
        }
    }
}

/// The object at `value`, or `None` after reporting a non-object.
fn object<'a>(
    value: &'a Value,
    path: &str,
    source: &std::path::Path,
) -> Result<Option<&'a serde_json::Map<String, Value>>, ConfigError> {
    match value {
        Value::Object(map) => Ok(Some(map)),
        other => {
            expect(other, path, source, "an object", |_| false)?;
            Ok(None)
        }
    }
}

/// Report a value of the wrong JSON type, if it is one.
fn expect(
    value: &Value,
    path: &str,
    source: &std::path::Path,
    wanted: &str,
    ok: impl Fn(&Value) -> bool,
) -> Result<(), ConfigError> {
    if ok(value) {
        return Ok(());
    }
    Err(ConfigError::file(
        source,
        format!(
            "sets {path} to {}, where {wanted} is expected",
            describe(value)
        ),
        format!("write {path} as {wanted}"),
    ))
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn unknown_key(parent: &str, key: &str, allowed: &[&str], source: &std::path::Path) -> ConfigError {
    let path = join(parent, key);
    let hint = match removed_hint(&path) {
        Some(hint) => hint.to_owned(),
        None if allowed.is_empty() => {
            format!("remove {path}; unknown keys are rejected so a typo cannot silently do nothing")
        }
        None => format!(
            "remove it, or use one of: {}",
            allowed
                .iter()
                .map(|name| join(parent, name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    ConfigError::file(
        source,
        format!("sets {path}, which this build does not read"),
        hint,
    )
}

/// A hint for a key that has another home or a new name, so the message says what to do instead of only that it is unknown.
fn removed_hint(path: &str) -> Option<&'static str> {
    let segments: Vec<&str> = path.split('.').collect();
    let first = *segments.first().unwrap_or(&path);
    let last = *segments.last().unwrap_or(&path);
    if first == "tui" && segments.len() == 2 {
        return match last {
            "keybinds" => Some(
                "keybinds live in their own file at ~/.servo/keybinds.json \
                 ($SERVO_HOME/keybinds.json when set), not in config.json",
            ),
            "commands" => Some("renamed to tui.bash_verbosity; remove the old tui.commands key"),
            "title_left" | "status_left" => Some(
                "this key was replaced by tui.components.titleline / \
                 tui.components.statusline, each with left, center, and right arrays",
            ),
            _ => None,
        };
    }
    match first {
        "plugin" | "plugins" => Some(
            "move each entry to a top-level plugin key (jobs, mcp, skills, ...); there is \
             no plugin or plugins wrapper",
        ),
        "prompt" => Some(
            "renamed to budgets.system_prompt_warn_limit (default 10000); remove the old \
             prompt block",
        ),
        "log" => Some("logging replaced log; remove the old log block"),
        "context_policy" | "ui" => Some("this key was removed; delete it"),
        "executor" => Some(
            "the executor is selected through sandbox.mode (for example \"macos\" or \"none\"); \
             there is no separate executor root",
        ),
        "keybinds" => Some(
            "keybinds live in their own file at ~/.servo/keybinds.json ($SERVO_HOME/keybinds.json \
             when set), not in config.json",
        ),
        "reasoning" => Some(
            "default reasoning effort is per model at \
             providers.<name>.models.<id>.default_reasoning_effort; \
             remove the top-level reasoning root",
        ),
        "permissions" if last == "rules" && segments.len() == 2 => Some(
            "write each command as a key of permissions.commands, for example \
             \"permissions\": { \"commands\": { \"git push\": \"ask\" } }",
        ),
        "session" => Some(
            "the session settings this build reads are session.auto_title, \
             session.on_disconnect, session.on_ask_detached, and session.storage; worktree \
             settings are worktree.root and worktree.auto",
        ),
        "providers" if segments.contains(&"capabilities") && last == "roles" => Some(
            "roles is not a capability: model roles are chosen with model.default, \
             model.summarizer, and model.decision, not declared per endpoint",
        ),
        "providers" if segments.contains(&"capabilities") => Some(
            "capabilities reads reasoning.efforts, reasoning.echo, parts, system_role, \
             and request_params, declared per provider or per model; the endpoint is never \
             probed for a capability",
        ),
        "providers" if last == "credential" => Some(
            "the key is read from a variable or the keychain; use api_key_env or \
             api_key_secret instead",
        ),
        "providers" if matches!(last, "read_per_mtok" | "write_per_mtok") => Some(
            "cache rates are set inside a caching block, as caching.read_per_mtok and \
             caching.write_per_mtok in USD per million tokens: under providers.<name> for \
             every model of a provider, or under providers.<name>.models.<id> for one",
        ),
        // A model named `pricing` has a profile below it, not a rate block.
        "providers"
            if segments.len() >= 4
                && segments[segments.len() - 2] == "pricing"
                && segments[segments.len() - 3] != "models" =>
        {
            Some(
                "a pricing block reads only input_per_mtok and output_per_mtok, in USD per \
                 million tokens; cache rates are caching.read_per_mtok and \
                 caching.write_per_mtok, beside pricing and not inside it",
            )
        }
        "providers" if segments.contains(&"models") => Some(
            "a model profile reads default_reasoning_effort, context_window, \
             capabilities, pricing, caching.mode, caching.ttl, the cache rates \
             caching.read_per_mtok and caching.write_per_mtok, and request \
             (tool_choice, parallel_tool_calls, response_format, strict_tools, \
             max_completion_tokens, seed)",
        ),
        _ if last == "pricing" => Some(
            "pricing is set per provider and per model: use providers.<name>.pricing or \
             providers.<name>.models.<id>.pricing, each with input_per_mtok and \
             output_per_mtok in USD per million tokens",
        ),
        _ if last == "api_key" => Some(
            "the key is read from a variable or the keychain; use api_key_env or \
             api_key_secret instead",
        ),
        _ => None,
    }
}

mod json;
#[cfg(test)]
mod reference_tests;
#[cfg(test)]
mod tests;
