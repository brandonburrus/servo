//! The servers of the project root's `.mcp.json`, which Claude Code keeps them in, and of its
//! `.cursor/mcp.json`, which Cursor does.
//!
//! The files are other tools', so Servo never writes them, and nothing in them stops a start:
//! what Servo cannot use is left out and said. Its texts can name variables, which stay
//! names everywhere but in what a server is started from.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::packages::{PackageWarning, Placeholder, placeholders, plain_name};
use servo_agent_plugin_sdk::{
    CURSOR_MCP_FILE as CURSOR, ConfigScope, GivenAgent, HostContext, PROJECT_MCP_FILE as FILE,
    grouped, joined,
};

use crate::config::{
    self, Address, Entry, Resolved, ServerDef, Shadowed, Transport, ValueSource, accepted_keys,
    checked_url, is_valid_name, parse_template,
};
use crate::error::{Kind, McpError};
use crate::escape::escape_line;

/// The most of one that is read. One with a hundred servers is a few dozen KiB.
const MAX_BYTES: u64 = 1024 * 1024;
/// The variable that is the project's root, as Claude Code has it.
const PROJECT_DIR: &str = "CLAUDE_PROJECT_DIR";

/// The files, the one that wins first.
const FILES: [&str; 2] = [FILE, CURSOR];

/// What these files of a project have that is not among the servers, or not all used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// Those that have servers, when the project is not trusted.
    pub untrusted: Vec<PathBuf>,
    /// What was left out, and why.
    pub warnings: Vec<PackageWarning>,
    /// The fields of their servers that Servo does not read, one line for each file.
    pub ignored: Vec<String>,
}

/// A server that was left out.
pub(crate) struct Skipped {
    /// The name it would have.
    pub(crate) name: String,
    file: PathBuf,
    /// Its name in the file.
    written: String,
    problem: String,
    hint: String,
}

/// Fills in the variables of a server of one of the files, or of the owner's own config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template {
    /// The root of the project, or the folder that the owner's config is in.
    root: PathBuf,
    of: Source,
}

/// Where a server with variables is defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The owner's own config.
    Owner,
    /// A project's `.mcp.json`.
    Project,
    /// A project's `.cursor/mcp.json`, whose variables have no default.
    Cursor,
}

/// Whether one of the files defines `entry`.
pub(crate) fn has(entry: &Entry) -> bool {
    defines(entry.scope, &entry.file)
}

/// Whether a definition from `file` is from one of the files of a project.
pub(crate) fn defines(scope: ConfigScope, file: &Path) -> bool {
    scope == ConfigScope::Project && FILES.iter().any(|name| file.ends_with(name))
}

/// The folder that the relative paths of a config `file` start from: its own, or the
/// project's root for `.cursor/mcp.json`.
pub(crate) fn base(file: &Path) -> Option<&Path> {
    let folder = file.parent()?;
    match file.ends_with(CURSOR) {
        true => folder.parent(),
        false => Some(folder),
    }
}

/// Add the servers of the files of the project in `host` to `resolved`, and answer with those
/// that were left out.
pub(crate) fn add(resolved: &mut Resolved, host: &HostContext) -> Vec<Skipped> {
    // The workspace of an agent that a program built is data.
    let is_agent = host.extension::<GivenAgent>().is_some();
    let Some(root) = host.project_root().filter(|_| !is_agent) else {
        return Vec::new();
    };
    let files = FILES.iter().map(|name| root.join(name));
    files
        .flat_map(|file| add_file(resolved, host, file))
        .collect()
}

fn add_file(resolved: &mut Resolved, host: &HostContext, file: PathBuf) -> Vec<Skipped> {
    let read = read(&file);
    if !host.project_trusted() {
        // What is wrong with it can wait until the project is trusted.
        let empty = matches!(&read, Ok(servers) if servers.is_empty());
        resolved
            .project_file
            .untrusted
            .extend((!empty).then_some(file));
        return Vec::new();
    }
    let servers = match read {
        Ok(servers) => servers,
        Err(problem) => {
            let problem = format!("{} was not used: {problem}", file.display());
            let hint = "fix the file, which has its servers in an object called mcpServers";
            let warning = PackageWarning::new(problem, hint);
            resolved.project_file.warnings.push(warning);
            return Vec::new();
        }
    };
    let mut skipped = Vec::new();
    let mut ignored = Vec::new();
    for (written, server) in servers {
        let name = command_name(&written);
        let server = match file.ends_with(CURSOR) {
            true => with_plain_variables(server),
            false => server,
        };
        match entry(&name, &server, host, &file, resolved) {
            Ok((entry, fields)) => {
                let winner = resolved.servers.get(&name);
                if let Some(by) = winner.map(|winner| winner.file.clone()) {
                    resolved.shadowed.push(Shadowed {
                        name,
                        scope: entry.scope,
                        file: entry.file,
                        by,
                        disabled: entry.def.disabled,
                        fixed: entry.fixed,
                    });
                    continue;
                }
                ignored.extend(fields.into_iter().map(|field| (written.clone(), field)));
                resolved.servers.insert(name, entry);
            }
            Err((problem, hint)) => skipped.push(Skipped {
                name,
                file: file.clone(),
                written,
                problem,
                hint,
            }),
        }
    }
    resolved.project_file.ignored.extend(notice(&file, ignored));
    skipped
}

/// Whether nobody misses `skipped`, because something that comes before its file has a server
/// of that name.
pub(crate) fn is_replaced(skipped: &Skipped, resolved: &Resolved) -> bool {
    let used = resolved.servers.get(&skipped.name);
    used.is_some_and(|used| {
        !has(used) || used.file != skipped.file && skipped.file.ends_with(CURSOR)
    })
}

/// `value` with the variables of Cursor in its texts under the names they have in `.mcp.json`.
fn with_plain_variables(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(
            text.replace("${workspaceFolder}", &format!("${{{PROJECT_DIR}}}"))
                .replace("${userHome}", "${HOME}")
                .replace("${env:", "${"),
        ),
        Value::Array(items) => items.into_iter().map(with_plain_variables).collect(),
        Value::Object(fields) => {
            let fields = fields.into_iter();
            let fields = fields.map(|(key, value)| (key, with_plain_variables(value)));
            Value::Object(fields.collect())
        }
        other => other,
    }
}

/// The servers of `file`, in its order. None when there is no such file.
fn read(file: &Path) -> Result<Map<String, Value>, String> {
    let unreadable = |error: std::io::Error| format!("it cannot be read: {error}");
    match std::fs::metadata(file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(unreadable(error)),
        Ok(found) if !found.is_file() => return Err("it is not a file".to_owned()),
        Ok(_) => {}
    }
    let mut text = Vec::new();
    File::open(file)
        .and_then(|opened| opened.take(MAX_BYTES + 1).read_to_end(&mut text))
        .map_err(unreadable)?;
    if text.len() as u64 > MAX_BYTES {
        return Err("it is larger than 1 MiB".to_owned());
    }
    let value: Value =
        serde_json::from_slice(&text).map_err(|error| format!("it is not JSON: {error}"))?;
    let Value::Object(mut value) = value else {
        return Err("it is not an object".to_owned());
    };
    match value.remove("mcpServers") {
        Some(Value::Object(servers)) => Ok(servers),
        Some(_) => Err("its mcpServers is not an object".to_owned()),
        None if value.is_empty() => Ok(value),
        None => Err("it has no mcpServers".to_owned()),
    }
}

/// `written` as the part of a command after `mcp-`, which has only lower-case letters,
/// digits, and single hyphens.
#[must_use]
pub fn command_name(written: &str) -> String {
    plain_name(written, "").trim_matches('-').to_owned()
}

/// The server `server`, and which of its fields are not read; or what is wrong and what to do.
fn entry(
    name: &str,
    server: &Value,
    host: &HostContext,
    file: &Path,
    resolved: &Resolved,
) -> Result<(Entry, Vec<String>), (String, String)> {
    let own = "define it in .servo.json under mcp.servers to use it in Servo";
    if !is_valid_name(name) {
        let problem = "its name cannot be a command's".to_owned();
        let hint = format!(
            "rename it to words with hyphens between them, at most {} characters",
            config::MAX_NAME_LEN
        );
        return Err((problem, hint));
    }
    if resolved.servers.get(name).is_some_and(|it| it.file == file) {
        let problem = format!("another server in the file is also called {name}");
        return Err((problem, "rename one of them to use both".to_owned()));
    }
    let (server, ignored) = translated(server).map_err(|problem| (problem, own.to_owned()))?;
    let template = Template {
        root: base(file).unwrap_or(file).to_path_buf(),
        of: match file.ends_with(CURSOR) {
            true => Source::Cursor,
            false => Source::Project,
        },
    };
    let written = parse_template(name, &server, template)
        .map_err(|error| (error.problem().to_owned(), error.hint().to_owned()))?;
    let mut def = written.clone();
    config::anchor_paths(&mut def, file);
    let approved = config::is_approved(host, &def, &written, file);
    let entry = Entry {
        def,
        scope: ConfigScope::Project,
        file: file.to_path_buf(),
        default_cwd: None,
        approved,
        given: None,
        fixed: true,
        outside: false,
    };
    Ok((entry, ignored))
}

/// `server` as an entry of `mcp.servers` writes it, and the fields that have no place there.
fn translated(server: &Value) -> Result<(Value, Vec<String>), String> {
    let mut server = server.as_object().ok_or("it is not an object")?.clone();
    let kind = match server.get("type") {
        None if server.contains_key("url") && !server.contains_key("command") => "http",
        None => "stdio",
        Some(Value::String(kind)) => match kind.as_str() {
            "stdio" => "stdio",
            "http" | "streamable-http" => "http",
            "sse" => "sse",
            other => return Err(format!("Servo does not have the transport {other}")),
        },
        Some(_) => return Err("its type is not text".to_owned()),
    };
    server.insert("type".to_owned(), json!(kind));
    if kind != "stdio" && server.contains_key("headersHelper") {
        return Err("its headers come from a program, which Servo does not run".to_owned());
    }
    if !server.contains_key("timeout_s")
        && let Some(timeout) = server.remove("timeout")
    {
        let milliseconds = timeout.as_u64().filter(|milliseconds| *milliseconds > 0);
        let milliseconds =
            milliseconds.ok_or("its timeout is not a whole number of milliseconds above zero")?;
        server.insert("timeout_s".to_owned(), json!(milliseconds.div_ceil(1000)));
    }
    let mut ignored = Vec::new();
    if let Some(Value::Object(oauth)) = server.get_mut("oauth") {
        *oauth = oauth_fields(std::mem::take(oauth), &mut ignored);
    }
    let accepted = accepted_keys(kind);
    server.retain(|key, _| {
        let kept = accepted.contains(&key.as_str());
        if !kept {
            ignored.push(key.clone());
        }
        kept
    });
    Ok((Value::Object(server), ignored))
}

fn oauth_fields(written: Map<String, Value>, ignored: &mut Vec<String>) -> Map<String, Value> {
    let mut fields = Map::new();
    for (key, value) in written {
        let (key, value) = match (key.as_str(), value) {
            ("clientId" | "client_id", value) => ("client_id", value),
            ("callbackPort" | "callback_port", value) => ("callback_port", value),
            ("client_secret", value) => ("client_secret", value),
            ("scopes", Value::String(scopes)) => (
                "scopes",
                scopes.split_whitespace().collect::<Vec<_>>().into(),
            ),
            ("scopes", value) => ("scopes", value),
            _ => {
                ignored.push(format!("oauth.{key}"));
                continue;
            }
        };
        fields.insert(key.to_owned(), value);
    }
    fields
}

/// One warning for the servers that have the same problem.
pub(crate) fn warnings(skipped: &[Skipped]) -> Vec<PackageWarning> {
    let items = skipped
        .iter()
        .map(|it| (it.written.as_str(), (&it.file, &it.problem, &it.hint)));
    grouped(items)
        .into_iter()
        .map(|(names, (file, problem, hint))| {
            let (which, was) = match names.len() {
                1 => ("server", "was"),
                _ => ("servers", "were"),
            };
            let names = escape_line(&joined(&names));
            let problem = format!(
                "{}: the MCP {which} {names} {was} skipped: {}",
                file.display(),
                escape_line(problem)
            );
            PackageWarning::new(problem, hint.clone())
        })
        .collect()
}

/// What to say of the fields that are not read, each with the server that has it.
fn notice(file: &Path, ignored: Vec<(String, String)>) -> Option<String> {
    let by_field = grouped(ignored);
    let said: Vec<String> = by_field
        .iter()
        .map(|(servers, field)| format!("{field} of {}", joined(servers)))
        .collect();
    (!said.is_empty()).then(|| {
        let said = joined(&said);
        format!(
            "{}: Servo does not read {}",
            file.display(),
            escape_line(&said)
        )
    })
}

/// Whether `text` has a variable in it.
pub(crate) fn has_variables(text: &str) -> bool {
    !placeholders(text).is_empty()
}

/// The variables of the environment that `def` names, each once.
pub(crate) fn variables(def: &ServerDef) -> Vec<String> {
    let mut seen = HashSet::new();
    let owned = def
        .template
        .as_ref()
        .is_some_and(|template| template.of == Source::Owner);
    texts(&def.transport)
        .into_iter()
        .flat_map(placeholders)
        .filter(|placeholder| owned || placeholder.name != PROJECT_DIR)
        .filter(|placeholder| seen.insert(placeholder.name))
        .map(|placeholder| placeholder.name.to_owned())
        .collect()
}

/// Every variable that is written in `def`, each once and whether or not it is filled in.
pub(crate) fn named(def: &ServerDef) -> Vec<String> {
    let found = texts(&def.transport).into_iter().flat_map(placeholders);
    let found: BTreeSet<&str> = found.map(|placeholder| placeholder.name).collect();
    found.into_iter().map(str::to_owned).collect()
}

/// The variables of `def` that something is put in for, when a file defines it that does so.
pub(crate) fn filled_names(def: &ServerDef) -> Vec<String> {
    match def.template {
        Some(_) => named(def),
        None => Vec::new(),
    }
}

/// The texts of `transport` that can have variables.
fn texts(transport: &Transport) -> Vec<&str> {
    fn plain(source: &ValueSource) -> Option<&str> {
        match source {
            ValueSource::Plain(text) => Some(text),
            ValueSource::Secret(_) => None,
        }
    }
    match transport {
        // Every field is named, so that a new one is taken in or left out on purpose.
        Transport::Stdio {
            command,
            args,
            env,
            cwd: _,
        } => std::iter::once(command.as_str())
            .chain(args.iter().map(String::as_str))
            .chain(env.values().filter_map(plain))
            .collect(),
        Transport::Http {
            url,
            headers,
            oauth: _,
            insecure: _,
        }
        | Transport::Sse {
            url,
            headers,
            oauth: _,
            insecure: _,
        } => std::iter::once(url.as_str())
            .chain(headers.values().filter_map(plain))
            .collect(),
    }
}

impl Template {
    /// The one of the owner's own config, which is in `folder`.
    pub(crate) fn owned(folder: PathBuf) -> Self {
        Self {
            root: folder,
            of: Source::Owner,
        }
    }

    /// `def` with every variable filled in from `lookup`, else from its default.
    ///
    /// No failure says what a variable holds: it can be a secret.
    pub(crate) fn fill(
        &self,
        def: &ServerDef,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<ServerDef, McpError> {
        let value = |placeholder: &Placeholder<'_>| match placeholder.name {
            PROJECT_DIR if self.of != Source::Owner => Some(self.root.display().to_string()),
            name => lookup(name).or_else(|| placeholder.default.map(str::to_owned)),
        };
        let mut missing: Vec<&str> = Vec::new();
        for text in texts(&def.transport) {
            for placeholder in placeholders(text) {
                if value(&placeholder).is_none() && !missing.contains(&placeholder.name) {
                    missing.push(placeholder.name);
                }
            }
        }
        if let Some(first) = missing.first() {
            let (which, are) = match missing.len() {
                1 => ("variable", "is"),
                _ => ("variables", "are"),
            };
            let it = if missing.len() == 1 { "it" } else { "them" };
            let place = match self.of {
                Source::Owner => Some("your config"),
                Source::Project => Some(FILE),
                Source::Cursor => None,
            };
            let default = place.map_or_else(String::new, |place| {
                format!(", or give a default in {place}, as in ${{{first}:-value}}")
            });
            return Err(McpError::new(
                Kind::Connect,
                format!(
                    "mcp server {} needs the {which} {}, which {are} not set in Servo's environment",
                    def.name,
                    joined(&missing)
                ),
                format!("set {it} before you start Servo{default}"),
            ));
        }
        let fill = |text: &str| {
            let mut filled = String::with_capacity(text.len());
            let mut at = 0;
            for placeholder in placeholders(text) {
                filled.push_str(&text[at..placeholder.from]);
                filled.push_str(&value(&placeholder).unwrap_or_default());
                at = placeholder.to;
            }
            filled.push_str(&text[at..]);
            filled
        };
        let fill_all = |sources: &mut BTreeMap<String, ValueSource>| {
            for source in sources.values_mut() {
                if let ValueSource::Plain(text) = source {
                    *text = fill(text);
                }
            }
        };
        let mut def = def.clone();
        match &mut def.transport {
            Transport::Stdio {
                command, args, env, ..
            } => {
                if has_variables(command) {
                    *command = fill(command);
                    if command.trim().is_empty() {
                        return Err(unusable(&def.name, "its command is empty", "check it"));
                    }
                    config::anchor_command(command, &self.root);
                }
                args.iter_mut().for_each(|arg| *arg = fill(arg));
                fill_all(env);
            }
            Transport::Http {
                url,
                headers,
                insecure,
                ..
            }
            | Transport::Sse {
                url,
                headers,
                insecure,
                ..
            } => {
                if let Address::Unfilled(text) = &*url {
                    let checked = checked_url(&fill(text), *insecure);
                    *url = Address::Ready(checked.map_err(|(problem, hint)| {
                        unusable(&def.name, &format!("its url {problem}"), hint)
                    })?);
                }
                fill_all(headers);
            }
        }
        Ok(def)
    }
}

fn unusable(server: &str, problem: &str, hint: &str) -> McpError {
    McpError::new(
        Kind::Connect,
        format!("mcp server {server} cannot start: with its variables filled in, {problem}"),
        hint,
    )
}

/// The definition of `name` in a file that Servo does not write, whether or not it is the
/// one in effect.
pub(crate) fn definition<'a>(resolved: &'a Resolved, name: &str) -> Option<&'a Path> {
    let winner = resolved.servers.get(name).into_iter();
    let winner = winner.filter(|entry| entry.def.packaged.is_none());
    let winner = winner.map(|entry| (entry.fixed, entry.file.as_path()));
    let losers = resolved.shadowed.iter().filter(|lost| lost.name == name);
    let losers = losers.map(|lost| (lost.fixed, lost.file.as_path()));
    winner
        .chain(losers)
        .find(|(fixed, _)| *fixed)
        .map(|(_, file)| file)
}

/// The refusal to change what only a file has that Servo does not write.
pub(crate) fn refusal(name: &str, scope: ConfigScope, file: &Path) -> McpError {
    let add = format!("mcp add {name} --scope {}", scope.as_str());
    let hint = |add: String| format!("edit that file, or use another definition here: {add}");
    McpError::usage(
        format!(
            "the mcp server {name} is defined in {}, which Servo does not change",
            file.display()
        ),
        hint(format!("servo {add}")),
    )
    .in_session(hint(format!("/{add}")))
}

#[cfg(test)]
mod tests;
