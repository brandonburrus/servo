//! Server definitions: the config shape, its validation, and which file wins.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use servo_agent_sdk::{CommandSpec, ConfigScope, PluginConfig, Sha256Hex};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::McpError;

/// The longest server name: `mcp-<name>` is a command name, and those stop at 32.
pub const MAX_NAME_LEN: usize = 28;

/// The most words a server's description may spend on its index line.
const MAX_DESCRIPTION_WORDS: usize = 60;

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
        url: Url,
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
        url: Url,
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
    pub fn url(&self) -> Option<&Url> {
        match self {
            Self::Stdio { .. } => None,
            Self::Http { url, .. } | Self::Sse { url, .. } => Some(url),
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
}

impl ServerDef {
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
    /// transport, environment, headers, paths, or description invalidates approval.
    #[must_use]
    pub fn definition_sha256(&self) -> Sha256Hex {
        const DOMAIN: &str = "servo-mcp-server-definition-v1\0";
        let canonical = serde_json::to_string(&self.to_json()).expect("the definition serializes");
        let digest = Sha256::digest([DOMAIN.as_bytes(), canonical.as_bytes()].concat());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Sha256Hex::new(hex)
    }

    /// The entry as config writes it, for `servo mcp add`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut entry = Map::new();
        match &self.transport {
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
                entry.insert("type".into(), Value::String(self.transport.kind().into()));
                entry.insert("url".into(), Value::String(url.to_string()));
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
        if let Some(description) = &self.description {
            entry.insert("description".into(), Value::String(description.clone()));
        }
        Value::Object(entry)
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
    let mut entry = Map::new();
    if let Some(client_id) = &oauth.client_id {
        entry.insert("client_id".into(), Value::String(client_id.clone()));
    }
    if let Some(secret) = &oauth.client_secret {
        entry.insert("client_secret".into(), json!({ "secret": secret }));
    }
    if !oauth.scopes.is_empty() {
        entry.insert("scopes".into(), json!(oauth.scopes));
    }
    if let Some(port) = oauth.callback_port {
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

/// Where a problem is, for the message that names it.
struct Where<'a> {
    file: &'a str,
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
            format!("mcp.servers.{}", self.server)
        } else {
            format!("mcp.servers.{}.{key}", self.server)
        };
        McpError::config(format!("{place}`{path}` {problem}"), hint)
    }
}

/// Parse and validate one entry of `mcp.servers`.
///
/// `file` is only for the message, and may be empty.
pub fn parse_server(name: &str, entry: &Value, file: &str) -> Result<ServerDef, McpError> {
    let at = Where { file, server: name };
    if !is_valid_name(name) {
        return Err(McpError::config(
            format!(
                "{}the mcp server name `{name}` is not usable",
                if file.is_empty() {
                    String::new()
                } else {
                    format!("{file}: ")
                }
            ),
            format!(
                "use lower-case words joined by hyphens, at most {MAX_NAME_LEN} characters, such as `github`"
            ),
        ));
    }
    let Some(entry) = entry.as_object() else {
        return Err(at.error(
            "",
            "must be an object",
            "write it as `{ \"command\": ... }`",
        ));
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
                "`http` is Streamable HTTP, and `sse` is the older HTTP+SSE transport",
            ));
        }
    };
    let accepted: &[&str] = match kind {
        "stdio" => &["type", "command", "args", "env", "cwd", "description"],
        _ => &["type", "url", "headers", "oauth", "insecure", "description"],
    };
    for key in entry.keys() {
        if !accepted.contains(&key.as_str()) {
            let problem = if is_remote_only(key) && kind == "stdio" {
                "applies only to `http` and `sse` servers".to_owned()
            } else if is_stdio_only(key) {
                "applies only to `stdio` servers".to_owned()
            } else {
                "is not a key an mcp server takes".to_owned()
            };
            return Err(at.error(
                key,
                problem,
                &format!("a `{kind}` server takes {}", accepted.join(", ")),
            ));
        }
    }
    let description = match entry.get("description") {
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
    let transport = match kind {
        "stdio" => Transport::Stdio {
            command: required_string(&at, entry, "command")?,
            args: string_list(&at, entry, "args")?,
            env: sources(&at, entry, "env", |name| {
                CommandSpec::is_valid_env_name(name)
                    .then_some(())
                    .ok_or("is not a valid environment variable name")
            })?,
            cwd: optional_path(&at, entry, "cwd")?,
        },
        kind => {
            let insecure = match entry.get("insecure") {
                None => false,
                Some(Value::Bool(insecure)) => *insecure,
                Some(_) => {
                    return Err(at.error(
                        "insecure",
                        "must be true or false",
                        "write `\"insecure\": true` to allow a plain http URL",
                    ));
                }
            };
            let url = remote_url(&at, entry, insecure)?;
            let headers = sources(&at, entry, "headers", valid_header_name)?;
            let oauth = entry
                .get("oauth")
                .map(|oauth| parse_oauth(&at, oauth))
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
    })
}

fn is_stdio_only(key: &str) -> bool {
    matches!(key, "command" | "args" | "env" | "cwd")
}

fn optional_path(
    at: &Where<'_>,
    entry: &Map<String, Value>,
    key: &str,
) -> Result<Option<PathBuf>, McpError> {
    match entry.get(key) {
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.into())),
        Some(_) => Err(at.error(key, "must be a non-empty string", "write a directory path")),
    }
}

fn is_remote_only(key: &str) -> bool {
    matches!(key, "url" | "headers" | "oauth" | "insecure")
}

fn required_string(
    at: &Where<'_>,
    entry: &Map<String, Value>,
    key: &str,
) -> Result<String, McpError> {
    match entry.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        Some(_) => Err(at.error(key, "must be a non-empty string", "check its spelling")),
        None => Err(at.error(key, "is required", &format!("add `{key}` to the entry"))),
    }
}

fn string_list(
    at: &Where<'_>,
    entry: &Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, McpError> {
    let Some(value) = entry.get(key) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| at.error(key, "must be an array of strings", "write `[\"a\", \"b\"]`"))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| at.error(key, "must hold only strings", "quote every item"))
        })
        .collect()
}

fn valid_header_name(name: &str) -> Result<(), &'static str> {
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
    entry: &Map<String, Value>,
    key: &str,
    name_ok: impl Fn(&str) -> Result<(), &'static str>,
) -> Result<BTreeMap<String, ValueSource>, McpError> {
    let Some(value) = entry.get(key) else {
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
                    "write a string, or `{ \"secret\": \"name\" }`",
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
                "must be a string or `{ \"secret\": \"name\" }`",
                "a secret reference has the one key `secret`",
            ));
        }
    };
    if !is_valid_secret_name(name) {
        return Err(at.error(
            key,
            format!("names the secret `{name}`, which is not a valid secret name"),
            "secret names are letters, digits, and `. _ / -`, up to 200 characters",
        ));
    }
    if name.starts_with("mcp/") {
        return Err(at.error(
            key,
            format!("names the reserved secret `{name}`"),
            "the `mcp/` prefix is reserved for MCP logins; store the value under another name",
        ));
    }
    Ok(name.clone())
}

fn remote_url(at: &Where<'_>, entry: &Map<String, Value>, insecure: bool) -> Result<Url, McpError> {
    let text = required_string(at, entry, "url")?;
    let url = Url::parse(&text).map_err(|error| {
        at.error(
            "url",
            format!("is not a URL: {error}"),
            "write an absolute http or https URL",
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(at.error(
            "url",
            "must be an http or https URL with a host",
            "write an absolute http or https URL",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(at.error(
            "url",
            "must not carry a user name or password",
            "put credentials in `headers` as a secret reference",
        ));
    }
    if url.scheme() == "http" && !insecure {
        return Err(at.error(
            "url",
            "is a plain http URL; its headers and tokens would travel in cleartext",
            "use an https URL, or opt in with `\"insecure\": true` (and `--insecure`) for a trusted local server",
        ));
    }
    Ok(url)
}

fn parse_oauth(at: &Where<'_>, oauth: &Value) -> Result<OAuthConfig, McpError> {
    let Some(oauth) = oauth.as_object() else {
        return Err(at.error(
            "oauth",
            "must be an object",
            "write `{ \"client_id\": ... }`",
        ));
    };
    const KEYS: &[&str] = &["client_id", "client_secret", "scopes", "callback_port"];
    for key in oauth.keys() {
        if !KEYS.contains(&key.as_str()) {
            return Err(at.error(
                &format!("oauth.{key}"),
                "is not a key `oauth` takes",
                &format!("`oauth` takes {}", KEYS.join(", ")),
            ));
        }
    }
    let client_id = match oauth.get("client_id") {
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
    let client_secret = match oauth.get("client_secret") {
        None => None,
        Some(Value::Object(reference)) => {
            Some(secret_reference(at, "oauth.client_secret", reference)?)
        }
        Some(_) => {
            return Err(at.error(
                "oauth.client_secret",
                "must be a secret reference",
                "store the secret with `servo secret set` and write `{ \"secret\": \"name\" }`",
            ));
        }
    };
    if client_secret.is_some() && client_id.is_none() {
        return Err(at.error(
            "oauth.client_secret",
            "needs `oauth.client_id` beside it",
            "add the client id the secret belongs to",
        ));
    }
    let scopes = string_list(
        &Where {
            file: at.file,
            server: at.server,
        },
        &Map::from_iter([(
            "oauth.scopes".to_owned(),
            oauth.get("scopes").cloned().unwrap_or(Value::Null),
        )])
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .collect(),
        "oauth.scopes",
    )?;
    let callback_port = match oauth.get("callback_port") {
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
}

/// Every server in effect, and every definition that lost.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolved {
    /// The servers in effect, by name.
    pub servers: BTreeMap<String, Entry>,
    /// The definitions that lost, in the order they were read.
    pub shadowed: Vec<Shadowed>,
    /// The project root exposed to servers as an MCP root.
    pub project_root: Option<PathBuf>,
    /// Where processes coordinate credential refreshes, when the host names a home.
    pub lock_dir: Option<PathBuf>,
    /// Where stdio-server process records are kept for reaping by a later start.
    pub pid_dir: Option<PathBuf>,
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
    let layers = if config.layers().is_empty() && !config.settings().is_empty() {
        stand_in = [servo_agent_sdk::SettingsLayer {
            scope: ConfigScope::User,
            file: PathBuf::new(),
            settings: config.settings().clone(),
        }];
        &stand_in[..]
    } else {
        config.layers()
    };
    let host = config.host();
    let default_cwd = host.servo_home().map(Path::to_path_buf).or_else(|| {
        host.home()
            .map(|home| home.join(servo_agent_sdk::SERVO_HOME_DIR))
    });
    let mut resolved = Resolved {
        project_root: host.project_root().map(PathBuf::from),
        lock_dir: host.servo_home().map(|home| home.join("locks").join("mcp")),
        pid_dir: host.servo_home().map(|home| home.join("mcp").join("pids")),
        ..Resolved::default()
    };
    for layer in layers {
        let file = layer.file.display().to_string();
        for key in layer.settings.keys() {
            if key != "servers" {
                return Err(McpError::config(
                    format!(
                        "{}`mcp.{key}` is not a key the mcp plugin takes",
                        if file.is_empty() {
                            String::new()
                        } else {
                            format!("{file}: ")
                        }
                    ),
                    "the plugin takes `servers`, an object of servers by name",
                ));
            }
        }
        let Some(servers) = layer.settings.get("servers") else {
            continue;
        };
        let Some(servers) = servers.as_object() else {
            return Err(McpError::config(
                format!(
                    "{}`mcp.servers` must be an object of servers by name",
                    if file.is_empty() {
                        String::new()
                    } else {
                        format!("{file}: ")
                    }
                ),
                "write `\"servers\": { \"name\": { ... } }`",
            ));
        };
        for (name, entry) in servers {
            let mut def = parse_server(name, entry, &file)?;
            anchor_paths(&mut def, &layer.file);
            let approved = layer.scope == ConfigScope::User
                || host.approves("mcp", name, &def.definition_sha256());
            let entry = Entry {
                def,
                scope: layer.scope,
                file: layer.file.clone(),
                default_cwd: (layer.scope == ConfigScope::User)
                    .then(|| default_cwd.clone())
                    .flatten(),
                approved,
            };
            if let Some(lost) = resolved.servers.insert(name.clone(), entry) {
                resolved.shadowed.push(Shadowed {
                    name: name.clone(),
                    scope: lost.scope,
                    file: lost.file,
                    by: layer.file.clone(),
                });
            }
        }
    }
    Ok(resolved)
}

fn anchor_paths(def: &mut ServerDef, file: &Path) {
    let base = file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let Some(base) = base else { return };
    let Transport::Stdio { command, cwd, .. } = &mut def.transport else {
        return;
    };
    if is_relative_path(command) {
        *command = normalize_path(&base.join(&*command)).display().to_string();
    }
    if let Some(path) = cwd.as_mut().filter(|path| path.is_relative()) {
        *path = normalize_path(&base.join(&*path));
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
mod tests {
    use super::*;
    use servo_agent_sdk::SettingsLayer;

    fn parse(entry: Value) -> Result<ServerDef, McpError> {
        parse_server("github", &entry, "config.json")
    }

    fn layer(scope: ConfigScope, file: &str, settings: Value) -> SettingsLayer {
        SettingsLayer {
            scope,
            file: file.into(),
            settings: settings.as_object().cloned().expect("an object"),
        }
    }

    fn problem(result: Result<ServerDef, McpError>) -> String {
        result.expect_err("is refused").problem().to_owned()
    }

    #[test]
    fn a_stdio_server_parses_with_args_env_and_a_secret_reference() {
        let def = parse(json!({
            "command": "github-mcp-server",
            "args": ["stdio"],
            "env": { "TOKEN": { "secret": "github-pat" }, "MODE": "ro" },
            "description": "GitHub issues and pull requests."
        }))
        .expect("parses");
        assert_eq!(
            def.transport,
            Transport::Stdio {
                command: "github-mcp-server".into(),
                args: vec!["stdio".into()],
                env: BTreeMap::from([
                    ("MODE".into(), ValueSource::Plain("ro".into())),
                    ("TOKEN".into(), ValueSource::Secret("github-pat".into())),
                ]),
                cwd: None,
            }
        );
        assert_eq!(def.summary(), "GitHub issues and pull requests.");
        assert_eq!(def.command_name(), "mcp-github");
    }

    #[test]
    fn a_remote_server_parses_with_headers_and_a_preregistered_oauth_client() {
        let def = parse(json!({
            "type": "http",
            "url": "https://mcp.example.com/mcp",
            "headers": { "X-Api-Key": { "secret": "key" } },
            "oauth": {
                "client_id": "abc",
                "client_secret": { "secret": "client-secret" },
                "scopes": ["read", "write"],
                "callback_port": 8123
            }
        }))
        .expect("parses");
        let Transport::Http {
            url,
            headers,
            oauth,
            insecure,
        } = def.transport
        else {
            panic!("an http server");
        };
        assert_eq!(url.as_str(), "https://mcp.example.com/mcp");
        assert!(!insecure);
        assert_eq!(headers["X-Api-Key"], ValueSource::Secret("key".into()));
        assert_eq!(
            oauth,
            Some(OAuthConfig {
                client_id: Some("abc".into()),
                client_secret: Some("client-secret".into()),
                scopes: vec!["read".into(), "write".into()],
                callback_port: Some(8123),
            })
        );
    }

    #[test]
    fn an_sse_server_is_a_remote_server_of_its_own_kind() {
        let def = parse(json!({
            "type": "sse",
            "url": "http://localhost:9000/sse",
            "insecure": true
        }))
        .unwrap();
        assert_eq!(def.transport.kind(), "sse");
        assert_eq!(
            def.transport.url().map(Url::as_str),
            Some("http://localhost:9000/sse")
        );
        let Transport::Sse { insecure, .. } = def.transport else {
            panic!("an sse server");
        };
        assert!(insecure);
    }

    #[test]
    fn the_default_summary_names_the_server_and_how_to_list_its_tools() {
        let def = parse(json!({ "command": "x" })).unwrap();
        assert_eq!(
            def.summary(),
            "Call tools on the github MCP server; run mcp-github to list them."
        );
    }

    #[test]
    fn an_entry_round_trips_through_its_config_form() {
        for entry in [
            json!({ "command": "run", "args": ["a"], "env": { "K": "v", "S": { "secret": "s" } }, "description": "d" }),
            json!({ "type": "http", "url": "https://h.example/mcp", "headers": { "A": "b" } }),
            json!({ "type": "sse", "url": "https://h.example/sse", "oauth": { "client_id": "i", "scopes": ["x"], "callback_port": 4000 } }),
            json!({ "type": "http", "url": "http://127.0.0.1:9000/mcp", "insecure": true }),
        ] {
            let def = parse(entry.clone()).expect("parses");
            assert_eq!(parse(def.to_json()).expect("reparses"), def);
        }
    }

    #[test]
    fn names_are_lower_case_words_that_fit_a_command_name() {
        assert!(is_valid_name("github"));
        assert!(is_valid_name("my-server2"));
        assert!(is_valid_name(&"a".repeat(MAX_NAME_LEN)));
        assert!(!is_valid_name(&"a".repeat(MAX_NAME_LEN + 1)));
        for bad in ["", "GitHub", "1abc", "a--b", "a-", "-a", "a_b", "a b"] {
            assert!(!is_valid_name(bad), "{bad:?} is refused");
        }
    }

    #[test]
    fn a_bad_server_name_is_refused_with_the_rule() {
        let error = parse_server("Bad_Name", &json!({ "command": "x" }), "config.json")
            .expect_err("refused");
        assert!(error.problem().contains("`Bad_Name`"));
        assert!(error.hint().contains("lower-case"));
    }

    #[test]
    fn secret_names_follow_the_store_spelling() {
        assert!(is_valid_secret_name("github-pat"));
        assert!(is_valid_secret_name("mcp/github"));
        for bad in ["", "/a", "a/", "a//b", "a b", &"x".repeat(201)] {
            assert!(!is_valid_secret_name(bad), "{bad:?} is refused");
        }
    }

    #[test]
    fn a_missing_command_is_refused_with_the_key_path() {
        let message = problem(parse(json!({ "args": [] })));
        assert!(message.contains("config.json: `mcp.servers.github.command` is required"));
    }

    #[test]
    fn a_key_for_the_other_transport_is_refused_by_name() {
        let message = problem(parse(json!({ "command": "x", "url": "https://h.example" })));
        assert!(message.contains("`mcp.servers.github.url`"));
        assert!(message.contains("only to `http` and `sse`"));
        let message = problem(parse(
            json!({ "type": "http", "url": "https://h.example", "command": "x" }),
        ));
        assert!(message.contains("only to `stdio`"));
    }

    #[test]
    fn an_unknown_key_is_refused_and_the_accepted_keys_are_listed() {
        let error = parse(json!({ "command": "x", "colour": "red" })).expect_err("refused");
        assert!(error.problem().contains("`mcp.servers.github.colour`"));
        assert!(error.hint().contains("command, args, env"));
    }

    #[test]
    fn an_unknown_transport_type_is_refused() {
        let message = problem(parse(
            json!({ "type": "websocket", "url": "https://h.example" }),
        ));
        assert!(message.contains("`mcp.servers.github.type`"));
    }

    #[test]
    fn a_url_must_be_an_absolute_http_or_https_url_without_credentials() {
        for (url, expect) in [
            ("not a url", "is not a URL"),
            ("ftp://h.example/x", "http or https"),
            ("https://user:pw@h.example/x", "user name or password"),
        ] {
            let message = problem(parse(json!({ "type": "http", "url": url })));
            assert!(message.contains(expect), "{url}: {message}");
        }
    }

    #[test]
    fn plain_http_is_refused_without_an_explicit_opt_in_even_on_loopback() {
        for url in [
            "http://example.com/mcp",
            "http://127.0.0.1:9000/mcp",
            "http://[::1]:9000/mcp",
        ] {
            let error = parse(json!({ "type": "http", "url": url })).expect_err("refused");
            let message = error.problem();
            assert!(
                message.contains("`mcp.servers.github.url`"),
                "{url}: {message}"
            );
            assert!(message.contains("cleartext"), "{url}: {message}");
            assert!(error.hint().contains("insecure"), "{url}: {}", error.hint());
        }
        let def = parse(json!({
            "type": "http",
            "url": "http://127.0.0.1:9000/mcp",
            "insecure": true
        }))
        .expect("opted in");
        assert_eq!(def.to_json()["insecure"], Value::Bool(true));
    }

    #[test]
    fn insecure_must_be_a_boolean_remote_only_and_omitted_when_false() {
        let message = problem(parse(json!({
            "type": "http",
            "url": "https://h.example",
            "insecure": "yes"
        })));
        assert!(
            message.contains("`mcp.servers.github.insecure`"),
            "{message}"
        );
        let message = problem(parse(json!({ "command": "x", "insecure": true })));
        assert!(
            message.contains("`mcp.servers.github.insecure`"),
            "{message}"
        );
        assert!(message.contains("only to `http` and `sse`"), "{message}");
        let def = parse(json!({
            "type": "http",
            "url": "https://h.example",
            "insecure": false
        }))
        .expect("parses");
        assert!(def.to_json().get("insecure").is_none());
    }

    #[test]
    fn headers_the_transport_owns_are_refused_in_any_case() {
        for name in [
            "Accept",
            "content-type",
            "Mcp-Session-Id",
            "MCP-PROTOCOL-VERSION",
            "Last-Event-Id",
        ] {
            let message = problem(parse(json!({
                "type": "http", "url": "https://h.example", "headers": { name: "x" }
            })));
            assert!(
                message.contains("set by the transport"),
                "{name}: {message}"
            );
        }
        let message = problem(parse(json!({
            "type": "http", "url": "https://h.example", "headers": { "bad header": "x" }
        })));
        assert!(message.contains("not a valid header name"));
    }

    #[test]
    fn an_environment_name_must_be_a_variable_name() {
        let message = problem(parse(json!({ "command": "x", "env": { "1BAD": "v" } })));
        assert!(message.contains("`mcp.servers.github.env.1BAD`"));
    }

    #[test]
    fn a_value_must_be_a_string_or_a_one_key_secret_reference() {
        for value in [
            json!(5),
            json!({ "secret": "ok", "extra": 1 }),
            json!({ "nope": "x" }),
            json!({ "secret": 3 }),
        ] {
            let message = problem(parse(json!({ "command": "x", "env": { "K": value } })));
            assert!(message.contains("string or"), "{message}");
        }
        let message = problem(parse(
            json!({ "command": "x", "env": { "K": { "secret": "bad name" } } }),
        ));
        assert!(message.contains("not a valid secret name"));
    }

    #[test]
    fn args_must_be_an_array_of_strings() {
        assert!(
            problem(parse(json!({ "command": "x", "args": "a" }))).contains("array of strings")
        );
        assert!(
            problem(parse(json!({ "command": "x", "args": ["a", 1] }))).contains("only strings")
        );
    }

    #[test]
    fn a_description_is_one_short_non_empty_string() {
        assert!(problem(parse(json!({ "command": "x", "description": "" }))).contains("non-empty"));
        assert!(problem(parse(json!({ "command": "x", "description": 4 }))).contains("non-empty"));
        let long = "word ".repeat(61);
        assert!(
            problem(parse(json!({ "command": "x", "description": long })))
                .contains("over 60 words")
        );
        let ok = "word ".repeat(60);
        assert!(parse(json!({ "command": "x", "description": ok })).is_ok());
    }

    #[test]
    fn an_oauth_block_takes_only_its_keys_and_a_secret_reference_for_the_secret() {
        let remote =
            |oauth: Value| json!({ "type": "http", "url": "https://h.example", "oauth": oauth });
        assert!(
            problem(parse(remote(json!({ "colour": 1 }))))
                .contains("`mcp.servers.github.oauth.colour`")
        );
        assert!(
            problem(parse(remote(
                json!({ "client_id": "a", "client_secret": "plain" })
            )))
            .contains("secret reference")
        );
        assert!(
            problem(parse(remote(json!({ "client_secret": { "secret": "s" } }))))
                .contains("`oauth.client_id`")
        );
        assert!(problem(parse(remote(json!({ "client_id": "" })))).contains("non-empty"));
        assert!(problem(parse(remote(json!(3)))).contains("must be an object"));
    }

    #[test]
    fn the_callback_port_is_an_unprivileged_port() {
        let remote = |port: Value| {
            json!({
                "type": "http", "url": "https://h.example", "oauth": { "callback_port": port }
            })
        };
        for bad in [
            json!(80),
            json!(1023),
            json!(70000),
            json!("8000"),
            json!(-1),
        ] {
            assert!(problem(parse(remote(bad))).contains("1024 to 65535"));
        }
        assert!(parse(remote(json!(1024))).is_ok());
        assert!(parse(remote(json!(65535))).is_ok());
    }

    #[test]
    fn the_oauth_scopes_must_be_strings() {
        let message = problem(parse(json!({
            "type": "http", "url": "https://h.example", "oauth": { "scopes": [1] }
        })));
        assert!(message.contains("only strings"));
    }

    #[test]
    fn an_entry_that_is_not_an_object_is_refused() {
        assert!(problem(parse(json!("github-mcp-server"))).contains("must be an object"));
    }

    #[test]
    fn the_nearest_file_wins_whole_and_the_loser_is_reported() {
        let config = PluginConfig::new(Map::new()).with_layers(vec![
            layer(
                ConfigScope::User,
                "/home/me/.servo/config.json",
                json!({ "servers": {
                    "github": { "command": "user-gh", "env": { "A": "1" } },
                    "only-user": { "command": "u" }
                } }),
            ),
            layer(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({ "servers": { "github": { "command": "project-gh" } } }),
            ),
            layer(
                ConfigScope::Project,
                "/repo/pkg/.servo.json",
                json!({ "servers": { "github": { "command": "nested-gh" } } }),
            ),
        ]);
        let resolved = resolve(&config).expect("resolves");
        let github = &resolved.servers["github"];
        assert_eq!(github.file, PathBuf::from("/repo/pkg/.servo.json"));
        assert_eq!(github.scope, ConfigScope::Project);
        assert!(
            matches!(&github.def.transport, Transport::Stdio { command, env, .. }
            if command == "nested-gh" && env.is_empty()),
            "no field of an earlier file survives"
        );
        assert!(resolved.servers.contains_key("only-user"));
        assert_eq!(
            resolved.shadowed,
            vec![
                Shadowed {
                    name: "github".into(),
                    scope: ConfigScope::User,
                    file: "/home/me/.servo/config.json".into(),
                    by: "/repo/.servo.json".into(),
                },
                Shadowed {
                    name: "github".into(),
                    scope: ConfigScope::Project,
                    file: "/repo/.servo.json".into(),
                    by: "/repo/pkg/.servo.json".into(),
                },
            ]
        );
    }

    #[test]
    fn a_layer_without_servers_adds_nothing() {
        let config = PluginConfig::new(Map::new()).with_layers(vec![layer(
            ConfigScope::User,
            "c.json",
            json!({}),
        )]);
        assert_eq!(resolve(&config).expect("resolves"), Resolved::default());
    }

    #[test]
    fn merged_settings_stand_in_as_one_user_layer_when_the_host_gave_no_layers() {
        let settings = json!({ "servers": { "github": { "command": "x" } } });
        let config = PluginConfig::new(settings.as_object().cloned().unwrap());
        let resolved = resolve(&config).expect("resolves");
        assert_eq!(resolved.servers["github"].scope, ConfigScope::User);
        assert!(resolved.servers["github"].file.as_os_str().is_empty());
    }

    #[test]
    fn no_settings_at_all_is_no_servers() {
        assert_eq!(
            resolve(&PluginConfig::default()).unwrap(),
            Resolved::default()
        );
    }

    #[test]
    fn an_unknown_key_under_mcp_is_refused_naming_the_file() {
        let config = PluginConfig::new(Map::new()).with_layers(vec![layer(
            ConfigScope::User,
            "/home/me/.servo/config.json",
            json!({ "serverz": {} }),
        )]);
        let error = resolve(&config).expect_err("refused");
        assert!(
            error
                .problem()
                .starts_with("/home/me/.servo/config.json: `mcp.serverz`")
        );
    }

    #[test]
    fn servers_that_is_not_an_object_is_refused() {
        let config = PluginConfig::new(Map::new()).with_layers(vec![layer(
            ConfigScope::User,
            "c.json",
            json!({ "servers": [] }),
        )]);
        assert!(
            resolve(&config)
                .unwrap_err()
                .problem()
                .contains("object of servers")
        );
    }

    #[test]
    fn an_invalid_entry_in_any_layer_fails_the_whole_resolution() {
        let config = PluginConfig::new(Map::new()).with_layers(vec![
            layer(
                ConfigScope::User,
                "u.json",
                json!({ "servers": { "ok": { "command": "x" } } }),
            ),
            layer(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({ "servers": { "bad": {} } }),
            ),
        ]);
        let error = resolve(&config).expect_err("refused");
        assert!(
            error
                .problem()
                .starts_with("/repo/.servo.json: `mcp.servers.bad.command`")
        );
    }

    #[test]
    fn a_stdio_cwd_is_a_non_empty_string_kept_in_the_definition() {
        let def = parse(json!({ "command": "x", "cwd": "/work/project" })).expect("parses");
        assert!(
            matches!(&def.transport, Transport::Stdio { cwd: Some(cwd), .. }
                if cwd == Path::new("/work/project"))
        );
        assert_eq!(def.to_json()["cwd"], Value::String("/work/project".into()));
        assert!(
            parse(json!({ "command": "x" }))
                .expect("parses")
                .to_json()
                .get("cwd")
                .is_none()
        );
    }

    #[test]
    fn a_cwd_must_be_a_non_empty_string_and_stdio_only() {
        for entry in [
            json!({ "command": "x", "cwd": "" }),
            json!({ "command": "x", "cwd": "   " }),
            json!({ "command": "x", "cwd": 3 }),
        ] {
            let message = problem(parse(entry));
            assert!(message.contains("`mcp.servers.github.cwd`"), "{message}");
            assert!(message.contains("non-empty string"), "{message}");
        }
        for entry in [
            json!({ "type": "http", "url": "https://h.example", "cwd": "/work" }),
            json!({ "type": "sse", "url": "https://h.example", "cwd": "/work" }),
        ] {
            let message = problem(parse(entry));
            assert!(message.contains("`mcp.servers.github.cwd`"), "{message}");
            assert!(message.contains("only to `stdio`"), "{message}");
        }
    }

    fn hosted(layers: Vec<SettingsLayer>, host: servo_agent_sdk::HostContext) -> Resolved {
        let config = PluginConfig::new(Map::new())
            .with_layers(layers)
            .with_host(host);
        resolve(&config).expect("resolves")
    }

    #[test]
    fn user_scope_gets_one_neutral_cwd_from_the_host_and_project_scope_gets_none() {
        let layers = vec![
            layer(
                ConfigScope::User,
                "/home/me/.servo/config.json",
                json!({ "servers": { "global": { "command": "g" } } }),
            ),
            layer(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({ "servers": { "local": { "command": "l" } } }),
            ),
        ];

        let with_servo_home = hosted(
            layers.clone(),
            servo_agent_sdk::HostContext::new()
                .with_home("/home/me")
                .with_servo_home("/custom/servo"),
        );
        assert_eq!(
            with_servo_home.servers["global"].default_cwd.as_deref(),
            Some(Path::new("/custom/servo"))
        );
        assert_eq!(with_servo_home.servers["local"].default_cwd, None);

        let with_home = hosted(
            layers.clone(),
            servo_agent_sdk::HostContext::new().with_home("/home/me"),
        );
        assert_eq!(
            with_home.servers["global"].default_cwd.as_deref(),
            Some(Path::new("/home/me/.servo"))
        );

        let without_a_home = hosted(layers, servo_agent_sdk::HostContext::new());
        assert_eq!(without_a_home.servers["global"].default_cwd, None);
    }

    #[test]
    fn a_project_root_travels_with_the_resolution() {
        let config = PluginConfig::new(Map::new())
            .with_layers(vec![layer(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({ "servers": { "local": { "command": "l" } } }),
            )])
            .with_host(servo_agent_sdk::HostContext::new().with_project("/repo", true));
        assert_eq!(
            resolve(&config).expect("resolves").project_root.as_deref(),
            Some(Path::new("/repo"))
        );
    }

    #[test]
    fn relative_commands_and_cwds_anchor_to_the_defining_file_but_bare_commands_do_not() {
        let resolved = hosted(
            vec![layer(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({ "servers": {
                    "script": {
                        "command": "./bin/server",
                        "args": ["./not-rewritten"],
                        "cwd": "work"
                    },
                    "bare": { "command": "node", "cwd": "/absolute" },
                    "absolute": { "command": "/usr/bin/server" },
                    "parent": { "command": "../tools/server", "cwd": "../other" }
                } }),
            )],
            servo_agent_sdk::HostContext::new(),
        );
        assert!(
            matches!(&resolved.servers["script"].def.transport,
                Transport::Stdio { command, args, cwd: Some(cwd), .. }
                    if command == "/repo/bin/server"
                        && args == &["./not-rewritten".to_owned()]
                        && cwd == Path::new("/repo/work")),
            "{:?}",
            resolved.servers["script"]
        );
        assert!(
            matches!(&resolved.servers["bare"].def.transport,
                Transport::Stdio { command, cwd: Some(cwd), .. }
                    if command == "node" && cwd == Path::new("/absolute")),
            "{:?}",
            resolved.servers["bare"]
        );
        assert!(
            matches!(&resolved.servers["absolute"].def.transport,
                Transport::Stdio { command, .. } if command == "/usr/bin/server"),
            "{:?}",
            resolved.servers["absolute"]
        );
        assert!(
            matches!(&resolved.servers["parent"].def.transport,
                Transport::Stdio { command, cwd: Some(cwd), .. }
                    if command == "/tools/server" && cwd == Path::new("/other")),
            "{:?}",
            resolved.servers["parent"]
        );
    }

    #[test]
    fn secret_references_cannot_use_the_mcp_login_namespace() {
        for entry in [
            json!({ "command": "x", "env": { "K": { "secret": "mcp/github" } } }),
            json!({ "type": "http", "url": "https://h.example", "headers": { "X": { "secret": "mcp/github" } } }),
            json!({ "type": "http", "url": "https://h.example", "oauth": { "client_id": "c", "client_secret": { "secret": "mcp/github" } } }),
        ] {
            let message = problem(parse(entry));
            assert!(
                message.contains("reserved secret `mcp/github`"),
                "{message}"
            );
        }
        assert!(
            parse(json!({ "command": "x", "env": { "K": { "secret": "mcp_github" } } })).is_ok(),
            "only the `mcp/` prefix is reserved, not names merely starting `mcp`"
        );
        assert!(
            is_valid_secret_name("mcp/github"),
            "the store itself still names MCP logins under the prefix"
        );
    }

    #[test]
    fn the_definition_digest_is_deterministic_and_covers_every_effective_field() {
        let base = parse(json!({
            "command": "/usr/bin/server",
            "args": ["a"],
            "env": { "K": { "secret": "token" } },
            "cwd": "/work",
            "description": "d"
        }))
        .expect("parses");
        let again = parse(json!({
            "description": "d",
            "cwd": "/work",
            "env": { "K": { "secret": "token" } },
            "args": ["a"],
            "command": "/usr/bin/server"
        }))
        .expect("parses");
        assert_eq!(base.definition_sha256(), again.definition_sha256());
        assert_eq!(base.definition_sha256().as_str().len(), 64);

        let variants = [
            json!({ "command": "/usr/bin/other", "args": ["a"], "env": { "K": { "secret": "token" } }, "cwd": "/work", "description": "d" }),
            json!({ "command": "/usr/bin/server", "args": ["b"], "env": { "K": { "secret": "token" } }, "cwd": "/work", "description": "d" }),
            json!({ "command": "/usr/bin/server", "args": ["a"], "env": { "K": { "secret": "other" } }, "cwd": "/work", "description": "d" }),
            json!({ "command": "/usr/bin/server", "args": ["a"], "env": { "K": { "secret": "token" } }, "cwd": "/elsewhere", "description": "d" }),
            json!({ "command": "/usr/bin/server", "args": ["a"], "env": { "K": { "secret": "token" } }, "cwd": "/work", "description": "other" }),
        ];
        for variant in variants {
            let changed = parse(variant).expect("parses");
            assert_ne!(base.definition_sha256(), changed.definition_sha256());
        }

        let mut anchored = parse(json!({ "command": "./server", "cwd": "work" })).expect("parses");
        let before = anchored.definition_sha256();
        anchor_paths(&mut anchored, Path::new("/repo/.servo.json"));
        assert_ne!(before, anchored.definition_sha256());
    }

    #[test]
    fn project_servers_resolve_unapproved_until_the_exact_definition_is_approved() {
        let layers = vec![
            layer(
                ConfigScope::User,
                "/home/me/.servo/config.json",
                json!({ "servers": { "global": { "command": "g" } } }),
            ),
            layer(
                ConfigScope::Project,
                "/repo/.servo.json",
                json!({ "servers": { "local": { "command": "l" } } }),
            ),
        ];
        let resolve_with = |host: servo_agent_sdk::HostContext| {
            resolve(
                &PluginConfig::new(Map::new())
                    .with_layers(layers.clone())
                    .with_host(host),
            )
            .expect("resolves")
        };
        let untrusted = resolve_with(servo_agent_sdk::HostContext::new());
        assert!(untrusted.servers["global"].approved);
        assert!(!untrusted.servers["local"].approved);
        let digest = untrusted.servers["local"].def.definition_sha256();

        let trusted = servo_agent_sdk::HostContext::new().with_project("/repo", true);
        let unapproved = resolve_with(trusted.clone());
        assert!(!unapproved.servers["local"].approved);

        let approved = resolve_with(trusted.clone().with_approval(
            servo_agent_sdk::ProjectApproval::new("mcp", "local", digest.clone()),
        ));
        assert!(approved.servers["local"].approved);

        let wrong_digest = resolve_with(trusted.clone().with_approval(
            servo_agent_sdk::ProjectApproval::new("mcp", "local", Sha256Hex::new("0".repeat(64))),
        ));
        assert!(!wrong_digest.servers["local"].approved);

        let wrong_plugin = resolve_with(trusted.clone().with_approval(
            servo_agent_sdk::ProjectApproval::new("skills", "local", digest.clone()),
        ));
        assert!(!wrong_plugin.servers["local"].approved);

        let wrong_name = resolve_with(trusted.with_approval(
            servo_agent_sdk::ProjectApproval::new("mcp", "other", digest),
        ));
        assert!(!wrong_name.servers["local"].approved);
    }

    #[test]
    fn a_stand_in_layer_with_no_file_parent_leaves_relative_paths_alone() {
        let settings =
            json!({ "servers": { "github": { "command": "./bin/server", "cwd": "work" } } });
        let config = PluginConfig::new(settings.as_object().cloned().unwrap())
            .with_host(servo_agent_sdk::HostContext::new().with_home("/home/me"));
        let resolved = resolve(&config).expect("resolves");
        assert!(
            matches!(&resolved.servers["github"].def.transport,
                Transport::Stdio { command, cwd: Some(cwd), .. }
                    if command == "./bin/server" && cwd == Path::new("work")),
            "{:?}",
            resolved.servers["github"]
        );
    }
}
