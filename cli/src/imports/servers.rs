//! An MCP server as each tool writes it, as an entry of `mcp.servers`.

use std::path::Path;

use serde_json::{Map, Value, json};
use servo_agent_plugin_mcp::parse_server;
use servo_agent_plugin_sdk::SecretValue;
use servo_agent_plugin_sdk::packages::{is_variable, placeholders};
use servo_agent_plugin_sdk::redaction::PatternRedactor;

use super::Tool;

/// A server that can be copied.
#[derive(Clone, Debug)]
pub(super) struct Server {
    /// What it is called in Servo.
    pub(super) name: String,
    /// Its entry, where each of `keys` is still to be named.
    entry: Map<String, Value>,
    keys: Vec<Key>,
    /// Whether it is switched off there.
    pub(super) off: bool,
    /// What a person should know of it, such as what Servo does not read.
    pub(super) notes: Vec<String>,
    /// Whether only some of its tools are used there, which Servo cannot do.
    pub(super) limited: bool,
}

/// A value that goes to the keychain, and which part of the entry names it.
#[derive(Clone, Debug)]
struct Key {
    block: &'static str,
    name: String,
    value: SecretValue,
}

/// One that is not copied: its name there, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refused {
    pub(super) name: String,
    pub(super) why: String,
}

impl Server {
    pub(super) fn keys(&self) -> usize {
        self.keys.len()
    }

    /// The entry for the config with the name of a stored secret in place of each key, and
    /// the values to store. `taken` says which names are in use.
    pub(super) fn entry(
        &self,
        mut taken: impl FnMut(&str) -> bool,
    ) -> (Value, Vec<(String, SecretValue)>) {
        let mut entry = self.entry.clone();
        let mut stored: Vec<(String, SecretValue)> = Vec::new();
        for key in &self.keys {
            let base = format!("{}/{}", self.name, secret_word(&key.name));
            let names = (1..).map(|count| match count {
                1 => base.clone(),
                _ => format!("{base}-{count}"),
            });
            let mut free = names
                .filter(|name| !taken(name) && !stored.iter().any(|(stored, _)| stored == name));
            let name = free.next().expect("there is always another number");
            let block = entry
                .entry(key.block)
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(block) = block {
                block.insert(key.name.clone(), json!({ "secret": name }));
            }
            stored.push((name, key.value.clone()));
        }
        (Value::Object(entry), stored)
    }

    /// The entry without any key, to compare it with what another tool or an earlier import
    /// has.
    pub(super) fn shape(&self) -> Value {
        self.entry(|_| false).0
    }

    /// Whether `other` is the same server: the same command, or the same address.
    pub(super) fn is_same(&self, other: &Self) -> bool {
        let same = |key: &str| self.entry.get(key) == other.entry.get(key);
        self.name == other.name && same("command") && same("args") && same("url")
    }

    /// The program or the address, for a person.
    pub(super) fn target(&self) -> String {
        let text = |key: &str| self.entry.get(key).and_then(Value::as_str);
        if let Some(url) = text("url") {
            return url.to_owned();
        }
        let args = self.entry.get("args").and_then(Value::as_array);
        let args = args.into_iter().flatten().filter_map(Value::as_str);
        let words: Vec<&str> = text("command").into_iter().chain(args).collect();
        words.join(" ")
    }
}

/// `name` as a part of a secret's name.
fn secret_word(name: &str) -> String {
    let part = |c: char| match c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
        true => c.to_ascii_lowercase(),
        false => '-',
    };
    name.chars().map(part).collect()
}

/// The servers of `written`, which are by name, as `tool` means them.
pub(super) fn all(
    tool: Tool,
    written: &Map<String, Value>,
    home: &Path,
) -> (Vec<Server>, Vec<Refused>) {
    let mut servers: Vec<Server> = Vec::new();
    let mut refused = Vec::new();
    for (name, server) in written {
        let called = servo_agent_plugin_mcp::command_name(name);
        let read = match servers.iter().any(|server| server.name == called) {
            true => Err(format!("another server there is also called {called}")),
            false => Reading { tool, home }.server(&called, server),
        };
        match read {
            Ok(server) => servers.push(server),
            Err(why) => refused.push(Refused {
                name: name.clone(),
                why,
            }),
        }
    }
    (servers, refused)
}

struct Reading<'a> {
    tool: Tool,
    home: &'a Path,
}

type Read<T> = Result<T, String>;

impl Reading<'_> {
    fn server(&self, name: &str, written: &Value) -> Read<Server> {
        let fields = written.as_object().ok_or("it is not an object")?;
        let mut left = fields.clone();
        let mut take = |key: &str| left.remove(key).filter(|value| !value.is_null());
        let kind = take("type").or_else(|| take("transport"));
        let kind = kind.as_ref().and_then(Value::as_str);
        let url = take("url");
        let kind = match (kind, &url) {
            (Some("stdio" | "local"), _) | (None, None) => "stdio",
            (Some("http" | "streamable-http" | "remote"), _) | (None, Some(_)) => "http",
            (Some("sse"), _) => "sse",
            (Some(other), _) => return Err(format!("Servo does not have the transport {other}")),
        };
        let mut entry = Map::new();
        let mut keys = Vec::new();
        let mut notes = Vec::new();
        if kind == "stdio" {
            self.program(&mut take, &mut entry, &mut keys)?;
        } else {
            entry.insert("type".to_owned(), json!(kind));
            let url = text(url.as_ref()).ok_or("its address is not text")?;
            let url = self.filled(&url)?;
            if has_key(&url) {
                return Err("its address has what looks like a key".to_owned());
            }
            if is_loopback(&url) {
                entry.insert("insecure".to_owned(), json!(true));
            }
            entry.insert("url".to_owned(), json!(url));
            self.remote(&mut take, &mut entry, &mut keys)?;
        }
        if let Some(seconds) = self.timeout(&mut take)? {
            entry.insert("timeout_s".to_owned(), json!(seconds));
        }
        let off = take("disabled") == Some(json!(true)) || take("enabled") == Some(json!(false));
        let limited = self.limited(&mut take);
        if let Some(description) = take("description").as_ref().and_then(Value::as_str) {
            // It is one line of the index there is no other place for, and has a limit.
            if (1..=60).contains(&description.split_whitespace().count()) {
                entry.insert("description".to_owned(), json!(description));
            }
        }
        // Whatever they say, they say it of the tool they are written for.
        for quiet in ["name", "headersHelper", "http_headers_helper"] {
            if let Some(value) = take(quiet)
                && quiet != "name"
                && !value.is_null()
            {
                let why = "its headers come from a program, which Servo does not run";
                return Err(why.to_owned());
            }
        }
        if !left.is_empty() {
            let names: Vec<&str> = left.keys().map(String::as_str).collect();
            notes.push(format!("Servo does not read {}.", names.join(", ")));
        }
        let server = Server {
            name: name.to_owned(),
            entry,
            keys,
            off,
            notes,
            limited,
        };
        parse_server(name, &server.shape(), "").map_err(|error| {
            // The path of the key is one of a file that does not have it yet.
            let said = error.problem().trim_start_matches(": ");
            said.replace(&format!("mcp.servers.{name}."), "its ")
        })?;
        Ok(server)
    }

    /// The command, its arguments, and its environment.
    fn program(
        &self,
        take: &mut impl FnMut(&str) -> Option<Value>,
        entry: &mut Map<String, Value>,
        keys: &mut Vec<Key>,
    ) -> Read<()> {
        let mut words = match take("command") {
            Some(Value::Array(words)) => words,
            Some(command) => vec![command],
            None => return Err("it has no command".to_owned()),
        };
        if let Some(args) = take("args") {
            let Value::Array(args) = args else {
                return Err("its args are not a list".to_owned());
            };
            words.extend(args);
        }
        let words = words.iter().map(|word| {
            let word = text(Some(word)).ok_or("its command is not text")?;
            Ok(self.at_home(self.filled(&word)?))
        });
        let words: Vec<String> = words.collect::<Read<_>>()?;
        if holds_key(&words) {
            return Err("its arguments have what looks like a key".to_owned());
        }
        let (command, args) = words.split_first().ok_or("it has no command")?;
        if command.contains('/') && !command.starts_with(['/', '$']) {
            let why = "its command is relative to the folder that the other tool runs in";
            return Err(why.to_owned());
        }
        entry.insert("command".to_owned(), json!(command));
        if !args.is_empty() {
            entry.insert("args".to_owned(), json!(args));
        }
        if let Some(cwd) = take("cwd") {
            let cwd = text(Some(&cwd)).ok_or("its cwd is not text")?;
            let cwd = self.at_home(self.filled(&cwd)?);
            if !Path::new(&cwd).is_absolute() || !placeholders(&cwd).is_empty() {
                return Err("its cwd is not a whole path".to_owned());
            }
            entry.insert("cwd".to_owned(), json!(cwd));
        }
        if take("envFile").is_some() {
            return Err("its variables are in a file, which Servo does not read".to_owned());
        }
        for block in ["env", "environment"] {
            if let Some(env) = take(block) {
                self.values("env", &env, entry, keys)?;
            }
        }
        // The names of variables that Codex passes on. Servo's servers have them already.
        if let Some(names) = take("env_vars") {
            for name in names.as_array().into_iter().flatten() {
                let from = name.get("source").and_then(Value::as_str);
                if from.is_some_and(|source| source != "local") {
                    return Err("its variables come from another machine".to_owned());
                }
            }
        }
        if take("environment_id").is_some() {
            return Err("it runs on another machine".to_owned());
        }
        Ok(())
    }

    /// The headers and the sign-in of a server at an address.
    fn remote(
        &self,
        take: &mut impl FnMut(&str) -> Option<Value>,
        entry: &mut Map<String, Value>,
        keys: &mut Vec<Key>,
    ) -> Read<()> {
        for block in ["headers", "http_headers"] {
            if let Some(headers) = take(block) {
                self.values("headers", &headers, entry, keys)?;
            }
        }
        let mut named = Map::new();
        if let Some(variables) = take("env_http_headers") {
            for (header, variable) in variables.as_object().into_iter().flatten() {
                named.insert(header.clone(), json!(variable_of(variable, "")?));
            }
        }
        if let Some(variable) = take("bearer_token_env_var") {
            let value = variable_of(&variable, "Bearer ")?;
            named.insert("Authorization".to_owned(), json!(value));
        }
        if let Some(token) = take("bearer_token") {
            let token = text(Some(&token)).ok_or("its token is not text")?;
            let headers = json!({ "Authorization": format!("Bearer {token}") });
            self.values("headers", &headers, entry, keys)?;
        }
        if !named.is_empty() {
            let headers = entry
                .entry("headers")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(headers) = headers {
                headers.extend(named);
            }
        }
        let scopes = take("scopes");
        let oauth = match take("oauth").or_else(|| take("auth")) {
            None | Some(Value::Bool(_)) => Map::new(),
            Some(Value::Object(oauth)) => oauth,
            Some(_) => return Err("Servo cannot read its sign-in".to_owned()),
        };
        let mut own = Map::new();
        for (key, value) in oauth {
            match key.as_str() {
                "clientId" | "client_id" | "CLIENT_ID" => {
                    let id = text(Some(&value)).ok_or("its client id is not text")?;
                    own.insert("client_id".to_owned(), json!(self.filled(&id)?));
                }
                "callbackPort" | "callback_port" => {
                    own.insert("callback_port".to_owned(), value);
                }
                "scope" | "scopes" => {
                    own.insert("scopes".to_owned(), scope_list(value));
                }
                "clientSecret" | "client_secret" | "CLIENT_SECRET" => {
                    return Err("its sign-in has a secret of a client".to_owned());
                }
                _ => return Err(format!("Servo cannot read {key} of its sign-in")),
            }
        }
        if let Some(scopes) = scopes {
            own.insert("scopes".to_owned(), scope_list(scopes));
        }
        if !own.is_empty() {
            entry.insert("oauth".to_owned(), Value::Object(own));
        }
        Ok(())
    }

    /// The variables or headers of `written`. One that is written out goes to `keys`,
    /// whatever its name says.
    fn values(
        &self,
        block: &'static str,
        written: &Value,
        entry: &mut Map<String, Value>,
        keys: &mut Vec<Key>,
    ) -> Read<()> {
        let what = if block == "env" { "env" } else { "headers" };
        let values = written
            .as_object()
            .ok_or_else(|| format!("its {what} is not an object"))?;
        for (name, value) in values {
            let value = text(Some(value)).ok_or_else(|| format!("{name} in its {what} is odd"))?;
            let filled = self.filled(&value)?;
            let found = placeholders(&filled);
            if !filled.is_empty() && found.is_empty() {
                if filled.chars().any(char::is_control) {
                    return Err(format!("{name} has more than one line"));
                }
                keys.push(Key {
                    block,
                    name: name.clone(),
                    value: SecretValue::new(filled),
                });
                continue;
            }
            // What is around the variables, and what stands in for one, is written out too.
            let mut around = String::new();
            let mut at = 0;
            for placeholder in &found {
                around.push_str(&filled[at..placeholder.from]);
                around.push(' ');
                around.push_str(placeholder.default.unwrap_or_default());
                at = placeholder.to;
            }
            around.push_str(&filled[at..]);
            if has_key(&around) {
                return Err(format!(
                    "{name} has what looks like a key beside a variable"
                ));
            }
            drop(found);
            let block = entry
                .entry(block)
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(block) = block {
                block.insert(name.clone(), json!(filled));
            }
        }
        Ok(())
    }

    fn timeout(&self, take: &mut impl FnMut(&str) -> Option<Value>) -> Read<Option<u64>> {
        let odd = || "its timeout is not a number above zero".to_owned();
        let whole = |value: &Value, per_second: f64| {
            let seconds = value
                .as_f64()
                .filter(|value| *value > 0.0)
                .ok_or_else(odd)?;
            Ok(Some((seconds / per_second).ceil() as u64))
        };
        match (self.tool, take("timeout"), take("tool_timeout_sec")) {
            (Tool::Codex, _, Some(seconds)) => whole(&seconds, 1.0),
            (Tool::Pi, Some(seconds), _) => whole(&seconds, 1.0),
            // It has one for each part of the work, and Servo has one for a call.
            (Tool::OpenCode, Some(Value::Object(parts)), _) => match parts.get("execution") {
                Some(milliseconds) => whole(milliseconds, 1000.0),
                None => Ok(None),
            },
            (_, Some(milliseconds), _) => whole(&milliseconds, 1000.0),
            (_, None, _) => Ok(None),
        }
    }

    /// Whether only some of its tools may be used there.
    fn limited(&self, take: &mut impl FnMut(&str) -> Option<Value>) -> bool {
        let every = |value: &Value| {
            let names = value.as_array();
            names.is_some_and(|names| names.iter().any(|name| name == "*"))
        };
        let only = ["tools", "enabled_tools", "includeTools"];
        let mut limited = false;
        for key in only {
            limited |= take(key).is_some_and(|names| !every(&names));
        }
        for key in ["disabled_tools", "excludeTools"] {
            let names = take(key);
            limited |= names.is_some_and(|names| names.as_array().is_some_and(|n| !n.is_empty()));
        }
        limited
    }

    /// `text` with the home folder in place of a leading `~`, where the tool reads it so.
    fn at_home(&self, text: String) -> String {
        match text.strip_prefix("~/") {
            Some(rest) if self.tool == Tool::Pi => self.home.join(rest).display().to_string(),
            _ => text,
        }
    }

    /// `text` with the variables of the tool as Servo writes them.
    fn filled(&self, text: &str) -> Read<String> {
        let literal = || match placeholders(text).first() {
            None => Ok(text.to_owned()),
            Some(it) => Err(format!(
                "it has ${{{}}}, which only Servo would fill in",
                it.name
            )),
        };
        match self.tool {
            Tool::Claude => braces(text, |inner| match inner.split_once(":-") {
                Some((name, _)) if is_variable(name) => Some(format!("${{{inner}}}")),
                None if is_variable(inner) => Some(format!("${{{inner}}}")),
                _ => None,
            }),
            Tool::Copilot => {
                let braced = braces(text, |inner| {
                    is_variable(inner).then(|| format!("${{{inner}}}"))
                })?;
                Ok(dollars(&braced))
            }
            Tool::Cursor => braces(text, |inner| match inner.strip_prefix("env:") {
                Some(name) if is_variable(name) => Some(format!("${{{name}}}")),
                None if inner == "userHome" => Some(self.home.display().to_string()),
                None if inner == "pathSeparator" || inner == "/" => Some("/".to_owned()),
                _ => None,
            }),
            Tool::Codex => literal(),
            Tool::OpenCode => {
                literal()?;
                open_code(text)
            }
            Tool::Pi if text.starts_with('!') => {
                Err("a value of it comes from a command, which Servo does not run".to_owned())
            }
            Tool::Pi => braces(text, |inner| {
                is_variable(inner).then(|| format!("${{{inner}}}"))
            }),
        }
    }
}

/// `text` with every `${…}` replaced by what `means` says of its inside. One that means
/// nothing in Servo is an error.
fn braces(text: &str, means: impl Fn(&str) -> Option<String>) -> Read<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        let inner = &rest[start + 2..start + length];
        // What stands in for a variable can be a key, so it is not said.
        let shown = inner.split(":-").next().unwrap_or_default();
        let meant = means(inner)
            .ok_or_else(|| format!("it has ${{{shown}}}, which Servo cannot fill in"))?;
        out.push_str(&rest[..start]);
        out.push_str(&meant);
        rest = &rest[start + length + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `text` with each `$NAME` as `${NAME}`.
fn dollars(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        let after = &rest[start + 1..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        out.push_str(&rest[..start]);
        match is_variable(&after[..end]) {
            true => {
                out.push_str(&format!("${{{}}}", &after[..end]));
                rest = &after[end..];
            }
            false => {
                out.push('$');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` with each `{env:NAME}` as `${NAME}`.
fn open_code(text: &str) -> Read<String> {
    if text.contains("{file:") {
        return Err("a value of it comes from a file, which Servo does not read".to_owned());
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{env:") {
        let inner = &rest[start + 5..];
        let Some(end) = inner.find('}').filter(|&end| is_variable(&inner[..end])) else {
            return Err("it has an {env:} that names no variable".to_owned());
        };
        out.push_str(&rest[..start]);
        out.push_str(&format!("${{{}}}", &inner[..end]));
        rest = &inner[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn variable_of(value: &Value, before: &str) -> Read<String> {
    let name = value.as_str().filter(|name| is_variable(name));
    let name = name.ok_or("it names no variable where one belongs")?;
    Ok(format!("{before}${{{name}}}"))
}

fn scope_list(value: Value) -> Value {
    match value {
        Value::String(scopes) => json!(scopes.split_whitespace().collect::<Vec<_>>()),
        value => value,
    }
}

/// A text, or a number or a yes or no as a text.
fn text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(yes) => Some(yes.to_string()),
        _ => None,
    }
}

fn is_loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let named = |name: &str| host == name || host.starts_with(&format!("{name}:"));
    ["localhost", "127.0.0.1", "[::1]"].into_iter().any(named)
}

/// Whether `name`, of a flag or a part of an address, says that its value is a key.
fn names_key(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let words = [
        "key",
        "token",
        "secret",
        "passw",
        "auth",
        "credential",
        "bearer",
    ];
    words.iter().any(|word| name.contains(word))
}

/// Whether what `value` has beside its variables is anything.
fn is_written_out(value: &str) -> bool {
    !value.is_empty() && !value.starts_with("${")
}

fn has_key(text: &str) -> bool {
    let known = PatternRedactor::default();
    let in_query = text.split_once('?').is_some_and(|(_, query)| {
        let mut parts = query.split('&').filter_map(|part| part.split_once('='));
        parts.any(|(name, value)| names_key(name) && is_written_out(value))
    });
    in_query || known.redact_without_notice(text, &[]).is_some()
}

/// Whether one of `words`, a command line, has a key in it.
fn holds_key(words: &[String]) -> bool {
    let mut after_flag = false;
    for word in words {
        let flag = word.starts_with('-');
        let (name, value) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (word.as_str(), None),
        };
        let named = names_key(name) && value.is_some_and(is_written_out);
        // A header is written `Name: value`.
        let header = word
            .split_once(": ")
            .is_some_and(|(name, value)| names_key(name) && is_written_out(value.trim()));
        if named || header || has_key(word) || (after_flag && !flag && is_written_out(word)) {
            return true;
        }
        let elsewhere = name.contains("env") || name.contains("file");
        after_flag = flag && value.is_none() && names_key(name) && !elsewhere;
    }
    false
}

#[cfg(test)]
mod tests;
