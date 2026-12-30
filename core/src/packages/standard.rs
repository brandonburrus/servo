//! A package in the format of the Agent Plugins specification, 1.0.0 and 1.1.0.
//!
//! Its manifest is closed: an unknown field at the top is reported, and anything else that
//! breaks a rule refuses the package. A server that breaks one is skipped alone.

use std::collections::BTreeMap;
use std::path::Path;

use reqwest::Url;
use serde_json::{Map, Value};

use super::contents::{self, Contents, Format, Http, SKILL_FILE, Stdio, Transport, unreadable};
use super::{PackageError, copilot, files, frontmatter, hooks, names};

pub(super) const MANIFEST: &str = "plugin.json";
const SERVERS: &str = "mcp.json";
const HOOKS: &str = "hooks.json";
const SCHEMAS: &str = "https://agent-plugins.org/schemas/";

/// The fields of the manifest that are text.
const TEXTS: [&str; 8] = [
    "displayName",
    "version",
    "description",
    "homepage",
    "repository",
    "license",
    "privacyPolicyUrl",
    "termsOfServiceUrl",
];

/// The version that the `$schema` of `manifest` names, when Servo knows it.
pub(super) fn version_of(manifest: &str) -> Result<&'static str, String> {
    let manifest = contents::object(manifest)?;
    let schema = manifest.get("$schema").and_then(Value::as_str);
    let schema = schema.ok_or("it has no $schema of the Agent Plugins specification")?;
    ["1.0.0", "1.1.0"]
        .into_iter()
        .find(|version| schema == schema_of(version, "plugin"))
        .ok_or_else(|| format!("Servo does not know its $schema, {schema}"))
}

/// Whether `manifest` is meant for this format, in whatever version. One that is no JSON
/// object could be.
pub(super) fn is_meant(manifest: &str) -> bool {
    let schema = |manifest: Map<String, Value>| {
        let schema = manifest.get("$schema").and_then(Value::as_str);
        schema.is_some_and(|schema| schema.starts_with(SCHEMAS))
    };
    contents::object(manifest).map_or(true, schema)
}

fn schema_of(version: &str, file: &str) -> String {
    format!("{SCHEMAS}{version}/{file}.schema.json")
}

/// Read the package at `root`, whose manifest is of `version`.
pub(super) fn read(root: &Path, manifest: &str, version: &str) -> Result<Contents, PackageError> {
    let refuse = |problem: String| unreadable(MANIFEST, &problem);
    let fields = contents::object(manifest).map_err(refuse)?;
    let name = match fields.get("name") {
        Some(Value::String(name)) if names::is_valid_name(name) => name.clone(),
        Some(Value::String(name)) => {
            return Err(refuse(format!("{name} is not a name the format allows")));
        }
        _ => return Err(refuse("it has no name".to_owned())),
    };
    let mut contents = Contents::new(name, Format::Standard);
    check_fields(&fields, &mut contents).map_err(refuse)?;
    let field = |key| fields.get(key).and_then(Value::as_str).map(str::to_owned);
    contents.version = field("version");
    contents.description = field("description");
    contents.author = contents::author(&fields);

    read_skills(root, &mut contents);
    read_servers(root, version, &mut contents);
    copilot::add_namespace(root, &mut contents);
    read_hooks(root, version, &mut contents);
    // After the others, whose approval goes by their order.
    copilot::add_hooks(root, &mut contents);
    contents.programs_and_dependencies(root);
    // The format has no `bin/` for the shell, so those are files like any others.
    contents.programs.clear();
    Ok(contents)
}

fn check_fields(fields: &Map<String, Value>, contents: &mut Contents) -> Result<(), String> {
    for (key, value) in fields {
        let fits = match key.as_str() {
            "$schema" | "name" => true,
            key if TEXTS.contains(&key) => value.is_string(),
            "author" => value.as_object().is_some_and(|author| {
                author.iter().all(|(key, value)| {
                    ["name", "email", "url"].contains(&key.as_str()) && value.is_string()
                })
            }),
            "keywords" => value
                .as_array()
                .is_some_and(|words| words.iter().all(Value::is_string)),
            "extensions" => value
                .as_object()
                .is_some_and(|extensions| extensions.values().all(Value::is_object)),
            _ => {
                contents.skip(
                    format!("{key} in {MANIFEST}"),
                    "the format has no such field",
                );
                true
            }
        };
        if !fits {
            return Err(format!("{key} is not what the format allows"));
        }
    }
    Ok(())
}

fn read_skills(root: &Path, contents: &mut Contents) {
    for name in files::names_in(root, "skills") {
        let folder = format!("skills/{name}");
        let file = files::join(&folder, SKILL_FILE);
        match files::read_text(root, &file) {
            Ok(None) => {}
            Ok(Some(text)) => contents.skill(&folder, &text),
            Err(problem) => contents.skip(file, problem),
        }
    }
}

/// Refuse a skill that breaks the rules the format has for one.
pub(super) fn check_skill(fields: &Map<String, Value>, folder: &str) -> Result<(), String> {
    match frontmatter::text(fields, "name") {
        None => return Err("it has no name".to_owned()),
        Some(name) if name != folder => {
            return Err(format!("its name is {name} and its folder is {folder}"));
        }
        Some(_) => {}
    }
    match frontmatter::text(fields, "description") {
        None => Err("it has no description".to_owned()),
        Some(text) if text.chars().count() > 1024 => {
            Err("its description is longer than 1024 characters".to_owned())
        }
        Some(_) => Ok(()),
    }
}

/// The object `key` of a file that has it, its own `$schema`, and nothing else.
fn enclosed(
    root: &Path,
    path: &str,
    schema: &str,
    key: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(mut file) = contents::read_object(root, path)? else {
        return Ok(None);
    };
    if file.remove("$schema").as_ref().and_then(Value::as_str) != Some(schema) {
        return Err(format!("its $schema is not {schema}"));
    }
    let Some(Value::Object(inner)) = file.remove(key) else {
        return Err(format!("it has no object called {key}"));
    };
    match file.keys().next() {
        Some(key) => Err(format!("{key} is not a field of it")),
        None => Ok(Some(inner)),
    }
}

fn read_servers(root: &Path, version: &str, contents: &mut Contents) {
    let schema = schema_of(version, "mcp");
    let servers = match enclosed(root, SERVERS, &schema, "mcpServers") {
        Ok(servers) => servers.unwrap_or_default(),
        Err(problem) => return contents.skip(SERVERS, problem),
    };
    for (name, server) in &servers {
        match transport(root, server) {
            Ok(transport) => contents.server(name, transport),
            Err(problem) => contents.skip(format!("the MCP server {name}"), problem),
        }
    }
}

fn transport(root: &Path, server: &Value) -> Result<Transport, String> {
    let server = server.as_object().ok_or("it is not an object")?;
    let kind = server.get("type").and_then(Value::as_str);
    let fields: &[&str] = match kind {
        Some("stdio") => &["type", "command", "args", "env", "cwd", "extensions"],
        Some("streamable-http" | "sse") => &["type", "url", "headers", "extensions"],
        Some(kind) => {
            return Err(format!(
                "its type is {kind}, which the format does not have"
            ));
        }
        None => return Err("it has no type".to_owned()),
    };
    if let Some(key) = server.keys().find(|key| !fields.contains(&key.as_str())) {
        return Err(format!("{key} is not a field of such a server"));
    }
    if kind == Some("stdio") {
        return stdio(root, server).map(Transport::Stdio);
    }
    let url = server.get("url").and_then(Value::as_str);
    let url = url.ok_or("it has no url")?;
    check_url(url)?;
    Ok(Transport::Http(Http {
        url: url.to_owned(),
        headers: headers(server)?,
        sse: kind == Some("sse"),
    }))
}

fn stdio(root: &Path, server: &Map<String, Value>) -> Result<Stdio, String> {
    let command = server.get("command").and_then(Value::as_str);
    let command = command.filter(|command| !command.is_empty());
    let command = command.ok_or("it has no command")?;
    check_command(root, command)?;
    let env = texts(server, "env")?;
    if let Some(name) = env
        .keys()
        .find(|name| *name == "PLUGIN_ROOT" || *name == "PLUGIN_DATA")
    {
        return Err(format!("it sets {name}, which Servo sets"));
    }
    let cwd = match server.get("cwd") {
        None => None,
        Some(Value::String(cwd)) => {
            check_cwd(cwd)?;
            Some(cwd.clone())
        }
        Some(_) => return Err("its cwd is not text".to_owned()),
    };
    Ok(Stdio {
        command: command.to_owned(),
        args: list(server, "args")?,
        env,
        cwd,
    })
}

/// Refuse a command that is neither a name to look for nor a file of the package.
fn check_command(root: &Path, command: &str) -> Result<(), String> {
    if command.starts_with("./") {
        let path = files::path_within(command)?;
        if !root.join(path).is_file() {
            return Err(format!("its program {command} is not in the package"));
        }
    } else if command.contains(['/', '\\']) {
        return Err(format!(
            "its command {command} is no name and does not start with ./"
        ));
    }
    Ok(())
}

/// Where a server may start: in the package, or in its data folder.
fn check_cwd(cwd: &str) -> Result<(), String> {
    let below = ["${PLUGIN_ROOT}", "${PLUGIN_DATA}"]
        .into_iter()
        .find_map(|folder| cwd.strip_prefix(folder))
        .map(|rest| format!(".{rest}"));
    let below = below.unwrap_or_else(|| cwd.to_owned());
    files::path_within(&below)
        .map(drop)
        .map_err(|_| format!("its cwd {cwd} is not a folder of the package"))
}

/// Refuse an address that is not `https`, or that has a login or a fragment in it. A server
/// on this machine may have `http`.
pub(super) fn check_url(url: &str) -> Result<(), String> {
    let parsed =
        Url::parse(url).map_err(|error| format!("its url {url} is no address: {error}"))?;
    let local = parsed.host_str().is_some_and(|host| {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    });
    match parsed.scheme() {
        "https" => {}
        "http" if local => {}
        "http" => return Err(format!("its url {url} is not https")),
        _ => return Err(format!("its url {url} is not http or https")),
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("its url has a login in it".to_owned());
    }
    if parsed.fragment().is_some() {
        return Err(format!("its url {url} has a fragment"));
    }
    Ok(())
}

fn headers(server: &Map<String, Value>) -> Result<BTreeMap<String, String>, String> {
    let headers = texts(server, "headers")?;
    let mut seen = Vec::new();
    for (name, value) in &headers {
        check_header(name, value)?;
        let lower = name.to_ascii_lowercase();
        if seen.contains(&lower) {
            return Err(format!("it has the header {name} twice"));
        }
        seen.push(lower);
    }
    Ok(headers)
}

pub(super) fn check_header(name: &str, value: &str) -> Result<(), String> {
    use reqwest::header::{HeaderName, HeaderValue};
    if HeaderName::from_bytes(name.as_bytes()).is_err() || HeaderValue::from_str(value).is_err() {
        return Err(format!("{name} is not a header that can be sent"));
    }
    Ok(())
}

/// The object of texts at `key`, empty when it is absent.
pub(super) fn texts(
    fields: &Map<String, Value>,
    key: &str,
) -> Result<BTreeMap<String, String>, String> {
    let problem = || format!("its {key} is not an object of texts");
    match fields.get(key) {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(entries)) => entries
            .iter()
            .map(|(name, value)| match value {
                Value::String(value) => Ok((name.clone(), value.clone())),
                _ => Err(problem()),
            })
            .collect(),
        Some(_) => Err(problem()),
    }
}

/// The list of texts at `key`, empty when it is absent.
pub(super) fn list(fields: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let problem = || format!("its {key} is not a list of texts");
    match fields.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| entry.as_str().map(str::to_owned).ok_or_else(problem))
            .collect(),
        Some(_) => Err(problem()),
    }
}

fn read_hooks(root: &Path, version: &str, contents: &mut Contents) {
    if version == "1.0.0" {
        // That version has no hooks, so the file is one like any other.
        return;
    }
    match enclosed(root, HOOKS, &schema_of(version, "hooks"), "hooks") {
        Ok(events) => {
            let check = |command: &str| check_command(root, command);
            hooks::add_standard(contents, &events.unwrap_or_default(), &check);
        }
        Err(problem) => contents.skip(HOOKS, problem),
    }
}
