//! Server definitions: the config shape, its validation, and which file wins.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(feature = "schema")]
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::packages::PackageWarning;
use servo_agent_sdk::protocol::connection::GivenServer;
use servo_agent_sdk::{
    CACHE_DIR, CommandSpec, ConfigScope, GivenServers, HostContext, LOCKS_DIR, OutsideSandbox,
    PluginConfig, SettingsLayer, Sha256Hex,
};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::McpError;
use crate::given;
use crate::packaged::{self, Packaged};
use crate::project_file::{self, Template};

/// The longest server name: `mcp-<name>` is a command name, and those stop at 32.
pub const MAX_NAME_LEN: usize = 28;

/// The most words a server's description may spend on its index line.
const MAX_DESCRIPTION_WORDS: usize = 60;
/// How long a tool call may run when its server sets no `timeout_s`.
pub(crate) const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// Headers the transports set themselves, so a config cannot set them.
const OWNED_HEADERS: &[&str] = &[
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];

/// A value written in config: a plain string, or a reference to a stored secret.
///
/// Secret values never live in config. A reference is resolved from the secret
/// store when the server connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueSource {
    /// Used as written.
    Plain(String),
    /// The name of a stored secret.
    Secret(String),
}

impl ValueSource {
    fn to_json(&self) -> Value {
        match self {
            Self::Plain(value) => Value::String(value.clone()),
            Self::Secret(name) => json!({ "secret": name }),
        }
    }
}

/// A pre-registered OAuth client, for servers that do not register clients themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OAuthConfig {
    /// The registered client id.
    pub client_id: Option<String>,
    /// The name of the stored secret holding the client secret.
    pub client_secret: Option<String>,
    /// Scopes to request, in addition to what the server's challenge names.
    pub scopes: Vec<String>,
    /// The loopback port the login callback listens on, instead of an ephemeral one.
    pub callback_port: Option<u16>,
}

/// Where a remote server is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    /// One that was checked, and can be connected to.
    Ready(Url),
    /// A text with variables in it, which is an address once they are filled in.
    Unfilled(String),
}

impl Address {
    /// As the file writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Ready(url) => url.as_str(),
            Self::Unfilled(text) => text,
        }
    }

    /// The address itself, for the server called `server`.
    pub(crate) fn ready(&self, server: &str) -> Result<&Url, McpError> {
        match self {
            Self::Ready(url) => Ok(url),
            Self::Unfilled(_) => Err(McpError::connect(server, "its address is not filled in")),
        }
    }
}

/// How to reach a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A program Servo starts, speaking MCP on its standard input and output.
    Stdio {
        /// The program, resolved on `PATH`.
        command: String,
        /// Its arguments, passed unchanged.
        args: Vec<String>,
        /// Variables added to its environment.
        env: BTreeMap<String, ValueSource>,
        /// The working directory for the child, when the config states one.
        cwd: Option<PathBuf>,
    },
    /// Streamable HTTP.
    Http {
        /// The MCP endpoint.
        url: Address,
        /// Headers sent with every request.
        headers: BTreeMap<String, ValueSource>,
        /// A pre-registered OAuth client, when the server needs one.
        oauth: Option<OAuthConfig>,
        /// Whether a plain `http://` URL was explicitly accepted.
        insecure: bool,
    },
    /// The legacy HTTP+SSE transport (protocol 2024-11-05).
    Sse {
        /// The SSE stream's URL.
        url: Address,
        /// Headers sent with every request.
        headers: BTreeMap<String, ValueSource>,
        /// A pre-registered OAuth client, when the server needs one.
        oauth: Option<OAuthConfig>,
        /// Whether a plain `http://` URL was explicitly accepted.
        insecure: bool,
    },
}

impl Transport {
    /// The word config and listings use for the transport: `stdio`, `http`, or `sse`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "http",
            Self::Sse { .. } => "sse",
        }
    }

    /// The URL of a remote server.
    #[must_use]
    pub fn url(&self) -> Option<&Address> {
        match self {
            Self::Stdio { .. } => None,
            Self::Http { url, .. } | Self::Sse { url, .. } => Some(url),
        }
    }
}

/// When the session starts a server's connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Start {
    /// Connect the first time a command, listing, or status check needs it.
    #[default]
    Lazy,
    /// Start connecting when the session begins, in the background.
    Eager,
}

impl Start {
    /// The word config writes: `lazy` or `eager`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lazy => "lazy",
            Self::Eager => "eager",
        }
    }
}

/// One configured server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerDef {
    /// The name, which is also the command's: `mcp-<name>`.
    pub name: String,
    /// How to reach it.
    pub transport: Transport,
    /// The command's index line, when the config gives one.
    pub description: Option<String>,
    /// Whether the session starts this server before a command uses it.
    pub start: Start,
    /// How many seconds one tool call may run, when the entry says.
    pub timeout_s: Option<u64>,
    /// Whether the entry is kept and the server is not used. It is not part of
    /// [`to_json`](Self::to_json), so turning a server off and on keeps its approval.
    pub disabled: bool,
    /// What it really starts from, when an Agent Plugin brings it.
    pub packaged: Option<Packaged>,
    /// What fills in its variables, when it is from a project's `.mcp.json` or that of Cursor,
    /// or from the owner's own config and has any.
    pub(crate) template: Option<Template>,
}

impl ServerDef {
    /// How long one tool call may run.
    #[must_use]
    pub fn call_timeout(&self) -> Duration {
        self.timeout_s
            .map_or(DEFAULT_CALL_TIMEOUT, Duration::from_secs)
    }

    /// The definition with every variable filled in, which only what starts it may see.
    pub(crate) fn filled(&self) -> Result<Cow<'_, Self>, McpError> {
        match &self.template {
            None => Ok(Cow::Borrowed(self)),
            Some(template) => template
                .fill(self, |name| std::env::var(name).ok())
                .map(Cow::Owned),
        }
    }

    /// The variables of Servo's environment that it is filled in from when it starts.
    #[must_use]
    pub fn variables(&self) -> Vec<String> {
        match &self.template {
            None => Vec::new(),
            Some(_) => project_file::variables(self),
        }
    }

    /// The command this server is reached through.
    #[must_use]
    pub fn command_name(&self) -> String {
        format!("mcp-{}", self.name)
    }

    /// The index line for the command.
    #[must_use]
    pub fn summary(&self) -> String {
        self.description.clone().unwrap_or_else(|| {
            format!(
                "Call tools on the {0} MCP server; run mcp-{0} to list them.",
                self.name
            )
        })
    }

    /// A SHA-256 digest of the exact effective definition.
    ///
    /// Project approvals compare this value, so any change to the server's identity,
    /// transport, environment, headers, paths, or description invalidates approval. So does
    /// having its variables filled in: the same text is another server where they are not.
    #[must_use]
    pub fn definition_sha256(&self) -> Sha256Hex {
        const DOMAIN: &str = "servo-mcp-server-definition-v1\0";
        let mut covered = self.to_json();
        let filled = project_file::filled_names(self);
        if !filled.is_empty() {
            // No key of an entry is spelled like this.
            covered["${}"] = json!(filled);
        }
        let covered = sorted(covered);
        let canonical = serde_json::to_string(&covered).expect("the definition serializes");
        let digest = Sha256::digest([DOMAIN.as_bytes(), canonical.as_bytes()].concat());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Sha256Hex::new(hex)
    }

    /// The entry as config writes it, for `servo mcp add`. An approval covers all of it.
    #[must_use]
    pub fn to_json(&self) -> Value {
        // Every field is named, so that a new one is written here or left out on purpose.
        let Self {
            name: _,
            transport,
            description,
            start,
            timeout_s,
            disabled: _,
            packaged: _,
            template: _,
        } = self;
        let mut entry = Map::new();
        match transport {
            Transport::Stdio {
                command,
                args,
                env,
                cwd,
            } => {
                entry.insert("command".into(), Value::String(command.clone()));
                if !args.is_empty() {
                    entry.insert("args".into(), json!(args));
                }
                if !env.is_empty() {
                    entry.insert("env".into(), sources_json(env));
                }
                if let Some(cwd) = cwd {
                    entry.insert("cwd".into(), Value::String(cwd.display().to_string()));
                }
            }
            Transport::Http {
                url,
                headers,
                oauth,
                insecure,
            }
            | Transport::Sse {
                url,
                headers,
                oauth,
                insecure,
            } => {
                entry.insert("type".into(), Value::String(transport.kind().into()));
                entry.insert("url".into(), Value::String(url.as_str().to_owned()));
                if !headers.is_empty() {
                    entry.insert("headers".into(), sources_json(headers));
                }
                if let Some(oauth) = oauth {
                    entry.insert("oauth".into(), oauth_json(oauth));
                }
                if *insecure {
                    entry.insert("insecure".into(), Value::Bool(true));
                }
            }
        }
        if let Some(description) = description {
            entry.insert("description".into(), Value::String(description.clone()));
        }
        if *start == Start::Eager {
            entry.insert("start".into(), Value::String(start.as_str().into()));
        }
        if let Some(seconds) = timeout_s {
            entry.insert("timeout_s".into(), json!(seconds));
        }
        // In key order, because the hash of an approval covers it.
        sorted(Value::Object(entry))
    }
}

fn sources_json(sources: &BTreeMap<String, ValueSource>) -> Value {
    Value::Object(
        sources
            .iter()
            .map(|(key, source)| (key.clone(), source.to_json()))
            .collect(),
    )
}

fn oauth_json(oauth: &OAuthConfig) -> Value {
    let OAuthConfig {
        client_id,
        client_secret,
        scopes,
        callback_port,
    } = oauth;
    let mut entry = Map::new();
    if let Some(client_id) = client_id {
        entry.insert("client_id".into(), Value::String(client_id.clone()));
    }
    if let Some(secret) = client_secret {
        entry.insert("client_secret".into(), json!({ "secret": secret }));
    }
    if !scopes.is_empty() {
        entry.insert("scopes".into(), json!(scopes));
    }
    if let Some(port) = callback_port {
        entry.insert("callback_port".into(), json!(port));
    }
    Value::Object(entry)
}

/// Whether `name` can be a server's name.
///
/// Lower-case words joined by single hyphens, short enough that `mcp-<name>` is a
/// command name.
#[must_use]
pub fn is_valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME_LEN
        && CommandSpec::is_valid_name(&format!("mcp-{name}"))
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && !name.contains("--")
}

/// Whether `name` could be the name of a stored secret, as the store spells them.
#[must_use]
pub fn is_valid_secret_name(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.contains("//")
}

/// The `mcp` block as one file writes it.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BlockKeys {
    /// The MCP servers, keyed by name. Each is the command `mcp-<name>`.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "BTreeMap<String, ServerShape>"))]
    servers: Option<Value>,
    /// Which servers of a project run outside the sandbox: their names, by the folder of the
    /// project. User config only.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "BTreeMap<String, Vec<String>>"))]
    outside_sandbox: Option<Value>,
}

/// The setting that names what of a project runs outside the sandbox.
pub(crate) const OUTSIDE: &str = "outside_sandbox";

fn parse_outside(value: &Value, file: &str) -> Result<OutsideSandbox, McpError> {
    let wrong = |problem: &str| {
        let place = match file {
            "" => String::new(),
            file => format!("{file}: "),
        };
        McpError::config(
            format!("{place}mcp.{OUTSIDE} {problem}"),
            "write \"outside_sandbox\": { \"~/work/api\": [\"db\"] }",
        )
    };
    let outside = OutsideSandbox::deserialize(value)
        .map_err(|_| wrong("must be an object of lists of server names, by project folder"))?;
    match outside.unusable() {
        None => Ok(outside),
        Some(folder) => Err(wrong(&format!(
            "names {folder}, which is neither an absolute path nor starts with ~/"
        ))),
    }
}

// The keys of one `mcp.servers` entry and of its `oauth` block, as written. A value
// stays raw JSON until it is checked, so a refusal names the file and key in the
// plugin's own words. Which keys a transport takes is checked before these are read.

/// The keys every server takes, beside `type`.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default)]
struct CommonKeys {
    /// The command's line in the index, at most 60 words.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    description: Option<Value>,
    /// Connect on first use, or when the session begins.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(
        feature = "schema",
        schemars(
            with = "String",
            extend("enum" = ["lazy", "eager"], "default" = "lazy")
        )
    )]
    start: Option<Value>,
    /// Seconds one tool call may run.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(
        feature = "schema",
        schemars(
            with = "u64",
            range(min = 1),
            extend("default" = DEFAULT_CALL_TIMEOUT.as_secs())
        )
    )]
    timeout_s: Option<Value>,
    /// Keep the entry and do not use the server.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "bool", extend("default" = false)))]
    disabled: Option<Value>,
}

/// The keys only a stdio server takes.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default)]
struct StdioKeys {
    /// The program to start, found on `PATH` or relative to the file naming it.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    command: Option<Value>,
    /// The program's arguments.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<String>"))]
    args: Option<Value>,
    /// Variables added to its environment: each a string, or a stored secret by name.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "values_schema"))]
    env: Option<Value>,
    /// The folder the program runs in.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    cwd: Option<Value>,
}

/// The keys only an http or sse server takes.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default)]
struct RemoteKeys {
    /// The server's URL.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    url: Option<Value>,
    /// Headers of every request: each a string, or a stored secret by name.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "values_schema"))]
    headers: Option<Value>,
    /// A client registered with the server beforehand, when it needs one.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "OAuthKeys"))]
    oauth: Option<Value>,
    /// Accept a plain `http://` URL, whose headers travel unencrypted.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "bool", extend("default" = false)))]
    insecure: Option<Value>,
}

/// The keys of an `oauth` block.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
struct OAuthKeys {
    /// The registered client id.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    client_id: Option<Value>,
    /// The stored secret holding the client secret. Needs `client_id`.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "secret_schema"))]
    client_secret: Option<Value>,
    /// Scopes to ask for, beside those the server names.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<Vec<String>>"))]
    scopes: Option<Value>,
    /// The port the login callback listens on, instead of any free one.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "u16", range(min = 1024)))]
    callback_port: Option<Value>,
}

#[cfg(feature = "schema")]
/// One server: a program to start, or a URL to reach.
#[derive(JsonSchema)]
#[schemars(untagged)]
#[expect(dead_code, reason = "only the config schema is made from it")]
enum ServerShape {
    Stdio(StdioShape),
    Remote(RemoteShape),
}

#[cfg(feature = "schema")]
/// A program Servo starts and speaks to over its standard input and output.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields, extend("required" = ["command"]))]
#[expect(dead_code, reason = "only the config schema is made from it")]
struct StdioShape {
    /// How the server is reached. Left out, it is `stdio`.
    #[schemars(with = "String", extend("enum" = ["stdio"]))]
    r#type: Option<Value>,
    #[schemars(flatten)]
    transport: StdioKeys,
    #[schemars(flatten)]
    common: CommonKeys,
}

#[cfg(feature = "schema")]
/// A server reached over Streamable HTTP, or the older HTTP+SSE transport.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields, extend("required" = ["type", "url"]))]
#[expect(dead_code, reason = "only the config schema is made from it")]
struct RemoteShape {
    /// How the server is reached.
    #[schemars(with = "String", extend("enum" = ["http", "sse"]))]
    r#type: Option<Value>,
    #[schemars(flatten)]
    transport: RemoteKeys,
    #[schemars(flatten)]
    common: CommonKeys,
}

#[cfg(feature = "schema")]
fn secret_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "object",
        "properties": { "secret": { "type": "string" } },
        "required": ["secret"],
        "additionalProperties": false,
    })
}

#[cfg(feature = "schema")]
/// Names to values, each a plain string or a reference to a stored secret.
fn values_schema(generator: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "object",
        "additionalProperties": { "anyOf": [{ "type": "string" }, secret_schema(generator)] },
    })
}

/// A key written as `null` holds a wrong value; only a key left out is missing.
fn written<'de, D: Deserializer<'de>>(value: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(value).map(Some)
}

/// Read one of the key structs from an object. Their fields take any JSON value,
/// so only a bug could make this fail.
fn keys<T: for<'de> Deserialize<'de>>(at: &Where<'_>, value: &Value) -> Result<T, McpError> {
    T::deserialize(value).map_err(|error| at.error("", error, "report this as a bug"))
}

/// Where a problem is, for the message that names it.
struct Where<'a> {
    /// Whether a project wrote it, which may name fewer secrets than the owner.
    project: bool,
    file: &'a str,
    /// The path of the object that the file has its servers in.
    servers: &'a str,
    server: &'a str,
}

impl Where<'_> {
    fn error(&self, key: &str, problem: impl std::fmt::Display, hint: &str) -> McpError {
        let place = if self.file.is_empty() {
            String::new()
        } else {
            format!("{}: ", self.file)
        };
        let path = if key.is_empty() {
            format!("{}.{}", self.servers, self.server)
        } else {
            format!("{}.{}.{key}", self.servers, self.server)
        };
        McpError::config(format!("{place}{path} {problem}"), hint)
    }
}

/// Parse and validate one entry of `mcp.servers`.
///
/// `file` is only for the message, and may be empty.
pub fn parse_server(name: &str, entry: &Value, file: &str) -> Result<ServerDef, McpError> {
    let at = Where {
        project: false,
        file,
        servers: "mcp.servers",
        server: name,
    };
    let folder = Path::new(file).parent().unwrap_or(Path::new(""));
    let def = parse_entry(&at, entry, Some(Template::owned(folder.to_path_buf())))?;
    Ok(match project_file::variables(&def).is_empty() {
        true => ServerDef {
            template: None,
            ..def
        },
        false => def,
    })
}

/// The same for an entry of a project's own config, whose texts mean what they say.
///
/// A project must not learn what the owner's environment holds, so nothing is filled in.
fn parse_literal(name: &str, entry: &Value, file: &str) -> Result<ServerDef, McpError> {
    let at = Where {
        project: true,
        file,
        servers: "mcp.servers",
        server: name,
    };
    parse_entry(&at, entry, None)
}

/// Refuse `def` for a file of `scope` that would not take it, or would read it otherwise than
/// whoever wrote it meant.
pub(crate) fn check_for(def: &ServerDef, scope: ConfigScope) -> Result<(), McpError> {
    if scope != ConfigScope::Project {
        return Ok(());
    }
    if let Some(name) = project_file::named(def).first() {
        return Err(McpError::config(
            format!(
                "mcp.servers.{} has the variable {name}, and a project's .servo.json fills none in",
                def.name
            ),
            "write the value, name a stored secret, or add the server to your user config",
        ));
    }
    parse_literal(&def.name, &def.to_json(), "").map(drop)
}

/// Parse and validate one server of a file of another tool, in the shape of an
/// `mcp.servers` entry. What `template` fills in is checked once it is.
pub(crate) fn parse_template(
    name: &str,
    entry: &Value,
    template: Template,
) -> Result<ServerDef, McpError> {
    let at = Where {
        project: true,
        file: "",
        servers: "mcpServers",
        server: name,
    };
    parse_entry(&at, entry, Some(template))
}

/// The keys a server of the transport `kind` takes.
pub(crate) fn accepted_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "stdio" => &[
            "type",
            "command",
            "args",
            "env",
            "cwd",
            "description",
            "start",
            "timeout_s",
            "disabled",
        ],
        _ => &[
            "type",
            "url",
            "headers",
            "oauth",
            "insecure",
            "description",
            "start",
            "timeout_s",
            "disabled",
        ],
    }
}

fn parse_entry(
    at: &Where<'_>,
    entry: &Value,
    template: Option<Template>,
) -> Result<ServerDef, McpError> {
    let Where {
        file, server: name, ..
    } = *at;
    if !is_valid_name(name) {
        return Err(McpError::config(
            format!(
                "{}the mcp server name {name} is not usable",
                if file.is_empty() {
                    String::new()
                } else {
                    format!("{file}: ")
                }
            ),
            format!(
                "use lower-case words joined by hyphens, at most {MAX_NAME_LEN} characters, such as github"
            ),
        ));
    }
    let written = entry;
    let Some(entry) = entry.as_object() else {
        return Err(at.error("", "must be an object", "write it as { \"command\": ... }"));
    };
    let kind = match entry.get("type") {
        None => "stdio",
        Some(Value::String(kind)) if matches!(kind.as_str(), "stdio" | "http" | "sse") => {
            kind.as_str()
        }
        Some(_) => {
            return Err(at.error(
                "type",
                "must be \"stdio\", \"http\", or \"sse\"",
                "http is Streamable HTTP, and sse is the older HTTP+SSE transport",
            ));
        }
    };
    let accepted = accepted_keys(kind);
    for key in entry.keys() {
        if !accepted.contains(&key.as_str()) {
            let problem = if is_remote_only(key) && kind == "stdio" {
                "applies only to http and sse servers".to_owned()
            } else if is_stdio_only(key) {
                "applies only to stdio servers".to_owned()
            } else {
                "is not a key an mcp server takes".to_owned()
            };
            return Err(at.error(
                key,
                problem,
                &format!("a {kind} server takes {}", accepted.join(", ")),
            ));
        }
    }
    let common: CommonKeys = keys(at, written)?;
    let description = match &common.description {
        None => None,
        Some(Value::String(text)) if !text.trim().is_empty() => {
            if text.split_whitespace().count() > MAX_DESCRIPTION_WORDS {
                return Err(at.error(
                    "description",
                    format!("is over {MAX_DESCRIPTION_WORDS} words"),
                    "it is the command's index line; keep it to one short sentence",
                ));
            }
            Some(text.trim().to_owned())
        }
        Some(_) => {
            return Err(at.error(
                "description",
                "must be a non-empty string",
                "describe in a sentence when to reach for the server",
            ));
        }
    };
    let start = match &common.start {
        None => Start::Lazy,
        Some(Value::String(word)) if word == "eager" => Start::Eager,
        Some(Value::String(word)) if word == "lazy" => Start::Lazy,
        Some(_) => {
            return Err(at.error(
                "start",
                "must be \"lazy\" or \"eager\"",
                "omit it to start on first use, or write \"start\": \"eager\" to warm it when the session begins",
            ));
        }
    };
    let timeout_s =
        match &common.timeout_s {
            None => None,
            Some(value) => Some(value.as_u64().filter(|seconds| *seconds > 0).ok_or_else(
                || {
                    at.error(
                        "timeout_s",
                        "must be a whole number of seconds above zero",
                        "omit it to give a tool call 120 seconds, or write \"timeout_s\": 600",
                    )
                },
            )?),
        };
    let disabled = match &common.disabled {
        None => false,
        Some(Value::Bool(disabled)) => *disabled,
        Some(_) => {
            return Err(at.error(
                "disabled",
                "must be true or false",
                "write \"disabled\": true to keep the entry and not use the server",
            ));
        }
    };
    let transport = match kind {
        "stdio" => {
            let stdio: StdioKeys = keys(at, written)?;
            Transport::Stdio {
                command: required_string(at, "command", stdio.command.as_ref())?,
                args: string_list(at, "args", stdio.args.as_ref())?,
                env: sources(at, "env", stdio.env.as_ref(), |name| {
                    CommandSpec::is_valid_env_name(name)
                        .then_some(())
                        .ok_or("is not a valid environment variable name")
                })?,
                cwd: optional_path(at, "cwd", stdio.cwd.as_ref())?,
            }
        }
        kind => {
            let remote: RemoteKeys = keys(at, written)?;
            let insecure = match &remote.insecure {
                None => false,
                Some(Value::Bool(insecure)) => *insecure,
                Some(_) => {
                    return Err(at.error(
                        "insecure",
                        "must be true or false",
                        "write \"insecure\": true to allow a plain http URL",
                    ));
                }
            };
            let url = required_string(at, "url", remote.url.as_ref())?;
            let url = if template.is_some() && project_file::has_variables(&url) {
                Address::Unfilled(url)
            } else {
                let checked = checked_url(&url, insecure);
                Address::Ready(checked.map_err(|(problem, hint)| at.error("url", problem, hint))?)
            };
            let headers = sources(at, "headers", remote.headers.as_ref(), valid_header_name)?;
            let oauth = remote
                .oauth
                .as_ref()
                .map(|oauth| parse_oauth(at, oauth))
                .transpose()?;
            if kind == "http" {
                Transport::Http {
                    url,
                    headers,
                    oauth,
                    insecure,
                }
            } else {
                Transport::Sse {
                    url,
                    headers,
                    oauth,
                    insecure,
                }
            }
        }
    };
    Ok(ServerDef {
        name: name.to_owned(),
        transport,
        description,
        start,
        timeout_s,
        disabled,
        packaged: None,
        template,
    })
}

fn is_stdio_only(key: &str) -> bool {
    matches!(key, "command" | "args" | "env" | "cwd")
}

fn optional_path(
    at: &Where<'_>,
    key: &str,
    value: Option<&Value>,
) -> Result<Option<PathBuf>, McpError> {
    match value {
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.into())),
        Some(_) => Err(at.error(key, "must be a non-empty string", "write a directory path")),
    }
}

fn is_remote_only(key: &str) -> bool {
    matches!(key, "url" | "headers" | "oauth" | "insecure")
}

fn required_string(at: &Where<'_>, key: &str, value: Option<&Value>) -> Result<String, McpError> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        Some(_) => Err(at.error(key, "must be a non-empty string", "check its spelling")),
        None => Err(at.error(key, "is required", &format!("add {key} to the entry"))),
    }
}

fn string_list(at: &Where<'_>, key: &str, value: Option<&Value>) -> Result<Vec<String>, McpError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| at.error(key, "must be an array of strings", "write [\"a\", \"b\"]"))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| at.error(key, "must hold only strings", "quote every item"))
        })
        .collect()
}

pub(crate) fn valid_header_name(name: &str) -> Result<(), &'static str> {
    if http::HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Err("is not a valid header name");
    }
    if OWNED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
        return Err("is set by the transport and cannot be configured");
    }
    Ok(())
}

/// An object of name to value-or-secret, each name checked by `name_ok`.
fn sources(
    at: &Where<'_>,
    key: &str,
    value: Option<&Value>,
    name_ok: impl Fn(&str) -> Result<(), &'static str>,
) -> Result<BTreeMap<String, ValueSource>, McpError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let object = value
        .as_object()
        .ok_or_else(|| at.error(key, "must be an object", "map each name to a string"))?;
    let mut found = BTreeMap::new();
    for (name, value) in object {
        let entry_key = format!("{key}.{name}");
        if let Err(problem) = name_ok(name) {
            return Err(at.error(&entry_key, problem, "rename it"));
        }
        let source = match value {
            Value::String(text) => ValueSource::Plain(text.clone()),
            Value::Object(reference) => {
                ValueSource::Secret(secret_reference(at, &entry_key, reference)?)
            }
            _ => {
                return Err(at.error(
                    &entry_key,
                    "must be a string or a secret reference",
                    "write a string, or { \"secret\": \"name\" }",
                ));
            }
        };
        found.insert(name.clone(), source);
    }
    Ok(found)
}

fn secret_reference(
    at: &Where<'_>,
    key: &str,
    reference: &Map<String, Value>,
) -> Result<String, McpError> {
    let name = match (reference.len(), reference.get("secret")) {
        (1, Some(Value::String(name))) => name,
        _ => {
            return Err(at.error(
                key,
                "must be a string or { \"secret\": \"name\" }",
                "a secret reference has the one key secret",
            ));
        }
    };
    if !is_valid_secret_name(name) {
        return Err(at.error(
            key,
            format!("names the secret {name}, which is not a valid secret name"),
            "secret names are letters, digits, and . _ / -, up to 200 characters",
        ));
    }
    // The store takes a name with or without its own prefix.
    let logical = name.strip_prefix("servo-agent/").unwrap_or(name);
    if logical.starts_with("mcp/") {
        return Err(at.error(
            key,
            format!("names the reserved secret {name}"),
            "the mcp/ prefix is reserved for MCP logins; store the value under another name",
        ));
    }
    if at.project
        && let Some(own) = ["provider/", "github/"]
            .iter()
            .find(|own| logical.starts_with(**own))
    {
        return Err(at.error(
            key,
            format!("names the secret {name}, which is the owner's for Servo itself"),
            &format!("a project's server cannot have a secret that starts with {own}; store one for it under another name"),
        ));
    }
    Ok(name.clone())
}

/// `text` as the URL of a server, or what is wrong with it and what to do. Neither says
/// what the text is, which may have been filled in.
pub(crate) fn checked_url(text: &str, insecure: bool) -> Result<Url, (String, &'static str)> {
    const WRITE: &str = "write an absolute http or https URL";
    let url = Url::parse(text).map_err(|error| (format!("is not a URL: {error}"), WRITE))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(("must be an http or https URL with a host".to_owned(), WRITE));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err((
            "must not carry a user name or password".to_owned(),
            "put credentials in headers as a secret reference",
        ));
    }
    if url.scheme() == "http" && !insecure {
        return Err((
            "is a plain http URL; its headers and tokens would travel in cleartext".to_owned(),
            "use an https URL, or opt in with \"insecure\": true (and --insecure) for a trusted local server",
        ));
    }
    Ok(url)
}

fn parse_oauth(at: &Where<'_>, written: &Value) -> Result<OAuthConfig, McpError> {
    let Some(oauth) = written.as_object() else {
        return Err(at.error("oauth", "must be an object", "write { \"client_id\": ... }"));
    };
    const KEYS: &[&str] = &["client_id", "client_secret", "scopes", "callback_port"];
    for key in oauth.keys() {
        if !KEYS.contains(&key.as_str()) {
            return Err(at.error(
                &format!("oauth.{key}"),
                "is not a key oauth takes",
                &format!("oauth takes {}", KEYS.join(", ")),
            ));
        }
    }
    let oauth: OAuthKeys = keys(at, written)?;
    let client_id = match &oauth.client_id {
        None => None,
        Some(Value::String(id)) if !id.trim().is_empty() => Some(id.clone()),
        Some(_) => {
            return Err(at.error(
                "oauth.client_id",
                "must be a non-empty string",
                "use the id the server's operator gave you",
            ));
        }
    };
    let client_secret = match &oauth.client_secret {
        None => None,
        Some(Value::Object(reference)) => {
            Some(secret_reference(at, "oauth.client_secret", reference)?)
        }
        Some(_) => {
            return Err(at.error(
                "oauth.client_secret",
                "must be a secret reference",
                "store the secret with servo secret set and write { \"secret\": \"name\" }",
            ));
        }
    };
    if client_secret.is_some() && client_id.is_none() {
        return Err(at.error(
            "oauth.client_secret",
            "needs oauth.client_id beside it",
            "add the client id the secret belongs to",
        ));
    }
    // A `null` list is an empty one.
    let scopes = string_list(
        at,
        "oauth.scopes",
        oauth.scopes.as_ref().filter(|scopes| !scopes.is_null()),
    )?;
    let callback_port = match &oauth.callback_port {
        None => None,
        Some(value) => match value.as_u64().and_then(|port| u16::try_from(port).ok()) {
            Some(port) if port >= 1024 => Some(port),
            _ => {
                return Err(at.error(
                    "oauth.callback_port",
                    "must be a port from 1024 to 65535",
                    "pick a port the server's registered redirect URI allows",
                ));
            }
        },
    };
    Ok(OAuthConfig {
        client_id,
        client_secret,
        scopes,
        callback_port,
    })
}

/// A server that is in effect, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The definition that won.
    pub def: ServerDef,
    /// Whether the winning file is the user's or a project's.
    pub scope: ConfigScope,
    /// The winning file. Empty when the settings did not come from a file.
    pub file: PathBuf,
    /// The neutral directory user-scope stdio servers run in.
    pub default_cwd: Option<PathBuf>,
    /// Whether this entry may connect: user entries always are, and project entries
    /// only when their exact definition was approved for the trusted project.
    pub approved: bool,
    /// What an editor or an app gave the session, for a server that no config has.
    pub given: Option<GivenServer>,
    /// Whether the file is one that Servo reads and never writes.
    pub fixed: bool,
    /// Whether its program may do what any program of the owner's may. One of a project runs
    /// as the model's commands do, unless the owner's config says otherwise.
    pub outside: bool,
}

/// A definition that lost to a nearer file's definition of the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shadowed {
    /// The server name both files define.
    pub name: String,
    /// Whether the losing file is the user's or a project's.
    pub scope: ConfigScope,
    /// The losing file.
    pub file: PathBuf,
    /// The file whose definition is in effect.
    pub by: PathBuf,
    /// Whether the losing definition is turned off.
    pub disabled: bool,
    /// Whether the file is one that Servo reads and never writes.
    pub fixed: bool,
}

/// Every server in effect, and every definition that lost.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolved {
    /// The servers in effect, by name.
    pub servers: BTreeMap<String, Entry>,
    /// The definitions that lost, in the order they were read.
    pub shadowed: Vec<Shadowed>,
    /// Why servers of Agent Plugins are not among them.
    pub left_out: Vec<PackageWarning>,
    /// All that were given to the session, as they are now.
    pub given: GivenServers,
    /// What the project's files of other tools have that is not among them, or not all used.
    pub project_file: project_file::Report,
    /// The project root exposed to servers as an MCP root.
    pub project_root: Option<PathBuf>,
    /// Where processes coordinate credential refreshes, when the host names a home.
    pub lock_dir: Option<PathBuf>,
    /// Where stdio-server process records are kept for reaping by a later start.
    pub pid_dir: Option<PathBuf>,
    /// Where the names of what each server offers are kept between sessions.
    pub cache_dir: Option<PathBuf>,
}

/// Read each file's `mcp` block on its own and apply the precedence: the file
/// nearest the working directory wins whole, and a project file beats the user's.
///
/// Definitions are never merged field by field. Core's merged settings would build a
/// server that neither file wrote, so only the per-file layers are read; when the
/// host supplied none (a plugin built by hand in a test), the merged settings stand
/// in as one user layer.
pub fn resolve(config: &PluginConfig) -> Result<Resolved, McpError> {
    let stand_in;
    let layers = if config
        .extension::<Vec<SettingsLayer>>()
        .is_none_or(Vec::is_empty)
        && !config.settings().is_empty()
    {
        stand_in = [servo_agent_sdk::SettingsLayer::new(
            ConfigScope::User,
            PathBuf::new(),
            config.settings().clone(),
        )];
        &stand_in[..]
    } else {
        config
            .extension::<Vec<SettingsLayer>>()
            .map(Vec::as_slice)
            .unwrap_or_default()
    };
    let host = config.host();
    let default_cwd = neutral_dir(host);
    let mut resolved = Resolved {
        given: host
            .extension::<GivenServers>()
            .cloned()
            .unwrap_or_default(),
        project_root: host.project_root().map(PathBuf::from),
        lock_dir: host
            .servo_home()
            .map(|home| home.join(LOCKS_DIR).join("mcp")),
        pid_dir: host.servo_home().map(|home| home.join("mcp").join("pids")),
        cache_dir: host
            .servo_home()
            .map(|home| home.join(CACHE_DIR).join("mcp")),
        ..Resolved::default()
    };
    // The lowest source, so whatever a layer defines takes its place below.
    let mut skipped = project_file::add(&mut resolved, host);
    let mut outside = OutsideSandbox::default();
    for layer in layers {
        let file = layer.file.display().to_string();
        for key in layer.settings.keys() {
            if key != "servers" && key != OUTSIDE {
                return Err(McpError::config(
                    format!(
                        "{}mcp.{key} is not a key the mcp plugin takes",
                        if file.is_empty() {
                            String::new()
                        } else {
                            format!("{file}: ")
                        }
                    ),
                    "the plugin takes servers, an object of servers by name",
                ));
            }
        }
        let block = BlockKeys::deserialize(Value::Object(layer.settings.clone()))
            .map_err(|error| McpError::config(format!("mcp: {error}"), "report this as a bug"))?;
        if let Some(value) = &block.outside_sandbox
            && layer.scope != ConfigScope::Project
        {
            outside = parse_outside(value, &file)?;
        }
        let Some(servers) = block.servers else {
            continue;
        };
        let Some(servers) = servers.as_object() else {
            return Err(McpError::config(
                format!(
                    "{}mcp.servers must be an object of servers by name",
                    if file.is_empty() {
                        String::new()
                    } else {
                        format!("{file}: ")
                    }
                ),
                "write \"servers\": { \"name\": { ... } }",
            ));
        };
        for (name, entry) in servers {
            let written = match layer.scope {
                ConfigScope::User => parse_server(name, entry, &file)?,
                _ => parse_literal(name, entry, &file)?,
            };
            let mut def = written.clone();
            anchor_paths(&mut def, &layer.file);
            let approved =
                layer.scope == ConfigScope::User || is_approved(host, &def, &written, &layer.file);
            let entry = Entry {
                def,
                scope: layer.scope,
                file: layer.file.clone(),
                default_cwd: (layer.scope == ConfigScope::User)
                    .then(|| default_cwd.clone())
                    .flatten(),
                approved,
                given: None,
                fixed: layer.shared,
                outside: false,
            };
            if let Some(lost) = resolved.servers.insert(name.clone(), entry) {
                resolved.shadowed.push(Shadowed {
                    name: name.clone(),
                    scope: lost.scope,
                    file: lost.file,
                    by: layer.file.clone(),
                    disabled: lost.def.disabled,
                    fixed: lost.fixed,
                });
            }
        }
    }
    skipped.retain(|skipped| !project_file::is_replaced(skipped, &resolved));
    resolved
        .project_file
        .warnings
        .extend(project_file::warnings(&skipped));
    packaged::add(&mut resolved, host);
    given::add(&mut resolved, host);
    for (name, entry) in &mut resolved.servers {
        entry.outside = entry.scope != ConfigScope::Project || outside.has(host, name);
    }
    Ok(resolved)
}

/// The folder that a program of the owner's starts in, which no project has files in.
pub(crate) fn neutral_dir(host: &HostContext) -> Option<PathBuf> {
    host.servo_home().map(Path::to_path_buf).or_else(|| {
        host.home()
            .map(|home| home.join(servo_agent_sdk::SERVO_HOME_DIR))
    })
}

/// Whether the project may use the server that `file` defines, as it is: `written` there,
/// and `def` with its paths read from there.
pub(crate) fn is_approved(
    host: &HostContext,
    def: &ServerDef,
    written: &ServerDef,
    file: &Path,
) -> bool {
    host.approves("mcp", &def.name, &def.definition_sha256())
        || approved_in_checkout(host, &def.name, written, file)
}

/// Whether an approval a linked worktree inherits from its main checkout covers
/// this server. That approval was given with relative paths anchored there, so
/// the definition is anchored there to match it, and still runs anchored here.
/// The host says which approvals are inherited and from where ([ADR-0072]).
///
/// [ADR-0072]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0072-linked-worktrees-inherit-trust.md
fn approved_in_checkout(host: &HostContext, name: &str, written: &ServerDef, file: &Path) -> bool {
    let Some(within) = host
        .project_root()
        .and_then(|root| file.strip_prefix(root).ok())
    else {
        return false;
    };
    host.approves_inherited("mcp", name, |checkout| {
        let mut there = written.clone();
        anchor_paths(&mut there, &checkout.join(within));
        there.definition_sha256()
    })
}

/// Read the relative paths of `def` from where `file` is, which defines it.
pub(crate) fn anchor_paths(def: &mut ServerDef, file: &Path) {
    let base = project_file::base(file).filter(|parent| !parent.as_os_str().is_empty());
    let Some(base) = base else { return };
    let Transport::Stdio { command, cwd, .. } = &mut def.transport else {
        return;
    };
    // What starts with a variable is read from there once that is filled in.
    if !(def.template.is_some() && project_file::has_variables(command)) {
        anchor_command(command, base);
    }
    if let Some(path) = cwd.as_mut().filter(|path| path.is_relative()) {
        *path = normalize_path(&base.join(&*path));
    }
}

pub(crate) fn anchor_command(command: &mut String, base: &Path) {
    if is_relative_path(command) {
        *command = normalize_path(&base.join(&*command)).display().to_string();
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn is_relative_path(command: &str) -> bool {
    let path = Path::new(command);
    !path.is_absolute() && path.components().count() > 1
}

#[cfg(test)]
mod tests;
