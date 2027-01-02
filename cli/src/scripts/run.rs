//! The files of editors and agents, whose commands go to the shell as they are.

use serde_json::{Map, Value};

use super::tools::{at, json, text, toml, yaml};
use super::{Beside, Found, quoted};

/// The scripts that a project shares from the app.
pub(super) fn shared(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = json(text)?;
    let all = at(&file, &["scripts"])?.iter();
    let all = all.filter_map(|(name, command)| raw(name, command.as_str()?));
    Some(all.collect())
}

fn raw(name: &str, command: &str) -> Option<Found> {
    let command = command.trim();
    (!command.is_empty()).then(|| Found::new(name, command.to_owned(), ""))
}

/// <https://docs.github.com/en/copilot/reference/github-copilot-app-reference/repository-configuration>
pub(super) fn github(file: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = yaml(file)?;
    let all = file.get("scripts")?.as_array()?.iter();
    let all = all.filter_map(|it| raw(text(it, "name")?, text(it, "command")?));
    Some(all.collect())
}

/// <https://www.conductor.build/docs/reference/settings/reference>
pub(super) fn conductor(file: &str, beside: &Beside<'_>) -> Option<Vec<Found>> {
    let file = match beside.path.ends_with(".json") {
        true => json(file)?,
        false => toml(file)?,
    };
    let all = match at(&file, &["scripts"])?.get("run")? {
        Value::String(command) => raw("run", command).into_iter().collect(),
        Value::Object(all) => {
            let shown = all.iter().filter(|(_, it)| it["hide"] != true);
            let each = shown.filter_map(|(id, it)| {
                let name = text(it, "name").unwrap_or(id);
                raw(name, it.as_str().or_else(|| text(it, "command"))?)
            });
            each.collect()
        }
        _ => Vec::new(),
    };
    // Conductor alone gives these a value.
    let all = all.into_iter();
    Some(
        all.filter(|it| !it.command.contains("CONDUCTOR_"))
            .collect(),
    )
}

/// The actions of an environment in the Codex app.
pub(super) fn codex(file: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = toml(file)?;
    let all = file.get("actions")?.as_array()?.iter();
    let here = all.filter(|it| !matches!(text(it, "platform"), Some("windows" | "win32")));
    let all = here.filter_map(|it| raw(text(it, "name")?, text(it, "command")?));
    Some(all.collect())
}

pub(super) fn vscode(file: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = json(file)?;
    let all = file.get("tasks")?.as_array()?.iter();
    let all = all.filter(|it| it["hide"] != true && is_shell(it));
    let all = all.filter_map(|it| {
        let mut task = it.as_object()?.clone();
        // What it is on this system goes before what it is on all of them.
        let system = match cfg!(target_os = "macos") {
            true => "osx",
            false => "linux",
        };
        if let Some(Value::Object(own)) = task.remove(system) {
            task.extend(own);
        }
        let options = task.get("options").and_then(Value::as_object);
        let option = |key: &str| options.and_then(|it| it.get(key));
        let name = task.get("label").or_else(|| task.get("taskName"))?;
        editor(
            name.as_str()?,
            &task,
            option("cwd"),
            option("env"),
            &["${workspaceFolder}", "${workspaceRoot}"],
        )
    });
    Some(all.collect())
}

/// The others, such as `npm`, belong to an extension of the editor.
fn is_shell(task: &Value) -> bool {
    matches!(task["type"].as_str(), None | Some("shell" | "process"))
}

pub(super) fn zed(file: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = super::json(file)?;
    let all = file.as_array()?.iter();
    let all = all.filter_map(|it| {
        let task = it.as_object()?;
        editor(
            task.get("label")?.as_str()?,
            task,
            task.get("cwd"),
            task.get("env"),
            &["${ZED_WORKTREE_ROOT}", "$ZED_WORKTREE_ROOT"],
        )
    });
    Some(all.collect())
}

/// A task of an editor, unless it needs to know something that only the editor does, such as which
/// file is open. `roots` are its words for the folder of the project.
fn editor(
    name: &str,
    task: &Map<String, Value>,
    folder: Option<&Value>,
    env: Option<&Value>,
    roots: &[&str],
) -> Option<Found> {
    let folder = folder.and_then(Value::as_str).unwrap_or_default();
    let folder = roots
        .iter()
        .find_map(|root| folder.strip_prefix(root))
        .map_or(folder, |rest| rest.trim_start_matches('/'));
    // From the folder that it runs in, which is how the path needs no quotes.
    let names = folder.split('/').filter(|it| !matches!(*it, "" | "."));
    let up = names.map(|_| "..").collect::<Vec<_>>().join("/");
    let up = match up.is_empty() {
        true => ".",
        false => &up,
    };
    let filled = |text: &str| {
        let text = roots
            .iter()
            .fold(text.to_owned(), |text, root| text.replace(root, up));
        (!is_of_editor(&text)).then_some(text)
    };
    let word = |value: &Value| filled(value.as_str().or_else(|| self::text(value, "value"))?);
    let mut command = word(task.get("command")?)?;
    for argument in task
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        command.push(' ');
        command.push_str(&quoted(&word(argument)?));
    }
    let mut before = String::new();
    for (key, value) in env.and_then(Value::as_object).into_iter().flatten() {
        let is_name = |it: char| it.is_ascii_alphanumeric() || it == '_';
        if !key.chars().all(is_name) {
            return None;
        }
        before.push_str(&format!("{key}={} ", quoted(&filled(value.as_str()?)?)));
    }
    if !before.is_empty() {
        // In front of several commands it would be for the first one alone, and too late for a `$`.
        let is_one = !command.contains([';', '&', '|', '\n', '(', ')', '{', '`', '$', '<', '>']);
        command = match is_one {
            true => format!("{before}{command}"),
            false => format!("env {before}sh -c {}", quoted(&command)),
        };
    }
    let mut found = raw(name, &command)?;
    folder.clone_into(&mut found.folder);
    Some(found)
}

/// Whether `text` has a word that the editor puts something in the place of.
fn is_of_editor(text: &str) -> bool {
    let words = [
        "${file",
        "${relativeFile",
        "${input:",
        "${command:",
        "${config:",
        "${env:",
        "${selected",
        "${lineNumber",
        "${workspaceFolder",
        "${default",
        "${user",
        "${path",
        "${cwd}",
        "ZED_",
    ];
    words.iter().any(|word| text.contains(word))
}
