//! What a package holds, whichever format it is written in: the parts that Servo can load,
//! what each would run, and what is skipped and why.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::Sha256Hex;
use servo_agent_plugin_sdk::json::sorted;

use super::hooks::Hook;
use super::{Harness, PackageError, claude, copilot, files, frontmatter, harness, names, standard};

/// The variables that Servo fills in: those of every format, then Claude Code's, then those of
/// GitHub Copilot, which knows the others too.
pub(crate) const OWN_VARIABLES: [&str; 7] = [
    "PLUGIN_ROOT",
    "PLUGIN_DATA",
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_DATA",
    "CLAUDE_PROJECT_DIR",
    "COPILOT_PLUGIN_ROOT",
    "COPILOT_PLUGIN_DATA",
];

/// The formats that a package can be written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Claude Code's, also for a folder with its layout and no manifest.
    Claude,
    /// The Agent Plugins specification's.
    Standard,
    /// GitHub Copilot's own, a manifest without the `$schema` of the specification.
    Copilot,
}

impl Format {
    /// How the record writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Standard => "agent-plugins",
            Self::Copilot => "copilot",
        }
    }

    /// The variables that Servo fills in for it.
    pub(crate) fn own_variables(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &OWN_VARIABLES[..5],
            Self::Standard => &OWN_VARIABLES[..2],
            Self::Copilot => &OWN_VARIABLES,
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        [Self::Claude, Self::Standard, Self::Copilot]
            .into_iter()
            .find(|format| format.as_str() == text)
    }
}

/// A skill, as `<package>:<skill>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    /// Its folder, below the root of the package. Empty for the root itself.
    pub path: String,
    pub description: Option<String>,
}

/// An agent definition, as `<package>:<agent>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    /// Its file, below the root of the package.
    pub path: String,
    pub description: Option<String>,
    /// Whether it was written for GitHub Copilot, whose names of models are its own.
    pub for_copilot: bool,
}

/// A prompt that only the owner sends, as `/<package>:<command>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub text: CommandText,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
}

/// Where the text of a [`Command`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandText {
    /// In a file, below the root of the package.
    File(String),
    /// In the manifest.
    Inline(String),
}

/// An MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    /// As the package writes it.
    pub name: String,
    /// The command it is reached through, `mcp-<package>-<server>`.
    pub command: String,
    pub transport: Transport,
}

/// How a [`Server`] is reached, with every placeholder as the package writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    Stdio(Stdio),
    Http(Http),
}

/// A program on this machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stdio {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Where it starts, when that is not the folder of the package.
    pub cwd: Option<String>,
}

/// A server somewhere else.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Http {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// Whether it speaks the older transport over server-sent events.
    pub sse: bool,
}

/// The npm or Bun packages that a package needs and does not bring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependencies {
    /// The file that pins their versions, in the root of the package.
    pub lockfile: String,
    /// Their names, sorted.
    pub direct: Vec<String>,
}

/// Something that Servo does not load, and why.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Skipped {
    pub what: String,
    pub why: String,
}

/// One part as the owner approves it. A part whose identity is not in the record of an
/// installed package was never shown, and does not load.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Approvable {
    /// `skill`, `command`, `agent`, `mcp`, `hook`, `program`, or `harness`.
    pub kind: &'static str,
    pub name: String,
    /// Over everything that says what it runs.
    pub definition: Sha256Hex,
}

/// Everything that one package holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub name: String,
    pub format: Format,
    pub version: Option<String>,
    pub description: Option<String>,
    /// Who made it, when it says so.
    pub author: Option<String>,
    pub skills: Vec<Skill>,
    pub commands: Vec<Command>,
    pub agents: Vec<Agent>,
    pub servers: Vec<Server>,
    pub hooks: Vec<Hook>,
    /// The plugin for Servo itself.
    pub harness: Option<Harness>,
    /// The programs in `bin/`, which `bash` finds by name.
    pub programs: Vec<String>,
    pub dependencies: Option<Dependencies>,
    /// The variables that the servers name and that are not Servo's to fill in, each with
    /// whether the servers have a default for when it is not given.
    pub variables: BTreeMap<String, bool>,
    pub skipped: Vec<Skipped>,
}

impl Contents {
    pub(super) fn new(name: String, format: Format) -> Self {
        Self {
            name,
            format,
            version: None,
            description: None,
            author: None,
            skills: Vec::new(),
            commands: Vec::new(),
            agents: Vec::new(),
            servers: Vec::new(),
            hooks: Vec::new(),
            harness: None,
            programs: Vec::new(),
            dependencies: None,
            variables: BTreeMap::new(),
            skipped: Vec::new(),
        }
    }

    pub(super) fn skip(&mut self, what: impl Into<String>, why: impl Into<String>) {
        let skipped = Skipped {
            what: what.into(),
            why: why.into(),
        };
        if !self.skipped.contains(&skipped) {
            self.skipped.push(skipped);
        }
    }

    /// [`skip`](Self::skip), before everything that is less to be missed.
    pub(super) fn skip_first(&mut self, what: &str, why: &str) {
        let count = self.skipped.len();
        self.skip(what, why);
        // One that was there already keeps its place.
        if self.skipped.len() > count {
            self.skipped.rotate_right(1);
        }
    }

    /// `parts` below the name of the package.
    fn named(&self, parts: &[String]) -> String {
        format!("{}:{}", self.name, parts.join(":"))
    }

    /// Add the skill in the folder `path`, whose file is `text`.
    pub(super) fn skill(&mut self, path: &str, text: &str) {
        let what = files::join(path, SKILL_FILE);
        let fields = match frontmatter::fields(text) {
            Ok(fields) => fields,
            Err(problem) => return self.skip(what, problem),
        };
        let folder = path.rsplit('/').next().filter(|name| !name.is_empty());
        let given = frontmatter::text(&fields, "name");
        if self.format == Format::Standard
            && let Err(problem) = standard::check_skill(&fields, folder.unwrap_or_default())
        {
            return self.skip(what, problem);
        }
        let written = given.or_else(|| folder.map(str::to_owned));
        let written = written.unwrap_or_else(|| self.name.clone());
        let Some(part) = names::part_name(&written) else {
            return self.skip(what, format!("{written} cannot be a name here"));
        };
        let name = self.named(&[part]);
        if self.skills.iter().any(|skill| skill.name == name) {
            return self.skip(what, format!("another skill is called {name}"));
        }
        self.warn_of_data(&what, text);
        self.skills.push(Skill {
            name,
            path: path.to_owned(),
            description: frontmatter::text(&fields, "description"),
        });
    }

    /// Add the agent in the file `path`, below `folders` of the folder it was found from.
    ///
    /// One `for_copilot` is called what its file is: the name in it is only for display.
    pub(super) fn agent(&mut self, path: &str, folders: &[String], text: &str, for_copilot: bool) {
        let fields = match frontmatter::fields(text) {
            Ok(fields) => fields,
            Err(problem) => return self.skip(path, problem),
        };
        let description = frontmatter::text(&fields, "description");
        if description.is_none() {
            return self.skip(path, "it is no agent, because it has no description");
        }
        let given = frontmatter::text(&fields, "name").filter(|_| !for_copilot);
        let Some(name) = self.nested(folders, given.as_deref().unwrap_or(stem(path))) else {
            return self.skip(path, "its name cannot be one here");
        };
        if self.agents.iter().any(|agent| agent.name == name) {
            return self.skip(path, format!("another agent is called {name}"));
        }
        for key in ["tools", "disallowedTools"] {
            if fields.contains_key(key) {
                self.skip(
                    format!("{key} of the agent {name}"),
                    "Servo does not hold an agent to a list of tools",
                );
            }
        }
        if for_copilot {
            for (key, why) in [
                (
                    "model",
                    "its models have other names, so it gets the one that you use",
                ),
                ("mcp-servers", "Servo does not start a server for one agent"),
                ("hooks", "Servo does not have hooks for one agent"),
            ] {
                if fields.contains_key(key) {
                    self.skip(format!("{key} of the agent {name}"), why);
                }
            }
        }
        self.warn_of_data(path, text);
        self.agents.push(Agent {
            name,
            path: path.to_owned(),
            description,
            for_copilot,
        });
    }

    /// Add the command in the file `path`, below `folders` of the folder it was found from.
    pub(super) fn command_file(&mut self, path: &str, folders: &[String], text: &str) {
        let name = stem(path).to_owned();
        self.command(
            path,
            folders,
            &name,
            text,
            CommandText::File(path.to_owned()),
        );
    }

    /// Add the command `name`, whose text was found at `what`.
    pub(super) fn command(
        &mut self,
        what: &str,
        folders: &[String],
        name: &str,
        text: &str,
        from: CommandText,
    ) -> Option<&mut Command> {
        let fields = match frontmatter::fields(text) {
            Ok(fields) => fields,
            Err(problem) => {
                self.skip(what, problem);
                return None;
            }
        };
        let Some(name) = self.nested(folders, name) else {
            self.skip(what, "its name cannot be one here");
            return None;
        };
        if self.commands.iter().any(|command| command.name == name) {
            self.skip(what, format!("another command is called {name}"));
            return None;
        }
        self.warn_of_data(what, text);
        self.commands.push(Command {
            name,
            text: from,
            description: frontmatter::text(&fields, "description"),
            argument_hint: frontmatter::text(&fields, "argument-hint"),
        });
        self.commands.last_mut()
    }

    /// The name of a part called `last` in `folders`.
    fn nested(&self, folders: &[String], last: &str) -> Option<String> {
        let parts = folders.iter().map(String::as_str).chain([last]);
        let parts: Option<Vec<String>> = parts.map(names::part_name).collect();
        Some(self.named(&parts?))
    }

    fn warn_of_data(&mut self, what: &str, text: &str) {
        if text.contains("PLUGIN_DATA}") {
            self.skip(
                format!("the data folder in {what}"),
                "only the package's own programs can use that folder",
            );
        }
    }

    /// Add a server, or say that its command is taken.
    pub(super) fn server(&mut self, name: &str, transport: Transport) {
        let what = format!("the MCP server {name}");
        let Some(command) = server_command(&self.name, name) else {
            return self.skip(what, "the name of its command would be too long");
        };
        if self.servers.iter().any(|server| server.command == command) {
            return self.skip(what, format!("another server has the command {command}"));
        }
        self.servers.push(Server {
            name: name.to_owned(),
            command,
            transport,
        });
    }

    /// The programs in `bin/`, and the packages of `package.json`.
    pub(super) fn programs_and_dependencies(&mut self, root: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        for name in files::names_in(root, BIN_DIR) {
            let meta = std::fs::metadata(root.join(BIN_DIR).join(&name));
            if meta.is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0) {
                self.programs.push(name);
            }
        }
        match super::node::needed(root) {
            Ok(needed) => self.dependencies = needed,
            Err(why) => self.skip("the packages in package.json", why),
        }
    }

    /// Whether nothing in it can be loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
            && self.commands.is_empty()
            && self.agents.is_empty()
            && self.servers.is_empty()
            && self.hooks.is_empty()
            && self.programs.is_empty()
            && self.harness.is_none()
    }

    /// Every part, as the owner approves it.
    #[must_use]
    pub fn approvable(&self) -> Vec<Approvable> {
        let part = |kind, name: &str, definition: Value| Approvable {
            kind,
            name: name.to_owned(),
            definition: crate::hash::sha256_hex(sorted(definition).to_string().as_bytes()),
        };
        let skills = self.skills.iter();
        let agents = self.agents.iter();
        let commands = self.commands.iter();
        let mut parts: Vec<Approvable> = skills
            .map(|skill| part("skill", &skill.name, json!(skill.path)))
            .chain(agents.map(|agent| part("agent", &agent.name, json!(agent.path))))
            .chain(commands.map(|command| {
                let text = match &command.text {
                    CommandText::File(path) => json!({ "file": path }),
                    CommandText::Inline(text) => json!({ "text": text }),
                };
                part("command", &command.name, text)
            }))
            .collect();
        parts.extend(self.servers.iter().map(|server| {
            let runs = match &server.transport {
                Transport::Stdio(stdio) => json!({
                    "command": stdio.command,
                    "args": stdio.args,
                    "env": stdio.env,
                    "cwd": stdio.cwd,
                }),
                Transport::Http(http) => json!({
                    "url": http.url,
                    "headers": http.headers,
                    "sse": http.sse,
                }),
            };
            part("mcp", &server.command, runs)
        }));
        parts.extend(
            (self.hook_names().into_iter().zip(&self.hooks))
                .map(|(name, hook)| part("hook", &name, hook.definition())),
        );
        parts.extend(
            self.programs
                .iter()
                .map(|name| part("program", name, json!(name))),
        );
        let harness = self.harness.iter();
        parts.extend(harness.map(|it| part(HARNESS, &self.name, it.definition())));
        parts
    }

    /// A name for each hook, by its event and its place among those of that event.
    fn hook_names(&self) -> Vec<String> {
        let mut counts = BTreeMap::new();
        let hooks = self.hooks.iter();
        hooks
            .map(|hook| {
                let count = counts.entry(hook.event).or_insert(0);
                *count += 1;
                format!("{} {count}", hook.event.as_str())
            })
            .collect()
    }

    /// Leave out each part that `approved` says no to, and answer how many that were.
    pub(crate) fn keep_only(&mut self, approved: impl Fn(&Approvable) -> bool) -> usize {
        let parts = self.approvable();
        let missing: BTreeSet<(&str, &str)> = parts
            .iter()
            .filter(|part| !approved(part))
            .map(|part| (part.kind, part.name.as_str()))
            .collect();
        let keeps = |kind: &str, name: &str| !missing.contains(&(kind, name));
        self.skills.retain(|it| keeps("skill", &it.name));
        self.agents.retain(|it| keeps("agent", &it.name));
        self.commands.retain(|it| keeps("command", &it.name));
        self.servers.retain(|it| keeps("mcp", &it.command));
        self.programs.retain(|name| keeps("program", name));
        if !keeps(HARNESS, &self.name) {
            self.harness = None;
        }
        let mut names = self.hook_names().into_iter();
        self.hooks
            .retain(|_| names.next().is_some_and(|name| keeps("hook", &name)));
        missing.len()
    }
}

/// The kind of a plugin for Servo itself.
pub(super) const HARNESS: &str = "harness";
/// The file that makes a folder a skill.
pub(super) const SKILL_FILE: &str = "SKILL.md";
/// Where the programs are that `bash` finds.
pub(crate) const BIN_DIR: &str = "bin";

/// The longest name of a command on `PATH` that belongs to a package's server.
const COMMAND_MAX: usize = 64;

/// The command of the server `name` of `package`: `mcp-<package>` when both are called the
/// same.
fn server_command(package: &str, name: &str) -> Option<String> {
    let package = names::command_part(package)?;
    let name = names::command_part(name)?;
    let command = match name == package {
        true => format!("mcp-{package}"),
        false => format!("mcp-{package}-{name}"),
    };
    (command.len() <= COMMAND_MAX).then_some(command)
}

/// The name of a Markdown file without what tells its kind.
fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = name.strip_suffix(".md").unwrap_or(name);
    name.strip_suffix(".agent").unwrap_or(name)
}

/// Read the package at `root`, a copy that [`files`] wrote.
///
/// `fallback` names one that has no name of its own. `entry` is what the list that led here
/// says of it.
pub(super) fn read(
    root: &Path,
    fallback: &str,
    entry: Option<&Map<String, Value>>,
) -> Result<Contents, PackageError> {
    let manifest = harness::manifest(root);
    let own = manifest.as_ref().ok().and_then(Option::as_ref);
    let mut contents = read_parts(root, fallback, entry, own)?;
    match own.map(|manifest| harness::of_package(root, &contents.name, manifest)) {
        None => {}
        Some(Ok(found)) => {
            for name in &found.env {
                contents.variables.entry(name.clone()).or_insert(false);
            }
            contents.harness = Some(found);
        }
        Some(Err(why)) => contents.skip_first("the plugin for Servo itself", &why),
    }
    Ok(contents)
}

/// Everything in it but the plugin for Servo itself, whose `package.json` is `own`.
fn read_parts(
    root: &Path,
    fallback: &str,
    entry: Option<&Map<String, Value>>,
    own: Option<&Map<String, Value>>,
) -> Result<Contents, PackageError> {
    let mut passed_over = None;
    if let Some(written) = files::read_text(root, standard::MANIFEST)
        .map_err(|problem| unreadable(standard::MANIFEST, &problem))?
    {
        match standard::version_of(&written) {
            Ok(version) => return standard::read(root, &written, version),
            Err(problem) => passed_over = Some(problem),
        }
    }
    let claude_manifest = claude::manifest(root)?;
    // Where a package has both, the parts are the same and Claude Code's rules are known better.
    if claude_manifest.is_none()
        && let Some((place, manifest)) = copilot::manifest(root)?
    {
        return copilot::read(root, place, manifest, fallback, entry);
    }
    if let Some(problem) = &passed_over
        && claude_manifest.is_none()
        && entry.is_none()
    {
        return Err(unreadable(standard::MANIFEST, problem));
    }
    // Without a manifest of its own it is called what its package.json calls it.
    let claude_manifest = claude_manifest.or_else(|| own.map(harness::described));
    let mut contents = claude::read(root, claude_manifest, fallback, entry)?;
    if let Some(problem) = passed_over {
        contents.skip(standard::MANIFEST, problem);
    }
    Ok(contents)
}

pub(super) fn unreadable(path: &str, problem: &str) -> PackageError {
    PackageError::new(
        format!("the package cannot be installed: {path}: {problem}"),
        "report it to whoever publishes the package",
    )
}

/// The JSON object in the file `path`, or `None` when there is no such file.
pub(super) fn read_object(root: &Path, path: &str) -> Result<Option<Map<String, Value>>, String> {
    let Some(text) = files::read_text(root, path)? else {
        return Ok(None);
    };
    object(&text).map(Some)
}

pub(super) fn object(text: &str) -> Result<Map<String, Value>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match serde_json::from_str(text) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err("it is not a JSON object".to_owned()),
        Err(error) => Err(format!("it is not valid JSON: {error}")),
    }
}

/// Who `fields` of a manifest or a list say made the package: a name, or an object that has
/// one.
pub(super) fn author(fields: &Map<String, Value>) -> Option<String> {
    let author = match fields.get("author")? {
        Value::Object(author) => author.get("name")?,
        author => author,
    };
    let words: Vec<&str> = author.as_str()?.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}

#[cfg(test)]
mod tests;
