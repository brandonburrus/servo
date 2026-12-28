//! A package in Claude Code's format, or a folder that has only its layout.
//!
//! The manifest may be `.claude-plugin/plugin.json`, the entry of a list, or both, and it
//! may be missing. Everything it can say about the parts is optional, and a part that it says
//! wrong is skipped alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value};

use super::contents::{
    self, CommandText, Contents, Format, Http, SKILL_FILE, Stdio, Transport, unreadable,
};
use super::standard::{self, NO_HOOKS, texts};
use super::{PackageError, files, names};

pub(super) const MANIFEST: &str = ".claude-plugin/plugin.json";
const SERVERS: &str = ".mcp.json";
const HOOKS: &str = "hooks/hooks.json";

/// The fields with which the entry of a list adds parts to a manifest.
const ADDED_BY_ENTRY: [&str; 6] = [
    "commands",
    "agents",
    "skills",
    "hooks",
    "outputStyles",
    "themes",
];

/// Parts of the format that Servo does not have: the field, the place it is read from
/// without one, and what it is.
const UNKNOWN_PARTS: [(&str, &str, &str); 6] = [
    ("lspServers", ".lsp.json", "the language servers"),
    ("outputStyles", "output-styles", "the output styles"),
    ("themes", "themes", "the themes"),
    ("monitors", "monitors", "the monitors"),
    ("workflows", "workflows", "the workflows"),
    ("channels", "", "the channels"),
];

/// How many folders deep commands and agents are looked for.
const MAX_FOLDERS: usize = 8;
/// The most files of one kind that are looked at.
const MAX_PARTS: usize = 2_000;

/// The variables that Servo fills in for this format.
pub(crate) const OWN_VARIABLES: [&str; 3] = [
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_DATA",
    "CLAUDE_PROJECT_DIR",
];

/// The manifest at `root`, when there is one.
pub(super) fn manifest(root: &Path) -> Result<Option<Map<String, Value>>, PackageError> {
    contents::read_object(root, MANIFEST).map_err(|problem| unreadable(MANIFEST, &problem))
}

/// Read the package at `root`.
pub(super) fn read(
    root: &Path,
    manifest: Option<Map<String, Value>>,
    fallback: &str,
    entry: Option<&Map<String, Value>>,
) -> Result<Contents, PackageError> {
    if manifest.is_none() && entry.is_none() && !has_layout(root) {
        return Err(PackageError::new(
            "there is no Agent Plugin in that folder",
            "name a repository or a folder that has a plugin.json, a .claude-plugin/plugin.json, \
             or a skills folder",
        ));
    }
    let (manifest, added) = joined(manifest, entry)?;
    let written = manifest.get("name").and_then(Value::as_str);
    let name = written.unwrap_or(fallback);
    let name = names::package_name(name).ok_or_else(|| {
        unreadable(
            MANIFEST,
            &format!("{name} cannot be the name of an Agent Plugin"),
        )
    })?;
    let mut contents = Contents::new(name, Format::Claude);
    let text = |key: &str| manifest.get(key).and_then(Value::as_str).map(str::to_owned);
    contents.version = text("version");
    contents.description = text("description");

    let reader = Reader {
        root,
        manifest: &manifest,
        added: &added,
    };
    reader.skills(&mut contents);
    reader.commands(&mut contents);
    reader.agents(&mut contents);
    reader.servers(&mut contents);
    reader.hooks(&mut contents);
    reader.unknown(&mut contents);
    contents.programs_and_dependencies(root);
    Ok(contents)
}

/// Whether the folder holds any part where the format has it.
fn has_layout(root: &Path) -> bool {
    ["skills", "commands", "agents"]
        .iter()
        .any(|folder| root.join(folder).is_dir())
        || [SKILL_FILE, SERVERS]
            .iter()
            .any(|file| root.join(file).is_file())
}

/// The fields of a manifest or an entry.
type Fields = Map<String, Value>;

/// The manifest that counts, and the fields that the entry adds to it.
fn joined(
    manifest: Option<Map<String, Value>>,
    entry: Option<&Map<String, Value>>,
) -> Result<(Fields, Fields), PackageError> {
    let entry = entry.cloned().unwrap_or_default();
    let Some(mut manifest) = manifest else {
        return Ok((entry, Map::new()));
    };
    let strict = entry.get("strict").and_then(Value::as_bool).unwrap_or(true);
    let added: Map<String, Value> = entry
        .iter()
        .filter(|(key, _)| ADDED_BY_ENTRY.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !strict && !added.is_empty() {
        return Err(PackageError::new(
            "the plugin's own manifest and its entry in the list both say what is in it",
            "report it to whoever publishes the list",
        ));
    }
    // The list may describe a plugin that does not describe itself.
    for key in ["name", "version", "description"] {
        if !manifest.contains_key(key)
            && let Some(value) = entry.get(key)
        {
            manifest.insert(key.to_owned(), value.clone());
        }
    }
    Ok((manifest, added))
}

struct Reader<'a> {
    root: &'a Path,
    manifest: &'a Map<String, Value>,
    /// What the entry of the list adds.
    added: &'a Map<String, Value>,
}

impl Reader<'_> {
    /// What the manifest and the entry have at `key`, in that order.
    fn values(&self, key: &str) -> Vec<&Value> {
        [self.manifest, self.added]
            .into_iter()
            .filter_map(|fields| fields.get(key))
            .collect()
    }

    /// The paths that `values` give, skipping what is none.
    fn paths(&self, key: &str, values: &[&Value], contents: &mut Contents) -> Vec<String> {
        let mut paths = Vec::new();
        let entries = values.iter().flat_map(|value| match value {
            Value::Array(entries) => entries.iter().collect(),
            value => vec![*value],
        });
        for entry in entries {
            let path = match entry {
                Value::String(path) => files::path_within(path),
                _ => Err("it is not a path".to_owned()),
            };
            match path {
                Ok(path) if self.root.join(&path).exists() => paths.push(path),
                Ok(path) => contents.skip(format!("{key}: ./{path}"), "it is not in the package"),
                Err(problem) => contents.skip(format!("{key} in the manifest"), problem),
            }
        }
        paths
    }

    fn skills(&self, contents: &mut Contents) {
        let values = self.values("skills");
        let mut folders = Vec::new();
        if self.root.join("skills").is_dir() {
            folders.push("skills".to_owned());
        } else if values.is_empty() {
            // A package that is one skill.
            self.skill("", contents);
        }
        folders.extend(self.paths("skills", &values, contents));
        let mut seen = BTreeSet::new();
        for folder in folders {
            if !seen.insert(folder.clone()) {
                continue;
            }
            if self.root.join(files::join(&folder, SKILL_FILE)).exists() {
                self.skill(&folder, contents);
                continue;
            }
            for name in files::names_in(self.root, &folder) {
                let path = files::join(&folder, &name);
                if seen.insert(path.clone()) {
                    self.skill(&path, contents);
                }
            }
        }
    }

    /// The skill in the folder `path`, when it is one.
    fn skill(&self, path: &str, contents: &mut Contents) {
        let file = files::join(path, SKILL_FILE);
        match files::read_text(self.root, &file) {
            Ok(None) => {}
            Ok(Some(text)) => contents.skill(path, &text),
            Err(problem) => contents.skip(file, problem),
        }
    }

    /// The Markdown files that the paths at `key` lead to, or those in the folder `key`.
    /// Each is with the folders between it and the one it was found from.
    fn markdown(
        &self,
        key: &str,
        values: &[&Value],
        contents: &mut Contents,
    ) -> Vec<(String, Vec<String>)> {
        let paths = match values.is_empty() {
            true => vec![key.to_owned()],
            false => self.paths(key, values, contents),
        };
        let mut found = Vec::new();
        for path in paths {
            if self.root.join(&path).is_dir() {
                self.markdown_below(&path, &mut Vec::new(), &mut found);
            } else if path.ends_with(".md") {
                found.push((path, Vec::new()));
            }
        }
        if found.len() > MAX_PARTS {
            found.truncate(MAX_PARTS);
            contents.skip(
                format!("the {key} after the first {MAX_PARTS}"),
                "a package cannot have more",
            );
        }
        let mut seen = BTreeSet::new();
        found.retain(|(path, _)| seen.insert(path.clone()));
        found
    }

    fn markdown_below(
        &self,
        folder: &str,
        folders: &mut Vec<String>,
        found: &mut Vec<(String, Vec<String>)>,
    ) {
        if folders.len() > MAX_FOLDERS || found.len() > MAX_PARTS {
            return;
        }
        for name in files::names_in(self.root, folder) {
            let path = files::join(folder, &name);
            // A link to a folder above would never end, so links are not followed there.
            let is_folder =
                std::fs::symlink_metadata(self.root.join(&path)).is_ok_and(|meta| meta.is_dir());
            if is_folder {
                folders.push(name);
                self.markdown_below(&path, folders, found);
                folders.pop();
            } else if name.ends_with(".md") {
                found.push((path, folders.clone()));
            }
        }
    }

    fn agents(&self, contents: &mut Contents) {
        for (path, folders) in self.markdown("agents", &self.values("agents"), contents) {
            match files::read_text(self.root, &path) {
                Ok(text) => contents.agent(&path, &folders, &text.unwrap_or_default()),
                Err(problem) => contents.skip(path, problem),
            }
        }
    }

    fn commands(&self, contents: &mut Contents) {
        let values = self.values("commands");
        let (maps, paths): (Vec<&Value>, Vec<&Value>) =
            values.iter().copied().partition(|value| value.is_object());
        if maps.is_empty() || !paths.is_empty() {
            for (path, folders) in self.markdown("commands", &paths, contents) {
                match files::read_text(self.root, &path) {
                    Ok(text) => contents.command_file(&path, &folders, &text.unwrap_or_default()),
                    Err(problem) => contents.skip(path, problem),
                }
            }
        }
        for (name, command) in maps.iter().filter_map(|map| map.as_object()).flatten() {
            if let Err(problem) = self.mapped_command(name, command, contents) {
                contents.skip(format!("the command {name}"), problem);
            }
        }
    }

    /// A command that the manifest writes out, or gives the file of.
    fn mapped_command(
        &self,
        name: &str,
        command: &Value,
        contents: &mut Contents,
    ) -> Result<(), String> {
        let field = |key: &str| command.get(key).and_then(Value::as_str);
        let (from, text) = match (field("source"), field("content")) {
            (Some(source), None) => {
                let path = files::path_within(source)?;
                let text = files::read_text(self.root, &path)?;
                let text = text.ok_or_else(|| format!("{source} is not in the package"))?;
                (CommandText::File(path), text)
            }
            (None, Some(text)) => (CommandText::Inline(text.to_owned()), text.to_owned()),
            _ => return Err("it has to have either a source or a content".to_owned()),
        };
        let what = format!("the command {name}");
        if let Some(added) = contents.command(&what, &[], name, &text, from) {
            let line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
            if let Some(description) = field("description") {
                added.description = Some(line(description));
            }
            if let Some(hint) = field("argumentHint") {
                added.argument_hint = Some(line(hint));
            }
        }
        Ok(())
    }

    fn servers(&self, contents: &mut Contents) {
        let mut servers: BTreeMap<String, Value> = BTreeMap::new();
        match contents::read_object(self.root, SERVERS) {
            Ok(file) => servers.extend(unwrapped(file.unwrap_or_default())),
            Err(problem) => contents.skip(SERVERS, problem),
        }
        let given = match self.manifest.get("mcpServers") {
            Some(Value::Array(entries)) => entries.iter().collect(),
            Some(value) => vec![value],
            None => Vec::new(),
        };
        for value in given {
            match value {
                Value::Object(inline) => servers.extend(unwrapped(inline.clone())),
                Value::String(path) if is_bundle(path) => {
                    contents.skip(path.clone(), "Servo does not load MCP bundles");
                }
                Value::String(path) => {
                    let file = files::path_within(path)
                        .and_then(|path| contents::read_object(self.root, &path));
                    match file {
                        Ok(Some(file)) => servers.extend(unwrapped(file)),
                        Ok(None) => contents.skip(path.clone(), "it is not in the package"),
                        Err(problem) => contents.skip(path.clone(), problem),
                    }
                }
                _ => contents.skip(
                    "mcpServers in the manifest",
                    "it is not a path or an object",
                ),
            }
        }
        for (name, server) in &servers {
            let what = format!("the MCP server {name}");
            match transport(self.root, server) {
                Err(problem) => contents.skip(what, problem),
                Ok((transport, ignored)) => {
                    for key in ignored {
                        contents.skip(format!("{key} of {what}"), "Servo does not read it");
                    }
                    let variables = variables_of(&transport);
                    let before = contents.servers.len();
                    contents.server(name, transport);
                    if contents.servers.len() > before {
                        for (name, has_default) in variables {
                            let known = contents.variables.entry(name).or_insert(true);
                            *known &= has_default;
                        }
                    }
                }
            }
        }
    }

    fn hooks(&self, contents: &mut Contents) {
        let mut events = BTreeSet::new();
        match contents::read_object(self.root, HOOKS) {
            Ok(Some(file)) => {
                if file.contains_key("modules") {
                    contents.skip("the mods", "Servo does not have them");
                }
                events.extend(events_of(&file));
            }
            Ok(None) => {}
            Err(problem) => contents.skip(HOOKS, problem),
        }
        for value in self.values("hooks") {
            let entries = match value {
                Value::Array(entries) => entries.iter().collect(),
                value => vec![value],
            };
            for entry in entries {
                match entry {
                    Value::Object(inline) => events.extend(events_of(inline)),
                    Value::String(path) => {
                        let file = files::path_within(path)
                            .and_then(|path| contents::read_object(self.root, &path));
                        match file {
                            Ok(file) => events.extend(events_of(&file.unwrap_or_default())),
                            Err(problem) => contents.skip(path.clone(), problem),
                        }
                    }
                    _ => {}
                }
            }
        }
        for event in events {
            contents.skip(format!("the {event} hooks"), NO_HOOKS);
        }
    }

    /// Name the parts and fields that Servo has nothing for.
    fn unknown(&self, contents: &mut Contents) {
        for (key, place, what) in UNKNOWN_PARTS {
            let there = !place.is_empty() && self.root.join(place).exists();
            if there || !self.values(key).is_empty() {
                contents.skip(what, "Servo does not have them");
            }
        }
        if self
            .manifest
            .get("userConfig")
            .is_some_and(|it| it != &Value::Object(Map::new()))
        {
            contents.skip(
                "the settings that it asks for",
                "Servo does not ask for them, so parts that need one are left out",
            );
        }
        let names: Vec<String> = self
            .manifest
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|it| {
                it.as_str()
                    .or_else(|| it.get("name").and_then(Value::as_str))
            })
            .map(str::to_owned)
            .collect();
        for name in names {
            contents.skip(
                format!("the plugin {name}, which it needs"),
                "install it yourself if you want it",
            );
        }
    }
}

/// The servers of a file, which may leave out the `mcpServers` around them.
fn unwrapped(mut file: Map<String, Value>) -> Map<String, Value> {
    match file.remove("mcpServers") {
        Some(Value::Object(servers)) => servers,
        Some(_) => Map::new(),
        None => file,
    }
}

fn events_of(file: &Map<String, Value>) -> Vec<String> {
    let events = match file.get("hooks") {
        Some(Value::Object(events)) => events,
        _ => file,
    };
    events
        .iter()
        .filter(|(_, handlers)| handlers.as_array().is_some_and(|it| !it.is_empty()))
        .map(|(event, _)| event.clone())
        .filter(|event| event != "modules")
        .collect()
}

fn is_bundle(path: &str) -> bool {
    path.ends_with(".mcpb") || path.ends_with(".dxt")
}

/// How to reach `server`, and the fields of it that Servo does not read.
fn transport(root: &Path, server: &Value) -> Result<(Transport, Vec<String>), String> {
    let server = server.as_object().ok_or("it is not an object")?;
    if server
        .values()
        .any(|value| value.to_string().contains("${user_config."))
    {
        return Err("it needs a setting that Servo does not ask for".to_owned());
    }
    let kind = match server.get("type") {
        None if server.contains_key("command") => "stdio",
        None => return Err("it has no command and no type".to_owned()),
        Some(Value::String(kind)) => kind.as_str(),
        Some(_) => return Err("its type is not text".to_owned()),
    };
    let (transport, read): (_, &[&str]) = match kind {
        "stdio" => {
            let command = server.get("command").and_then(Value::as_str);
            let command = command.filter(|command| !command.trim().is_empty());
            let command = command.ok_or("it has no command")?;
            // One that a variable is part of can only be looked for once it is filled in.
            let whole = command.starts_with("./") && !command.contains("${");
            if whole && !root.join(files::path_within(command)?).is_file() {
                return Err(format!("its program {command} is not in the package"));
            }
            let cwd = match server.get("cwd") {
                None => None,
                Some(Value::String(cwd)) => Some(cwd.clone()),
                Some(_) => return Err("its cwd is not text".to_owned()),
            };
            let stdio = Stdio {
                command: command.to_owned(),
                args: standard::list(server, "args")?,
                env: texts(server, "env")?,
                cwd,
            };
            (
                Transport::Stdio(stdio),
                &["type", "command", "args", "env", "cwd"],
            )
        }
        "http" | "streamable-http" | "sse" => {
            if server.contains_key("headersHelper") {
                return Err("its headers come from a program, which Servo does not run".to_owned());
            }
            let url = server.get("url").and_then(Value::as_str);
            let url = url.ok_or("it has no url")?;
            let headers = texts(server, "headers")?;
            if !url.contains("${") {
                standard::check_url(url)?;
            }
            for (name, value) in &headers {
                standard::check_header(name, value)?;
            }
            let http = Http {
                url: url.to_owned(),
                headers,
                sse: kind == "sse",
            };
            (Transport::Http(http), &["type", "url", "headers"])
        }
        kind => return Err(format!("Servo does not have the transport {kind}")),
    };
    let ignored = server.keys().filter(|key| !read.contains(&key.as_str()));
    let ignored = ignored.filter(|key| *key != "description").cloned();
    Ok((transport, ignored.collect()))
}

/// The variables in `transport` that are not Servo's own, each with whether it has a default.
fn variables_of(transport: &Transport) -> Vec<(String, bool)> {
    let texts: Vec<&String> = match transport {
        Transport::Stdio(stdio) => [&stdio.command]
            .into_iter()
            .chain(&stdio.args)
            .chain(stdio.env.values())
            .chain(&stdio.cwd)
            .collect(),
        Transport::Http(http) => [&http.url]
            .into_iter()
            .chain(http.headers.values())
            .collect(),
    };
    let found = texts.into_iter().flat_map(|text| placeholders(text));
    found
        .filter(|placeholder| !OWN_VARIABLES.contains(&placeholder.name))
        .map(|placeholder| (placeholder.name.to_owned(), placeholder.default.is_some()))
        .collect()
}

/// A `${NAME}` or `${NAME:-default}` in a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placeholder<'a> {
    pub(crate) name: &'a str,
    pub(crate) default: Option<&'a str>,
    /// Where it starts, and where the text after it does.
    pub(crate) from: usize,
    pub(crate) to: usize,
}

/// The placeholders in `text`, in order. Anything else after a `$` is text.
pub(crate) fn placeholders(text: &str) -> Vec<Placeholder<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find("${").map(|start| at + start) {
        let Some(end) = text[start..].find('}').map(|end| start + end) else {
            break;
        };
        let inner = &text[start + 2..end];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        if is_variable(name) {
            found.push(Placeholder {
                name,
                default,
                from: start,
                to: end + 1,
            });
            at = end + 1;
        } else {
            at = start + 2;
        }
    }
    found
}

/// Whether `name` can be the name of an environment variable.
pub(crate) fn is_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
