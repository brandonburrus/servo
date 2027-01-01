//! A script of the owner's, or of the model's that the owner approved, which prints an item on
//! each line.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{CheckScript, Checked, HostPort, RunItem, Runner, check_variable};

use super::{Found, Known, Missed, Place, Source, TAKEN};
use crate::file::folder;
use crate::words;

const EXAMPLE: &str = "`- check: watch-prices.py`";

/// What the name of a script ends in. Nothing else that Servo keeps beside it does.
const ENDINGS: [&str; 4] = [".py", ".js", ".mjs", ".cjs"];

const NAME_MAX: usize = 64;

/// The longest line that a script prints, and the longest `id` in one.
const LINE_MAX: usize = 16 * 1024;
const ID_MAX: usize = 512;

/// How many items are remembered, and so how many a script may print.
const IDS_MAX: usize = 1_000;

/// The variables that a secret cannot come in, by how they begin, because a script gets them
/// from Servo or a program on the way acts on them.
const TAKEN_NAMES: [&str; 14] = [
    "PATH", "HOME", "LANG", "LC_", "TZ", "TMPDIR", "SERVO_", "NODE_", "PYTHON", "SSL_", "OPENSSL_",
    "LD_", "DYLD_", "MALLOC",
];

/// A check script, as the settings of its automation have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Script {
    pub(crate) file: String,
    /// What it can read besides its own notes, whole.
    pub(crate) reads: Vec<PathBuf>,
    pub(crate) hosts: Vec<String>,
    pub(crate) secrets: Vec<String>,
}

impl Script {
    /// The language it is in, as a surface that colors code knows it.
    pub(crate) fn language(&self) -> &'static str {
        language(&self.file)
    }
}

/// The language of the script `file`.
pub(crate) fn language(file: &str) -> &'static str {
    match file.ends_with(".py") {
        true => "python",
        false => "javascript",
    }
}

/// The scripts of an automation by the names of their files, as the owner approved them.
pub(crate) type Scripts = BTreeMap<String, Approved>;

/// The text of a script, and what runs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Approved {
    pub(crate) text: String,
    pub(crate) runner: Runner,
}

impl Approved {
    /// Whether `other` is the same script, run by the same program. An upgrade of a package
    /// is the same.
    pub(crate) fn is(&self, other: &Self) -> bool {
        self.text == other.text && is_same(&self.runner, &other.runner)
    }
}

/// Whether `new` is the program that `old` was.
pub(crate) fn is_same(old: &Runner, new: &Runner) -> bool {
    let place = |runner: &Runner| match runner.package {
        // The path has the version in it.
        Some(_) => None,
        None => Some(runner.program.clone()),
    };
    old.package == new.package
        && old.sha256 == new.sha256
        && old.args == new.args
        && old.confined == new.confined
        && place(old) == place(new)
}

/// The keys that may stand beside `check`.
pub(super) const BESIDE: [&str; 3] = ["reads", "hosts", "secrets"];

/// Read the script `value`, with what stands beside it in `rest`.
pub(super) fn read(
    value: &Value,
    rest: &mut Map<String, Value>,
    home: Option<&Path>,
) -> Result<Source, String> {
    let said = |why: String| format!("on: check: {why}");
    let Value::String(file) = value else {
        return Err(said(format!(
            "{value} is not the name of a script; write {EXAMPLE}"
        )));
    };
    check_file(file).map_err(said)?;
    let mut list = |key: &str| match rest.remove(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .into_iter()
            .map(|entry| match entry {
                Value::String(text) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
                other => Err(said(format!("{other} in {key} is not text"))),
            })
            .collect::<Result<Vec<_>, _>>(),
        Some(other) => Err(said(format!("{key} is {other}, and must be a list"))),
    };
    let (reads, hosts, names) = (list("reads")?, list("hosts")?, list("secrets")?);
    let reads = reads.iter().map(|path| {
        let read = folder(path, home);
        read.map_err(|why| said(why.replacen("cwd", "a path in reads", 1)))
    });
    let mut variables = BTreeSet::new();
    for name in &names {
        let variable = check_variable(name);
        let plain = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
        let starts = variable.starts_with(|c: char| c.is_ascii_uppercase() || c == '_');
        if !starts || !variable.chars().all(plain) {
            return Err(said(format!("{name} cannot be the name of a secret")));
        }
        let taken = TAKEN_NAMES.iter().any(|taken| match taken.ends_with('_') {
            true => variable.starts_with(taken),
            false => variable == *taken || *taken == "PYTHON" && variable.starts_with(taken),
        });
        if taken || variable.ends_with("_PROXY") {
            return Err(said(format!(
                "the secret {name} would be the variable {variable}, which has a meaning of \
                 its own; store it under another name"
            )));
        }
        if !variables.insert(variable.clone()) {
            return Err(said(format!(
                "two secrets would be the variable {variable}"
            )));
        }
    }
    let hosts = hosts.iter().map(|host| match HostPort::parse(host) {
        Some(read) if matches!(read.port, None | Some(443)) => Ok(read.host),
        Some(_) => Err(said(format!("{host} has a port, and only 443 can be used"))),
        None => Err(said(format!(
            "{host} is not a host, such as api.example.com"
        ))),
    });
    Ok(Source::Script(Script {
        file: file.clone(),
        reads: reads.collect::<Result<_, _>>()?,
        hosts: hosts.collect::<Result<_, _>>()?,
        secrets: names,
    }))
}

/// Whether `file` can name a script: a name without a folder.
fn check_file(file: &str) -> Result<(), String> {
    let allowed = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.');
    if file.contains('/') {
        return Err(format!(
            "{file} is a path; write only the name of the script, which is beside the automation"
        ));
    }
    if file.len() > NAME_MAX || !file.bytes().all(allowed) || file.starts_with(['.', '-']) {
        return Err(format!(
            "{file} cannot be the name of a script, which has 1 to {NAME_MAX} letters, digits, \
             -, _ and ."
        ));
    }
    if !ENDINGS.iter().any(|ending| file.ends_with(ending)) {
        return Err(format!(
            "{file} must be Python or Node, and end in {}",
            ENDINGS.join(", ")
        ));
    }
    Ok(())
}

/// The first line of the script `file` with this `text`, after its `#!`.
pub(crate) fn first_line<'a>(file: &str, text: &'a str) -> Result<&'a str, String> {
    let line = text.lines().next().and_then(|line| line.strip_prefix("#!"));
    line.map(str::trim).ok_or_else(|| {
        format!("{file} must start with a line such as `#!/usr/bin/env python3`, for what runs it")
    })
}

impl Script {
    /// What to run for it, once it was `approved`.
    fn once(&self, place: &Place<'_>, approved: &Approved) -> CheckScript {
        let (text, runner) = (approved.text.as_str(), approved.runner.clone());
        CheckScript::new(place.name, self.file.as_str(), text, runner)
            .with_reads(self.reads.clone())
            .with_hosts(self.hosts.clone())
            .with_secrets(self.secrets.clone())
            .with_trial(place.trial)
    }
}

pub(super) async fn ask(
    place: &Place<'_>,
    script: &Script,
    before: Option<&Known>,
) -> Result<Found, Missed> {
    let file = &script.file;
    let Some(approved) = place.scripts.get(file) else {
        return Err(Missed::Changed(format!("{file} was not approved with it")));
    };
    let failed = |why: String| Missed::Failed {
        why: format!("{file} {why}"),
        said: String::new(),
    };
    let checked = place.host.check(script.once(place, approved)).await;
    let printed = match checked.map_err(|error| failed(format!("did not run: {error}")))? {
        Checked::Printed(printed) => printed,
        Checked::Failed { how, said } => {
            let why = format!("{file} {how}");
            return Err(Missed::Failed { why, said });
        }
        Checked::Offline => return Err(Missed::Offline),
        Checked::Changed(why) => return Err(Missed::Changed(why)),
        _ => {
            return Err(failed(
                "ended in a way that this version does not know".into(),
            ));
        }
    };
    let items = items(&printed).map_err(failed)?;
    let was: &[String] = match before {
        Some(Known::Script(seen)) => seen,
        _ => &[],
    };
    let was_there: BTreeSet<&str> = was.iter().map(String::as_str).collect();
    let is_seen = |item: &RunItem| was_there.contains(item.id.as_str());
    let (seen, mut new): (Vec<_>, Vec<_>) = items.into_iter().partition(is_seen);
    // The rest of them are new again at the next check.
    if before.is_some() && !place.trial {
        new.truncate(TAKEN);
    }

    let there: BTreeSet<&str> = seen.iter().map(|item| item.id.as_str()).collect();
    let gone = was
        .iter()
        .filter(|id| !there.contains(id.as_str()))
        .cloned();
    let mut known: Vec<String> = gone.collect();
    // What it still prints stays the longest, or it would be new again one day.
    known.extend(seen.iter().chain(&new).map(|item| item.id.clone()));
    known.drain(..known.len().saturating_sub(IDS_MAX));
    let found = Found::nothing(Known::Script(known));
    Ok(match before {
        Some(_) => Found {
            items: new,
            seen,
            ..found
        },
        None => Found { seen: new, ..found },
    })
}

/// The items that a script `printed`, each once.
fn items(printed: &str) -> Result<Vec<RunItem>, String> {
    let mut items = Vec::new();
    let mut ids = BTreeSet::new();
    let lines = printed.lines().enumerate();
    for (at, line) in lines.filter(|(_, line)| !line.trim().is_empty()) {
        let at = at + 1;
        if line.len() > LINE_MAX {
            let most = LINE_MAX / 1024;
            return Err(format!("printed a line {at} of more than {most} KiB"));
        }
        let item = item(line).map_err(|why| format!("printed a line {at} that {why}"))?;
        if ids.insert(item.id.clone()) {
            items.push(item);
        }
        if items.len() > IDS_MAX {
            return Err(format!("printed more than {IDS_MAX} items"));
        }
    }
    Ok(items)
}

fn item(line: &str) -> Result<RunItem, String> {
    let Ok(Value::Object(mut said)) = serde_json::from_str(line) else {
        let line: String = line.chars().take(60).collect();
        let line = words::spelled_out(&line);
        return Err(format!("is not a JSON object: {line}"));
    };
    let mut text = |key: &str| match said.remove(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(Value::Number(number)) if key == "id" => Ok(Some(number.to_string())),
        Some(_) => Err(format!("has a \"{key}\" that is not text")),
    };
    let id = text("id")?.ok_or("has no \"id\", which tells an item from the others")?;
    if id.len() > ID_MAX {
        return Err(format!("has an \"id\" of more than {ID_MAX} bytes"));
    }
    let title = text("title")?.ok_or("has no \"title\"")?;
    let mut item = RunItem::new(id, title);
    item.text = text("text")?;
    item.url = text("url")?;
    Ok(item)
}

#[cfg(test)]
mod tests;
