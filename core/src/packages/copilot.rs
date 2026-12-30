//! What GitHub Copilot adds to a package: its own manifest, and the folder of its parts in a
//! package of the Agent Plugins specification.
//!
//! Copilot reads a `plugin.json` without a `$schema` by rules close to Claude Code's. The
//! parts are found by the same code, and only what differs is here.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::claude::{self, Reader};
use super::contents::{self, Contents, Format, unreadable};
use super::{PackageError, files, hooks, standard};

/// Where its manifest can be, the first that is there.
pub(super) const MANIFESTS: [&str; 3] = [
    ".plugin/plugin.json",
    standard::MANIFEST,
    ".github/plugin/plugin.json",
];
/// The folder of its parts in a package of the standard.
const NAMESPACE: &str = "com.github.copilot";
/// Where the servers are when the manifest does not say, the first that is there.
const SERVERS: [&str; 2] = [".mcp.json", ".github/mcp.json"];
/// Where the hooks are when the manifest does not say, the first that is there.
const HOOKS: [&str; 2] = ["hooks.json", "hooks/hooks.json"];

/// Parts that Servo does not have: the field, the places they are read from without one, and
/// what they are.
const UNKNOWN_PARTS: [(&str, &[&str], &str); 2] = [
    (
        "lspServers",
        &["lsp.json", ".github/lsp.json", "lsp-config/servers.json"],
        "the language servers",
    ),
    ("extensions", &[], "the Copilot extensions"),
];
/// The same in the folder of a package of the standard.
const UNKNOWN_IN_NAMESPACE: [(&str, &str); 3] = [
    ("rules", "the rules"),
    ("lsp.json", "the language servers"),
    ("extensions", "the Copilot extensions"),
];

/// A manifest, after where it is.
pub(super) type Placed = (&'static str, Map<String, Value>);

/// The manifest at `root` and where it is, when there is one.
pub(super) fn manifest(root: &Path) -> Result<Option<Placed>, PackageError> {
    for place in MANIFESTS {
        let found = files::read_text(root, place).map_err(|why| unreadable(place, &why))?;
        // The place of the standard, whose reader says what is wrong with one of its own.
        let is_other = |text: &String| place == standard::MANIFEST && standard::is_meant(text);
        let Some(text) = found.filter(|text| !is_other(text)) else {
            continue;
        };
        let fields = contents::object(&text).map_err(|why| unreadable(place, &why))?;
        return Ok(Some((place, fields)));
    }
    Ok(None)
}

/// Read the package at `root`, whose manifest is at `place`.
pub(super) fn read(
    root: &Path,
    place: &str,
    manifest: Map<String, Value>,
    fallback: &str,
    entry: Option<&Map<String, Value>>,
) -> Result<Contents, PackageError> {
    let (manifest, added) = claude::joined(Some(manifest), entry)?;
    let mut contents = claude::described(&manifest, Format::Copilot, place, fallback)?;
    let reader = Reader {
        root,
        manifest: &manifest,
        added: &added,
    };
    skills(&reader, &mut contents);
    let agents = reader.values("agents");
    for (path, folders) in reader.markdown("agents", &agents, &mut contents) {
        reader.agent(&path, &folders, true, &mut contents);
    }
    // It has no folder for these that needs no name.
    let commands = reader.values("commands");
    if !commands.is_empty() {
        for (path, folders) in reader.markdown("commands", &commands, &mut contents) {
            reader.command(&path, &folders, &mut contents);
        }
    }
    if manifest.contains_key("mcpServers") {
        reader.servers(None, &mut contents);
    } else {
        reader.servers(first(root, &SERVERS), &mut contents);
    }
    hooks(&reader, &mut contents);
    for (key, places, what) in UNKNOWN_PARTS {
        if !reader.values(key).is_empty() || first(root, places).is_some() {
            contents.skip(what, "Servo does not have them");
        }
    }
    contents.programs_and_dependencies(root);
    // The format has no `bin/` for the shell, so those are files like any others.
    contents.programs.clear();
    Ok(contents)
}

/// The first of `places` that is in the package.
fn first<'a>(root: &Path, places: &[&'a str]) -> Option<&'a str> {
    let mut places = places.iter().copied();
    places.find(|place| root.join(place).exists())
}

/// The skills that the manifest names, else those in `skills/`, else the root as one.
fn skills(reader: &Reader<'_>, contents: &mut Contents) {
    let values = reader.values("skills");
    let folders = if !values.is_empty() {
        reader.paths("skills", &values, contents)
    } else if reader.root.join("skills").is_dir() {
        vec!["skills".to_owned()]
    } else {
        return reader.skill("", contents);
    };
    reader.skills_in(folders, contents);
}

/// Add Copilot's own parts of a package of the standard at `root`.
pub(super) fn add_namespace(root: &Path, contents: &mut Contents) {
    if !root.join(NAMESPACE).is_dir() {
        return;
    }
    let empty = Map::new();
    let reader = Reader {
        root,
        manifest: &empty,
        added: &empty,
    };
    let below = |name: &str| format!("{NAMESPACE}/{name}");
    for (path, folders) in reader.markdown(&below("agents"), &[], contents) {
        reader.agent(&path, &folders, true, contents);
    }
    for (path, folders) in reader.markdown(&below("commands"), &[], contents) {
        reader.command(&path, &folders, contents);
    }
    for (name, what) in UNKNOWN_IN_NAMESPACE {
        if root.join(below(name)).exists() {
            contents.skip(what, "Servo does not have them");
        }
    }
}

/// Add the hooks that such a package has for Copilot.
pub(super) fn add_hooks(root: &Path, contents: &mut Contents) {
    hooks_in(root, &format!("{NAMESPACE}/hooks/hooks.json"), contents);
}

/// The hooks that the manifest names or has in it, else those in the usual place.
fn hooks(reader: &Reader<'_>, contents: &mut Contents) {
    let values = reader.values("hooks");
    if values.is_empty()
        && let Some(place) = first(reader.root, &HOOKS)
    {
        hooks_in(reader.root, place, contents);
    }
    for value in values {
        let entries = match value {
            Value::Array(entries) => entries.iter().collect(),
            value => vec![value],
        };
        for entry in entries {
            match entry {
                // The events with or without a `hooks` around them.
                Value::Object(inline) if inline.contains_key("hooks") => {
                    hooks::copilot::add(contents, inline);
                }
                Value::Object(events) => {
                    let file = Map::from_iter([("hooks".to_owned(), json!(events))]);
                    hooks::copilot::add(contents, &file);
                }
                Value::String(path) => match files::path_named(path) {
                    Ok(path) if reader.root.join(&path).exists() => {
                        hooks_in(reader.root, &path, contents);
                    }
                    Ok(_) => contents.skip(path.clone(), "it is not in the package"),
                    Err(problem) => contents.skip(path.clone(), problem),
                },
                _ => contents.skip("hooks in the manifest", "it is not a path or an object"),
            }
        }
    }
}

fn hooks_in(root: &Path, place: &str, contents: &mut Contents) {
    match contents::read_object(root, place) {
        Ok(Some(file)) => hooks::copilot::add(contents, &file),
        Ok(None) => {}
        // A guard may be in there, so that is the first thing to know.
        Err(problem) => contents.skip_first(place, &problem),
    }
}

#[cfg(test)]
mod tests;
