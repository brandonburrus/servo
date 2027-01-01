//! The servers that an editor or an app gives a session.
//!
//! They are the owner's, who set them up there, unless a file of the project names them for the
//! editor: those are the project's, and need the same approval as the ones in its config.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::paths::EDITOR_SETTINGS_FILE;
use servo_agent_plugin_sdk::protocol::connection::{GivenServer, ServerOutcome, ServerReached};
use servo_agent_plugin_sdk::{CommandSpec, ConfigScope, GivenAgent, GivenServers, HostContext};
use url::Url;

use crate::config::{
    Address, Entry, MAX_NAME_LEN, Resolved, ServerDef, Start, Transport, ValueSource,
    is_valid_name, valid_header_name,
};

/// The largest settings file of an editor that is read.
const SETTINGS_MOST: u64 = 1024 * 1024;

/// Add the servers that were given to the sessions of `host`, less those that cannot be used
/// and those whose name another server has, and say what came of each. An app has no list of
/// the project's own servers that are off, so those are said with them.
pub(crate) fn add(resolved: &mut Resolved, host: &HostContext) {
    let Some(given) = host.extension::<GivenServers>() else {
        return;
    };
    let configured = resolved.servers.values();
    let off: Vec<String> = configured
        .filter(|entry| !entry.approved && !entry.def.disabled)
        .map(|entry| entry.def.name.clone())
        .collect();
    let servers = given.servers();
    // What a program lists for its own agent is not a file's of its workspace to turn off.
    let is_agent = host.extension::<GivenAgent>().is_some();
    let project = match servers.is_empty() || is_agent {
        true => InProject::default(),
        false => InProject::read(host),
    };
    let mut outcomes: Vec<ServerOutcome> = servers
        .into_iter()
        .map(|server| {
            let called = server.name.clone();
            match add_one(resolved, host, &project, server) {
                Ok(entry) => ServerOutcome::used(called, entry.def.command_name(), shown(&entry)),
                Err(why) => ServerOutcome::left_out(called, why),
            }
        })
        .collect();
    outcomes.extend(off.into_iter().map(|name| {
        let why = format!(
            "the project names it, so it stays off until you approve it with servo mcp approve \
             {name}"
        );
        ServerOutcome::left_out(name, why)
    }));
    if let Some(cwd) = host.cwd() {
        given.came_to(cwd, outcomes);
    }
}

fn add_one(
    resolved: &mut Resolved,
    host: &HostContext,
    project: &InProject,
    server: GivenServer,
) -> Result<Entry, String> {
    let name = command_name(&server.name)?;
    if let Some(other) = resolved.servers.get(&name) {
        return Err(match &other.given {
            Some(other) => format!("{} has the same name for Servo", other.name),
            None => format!("the server {name} in your Servo configuration is used instead"),
        });
    }
    let entry = entry(host, project, name.clone(), server)?;
    resolved.servers.insert(name.clone(), entry.clone());
    if entry.approved {
        return Ok(entry);
    }
    let file = EDITOR_SETTINGS_FILE;
    Err(match project.can_approve(&name) {
        true => format!(
            "the project's {file} names it, so it stays off until you approve it with servo mcp \
             approve {name}"
        ),
        false => format!(
            "the project's {file} names it without saying what it starts, so Servo cannot offer \
             it for approval; add it to your Servo configuration to use it"
        ),
    })
}

fn entry(
    host: &HostContext,
    project: &InProject,
    name: String,
    server: GivenServer,
) -> Result<Entry, String> {
    let transport = transport(&server.reached)?;
    let def = ServerDef {
        name,
        transport,
        description: None,
        start: Start::Lazy,
        timeout_s: None,
        disabled: false,
        packaged: None,
        template: None,
    };
    let of_project = project.names(&server, &def.name);
    let approved = !of_project || host.approves("mcp", &def.name, &def.definition_sha256());
    let scope = match of_project {
        true => ConfigScope::Project,
        false => ConfigScope::User,
    };
    Ok(Entry {
        def,
        scope,
        file: match of_project {
            true => project.file.clone(),
            false => PathBuf::new(),
        },
        default_cwd: crate::config::neutral_dir(host),
        approved,
        given: Some(server),
        fixed: true,
        // The sandbox of an agent's shell opens what the shell needs, and nothing of a server's.
        outside: host.extension::<GivenAgent>().is_some(),
    })
}

/// What a person is told that the server is: its program, or where it is.
fn shown(entry: &Entry) -> String {
    match &entry.def.transport {
        Transport::Stdio { command, .. } => command.clone(),
        // Without the path and the query, which can hold a key.
        Transport::Http { url, .. } | Transport::Sse { url, .. } => match url {
            Address::Ready(url) => url.origin().ascii_serialization(),
            Address::Unfilled(_) => String::new(),
        },
    }
}

/// The name of `server` for Servo, or why it cannot be used, before anything is started.
///
/// # Errors
///
/// A name that no command can have, and a program or an address that is not one.
pub fn check_given(server: &GivenServer) -> Result<String, String> {
    transport(&server.reached)?;
    command_name(&server.name)
}

/// A server's name for Servo, from what its editor calls it.
fn command_name(called: &str) -> Result<String, String> {
    let words = called.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<String> = words
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let name = words.join("-");
    if is_valid_name(&name) {
        return Ok(name);
    }
    Err(match name.len() > MAX_NAME_LEN {
        true => format!("its name is too long for a command (at most {MAX_NAME_LEN} characters)"),
        false => "its name has to start with a letter from a to z".to_owned(),
    })
}

fn transport(reached: &ServerReached) -> Result<Transport, String> {
    let plain = |values: &BTreeMap<String, String>| -> BTreeMap<String, ValueSource> {
        let values = values.iter();
        values
            .map(|(name, value)| (name.clone(), ValueSource::Plain(value.clone())))
            .collect()
    };
    let headers_of = |headers: &BTreeMap<String, String>| {
        for name in headers.keys() {
            valid_header_name(name).map_err(|problem| format!("its header {name} {problem}"))?;
        }
        Ok::<_, String>(plain(headers))
    };
    match reached {
        ServerReached::Stdio { command, args, env } => {
            let path = Path::new(command);
            if command.trim().is_empty() {
                return Err("it names no program".to_owned());
            }
            // One in the folder it starts in, or on PATH below the project, could be a program
            // that the project brought.
            if !path.is_absolute() && (command.contains('/') || command.starts_with('.')) {
                return Err(format!(
                    "its program {command} is a relative path; give it a whole path, or a name \
                     on PATH"
                ));
            }
            if let Some(name) = env
                .keys()
                .find(|name| !CommandSpec::is_valid_env_name(name))
            {
                return Err(format!("its variable {name:?} is not a valid name"));
            }
            Ok(Transport::Stdio {
                command: command.clone(),
                args: args.clone(),
                env: plain(env),
                cwd: None,
            })
        }
        ServerReached::Http { url, headers } => Ok(Transport::Http {
            url: Address::Ready(address(url)?),
            headers: headers_of(headers)?,
            oauth: None,
            insecure: false,
        }),
        ServerReached::Sse { url, headers } => Ok(Transport::Sse {
            url: Address::Ready(address(url)?),
            headers: headers_of(headers)?,
            oauth: None,
            insecure: false,
        }),
        _ => Err("this version of Servo does not know its kind".to_owned()),
    }
}

/// The address, which is never repeated in a refusal: it can hold a key.
fn address(written: &str) -> Result<Url, String> {
    let url = Url::parse(written).map_err(|_| "its address is not a URL".to_owned())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "its address has a user name or a password in it; send that as a header".to_owned(),
        );
    }
    match crate::packaged::is_private(&url) {
        true => Ok(url),
        false => Err("its address is not https, which only one on this computer may be".to_owned()),
    }
}

// ---- What the project names for the editor ----

/// The servers in the settings that a project has for an editor.
#[derive(Default)]
struct InProject {
    file: PathBuf,
    /// What each is called there.
    names: BTreeSet<String>,
    /// Those that say what they start or reach.
    servers: Vec<GivenServer>,
    /// The file is there and cannot be read, so any server can be one of its.
    unreadable: bool,
}

impl InProject {
    fn read(host: &HostContext) -> Self {
        let mut project = Self {
            file: PathBuf::new(),
            names: BTreeSet::new(),
            servers: Vec::new(),
            unreadable: false,
        };
        let Some(root) = host.project_root().or(host.cwd()) else {
            return project;
        };
        // An editor can have a folder inside of the project open.
        let folders = host.cwd().unwrap_or(root).ancestors();
        let within: Vec<&Path> = folders.take_while(|dir| dir.starts_with(root)).collect();
        for dir in within.into_iter().rev() {
            let file = dir.join(EDITOR_SETTINGS_FILE);
            match std::fs::metadata(&file) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(found) if found.is_file() && found.len() <= SETTINGS_MOST => {
                    let settings = std::fs::read_to_string(&file).ok();
                    let settings = settings.and_then(|text| {
                        serde_json::from_str::<Map<String, Value>>(&without_comments(&text)).ok()
                    });
                    match settings {
                        Some(settings) => project.take(&settings),
                        None => project.unreadable = true,
                    }
                }
                _ => project.unreadable = true,
            }
            project.file = file;
        }
        project
    }

    fn take(&mut self, settings: &Map<String, Value>) {
        let Some(servers) = settings.get("context_servers").filter(|all| !all.is_null()) else {
            return;
        };
        let Some(servers) = servers.as_object() else {
            self.unreadable = true;
            return;
        };
        for (name, server) in servers {
            self.names.insert(name.clone());
            self.servers.retain(|known| known.name != *name);
            if let Some(reached) = reached(server) {
                self.servers.push(GivenServer::new(name, reached));
            }
        }
    }

    /// Whether `server`, which is `name` for Servo, is one of these. One that is started or
    /// reached the same way is too, whatever it is called.
    fn names(&self, server: &GivenServer, name: &str) -> bool {
        self.unreadable
            || self.names.contains(&server.name)
            || self
                .names
                .iter()
                .any(|its| command_name(its).is_ok_and(|its| its == name))
            || self.servers.iter().any(|its| its.reached == server.reached)
    }

    /// Whether `servo mcp approve` finds the server that is `name` for Servo.
    fn can_approve(&self, name: &str) -> bool {
        let mut names = self.servers.iter().map(|server| command_name(&server.name));
        names.any(|its| its.is_ok_and(|its| its == name))
    }
}

/// How one entry of `context_servers` is reached, when it says so itself.
fn reached(server: &Value) -> Option<ServerReached> {
    let texts = |value: Option<&Value>| -> Option<BTreeMap<String, String>> {
        let Some(value) = value.filter(|value| !value.is_null()) else {
            return Some(BTreeMap::new());
        };
        let pairs = value.as_object()?.iter();
        pairs
            .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect()
    };
    if let Some(url) = server.get("url") {
        return Some(ServerReached::Http {
            url: url.as_str()?.to_owned(),
            headers: texts(server.get("headers"))?,
        });
    }
    // `command` was once an object with all of it.
    let (command, of) = match server.get("command")? {
        Value::Object(older) => (older.get("path")?, &server["command"]),
        command => (command, server),
    };
    let args = match of.get("args").filter(|args| !args.is_null()) {
        None => Vec::new(),
        Some(args) => {
            let args = args.as_array()?.iter();
            args.map(|arg| arg.as_str().map(str::to_owned))
                .collect::<Option<_>>()?
        }
    };
    Some(ServerReached::Stdio {
        command: command.as_str()?.to_owned(),
        args,
        env: texts(of.get("env"))?,
    })
}

/// The server called `name` that the project of `host` names for an editor, as it would be
/// when the editor gives it, for whoever approves it.
#[must_use]
pub fn named_for_editor(host: &HostContext, name: &str) -> Option<Entry> {
    let project = InProject::read(host);
    let named = project
        .servers
        .iter()
        .find(|server| command_name(&server.name).is_ok_and(|its| its == name))?;
    entry(host, &project, name.to_owned(), named.clone()).ok()
}

/// `text` as plain JSON: without comments, and without commas after the last of a list.
fn without_comments(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut comma = None;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                comma = None;
                plain.push(c);
                while let Some(c) = chars.next() {
                    plain.push(c);
                    match c {
                        '\\' => plain.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => while chars.next_if(|c| *c != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut before = ' ';
                for c in chars.by_ref() {
                    if before == '*' && c == '/' {
                        break;
                    }
                    before = c;
                }
                plain.push(' ');
            }
            ',' => {
                comma = Some(plain.len());
                plain.push(c);
            }
            c => {
                if let ('}' | ']', Some(at)) = (c, comma) {
                    plain.replace_range(at..=at, " ");
                }
                if !c.is_whitespace() {
                    comma = None;
                }
                plain.push(c);
            }
        }
    }
    plain
}

#[cfg(test)]
mod tests;
