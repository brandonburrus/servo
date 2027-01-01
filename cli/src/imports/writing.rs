//! Writing what was chosen: keys to the keychain, then the config, then `AGENTS.md`.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value};
use servo_agent_core::{Sources, replace_file, set_user_config_keys_if};
use servo_agent_plugin_sdk::{IMPORTS_FILE, ImportReport, LOCKS_DIR, SecretStore, shown_path};

use super::offer::{Offer, Part};
use super::rules::Effect;
use super::state::State;
use crate::args::Fail;
use crate::verbs::Load;
use crate::{app, config, providers, secrets};

/// Where things are written.
#[derive(Clone)]
pub(super) struct Places {
    pub(super) sources: Sources,
    pub(super) home: PathBuf,
    pub(super) servo_home: PathBuf,
    /// Where keys go in place of the store of this build.
    pub(super) store: Option<Arc<dyn SecretStore>>,
}

impl Places {
    /// The person's own instructions for every project.
    pub(super) fn agents(&self) -> PathBuf {
        let file = self.servo_home.join("AGENTS.md");
        // A link stays one, because what it leads to is written.
        fs::canonicalize(&file).unwrap_or(file)
    }

    pub(super) fn state(&self) -> PathBuf {
        self.servo_home.join(IMPORTS_FILE)
    }

    fn store(&self) -> Result<Arc<dyn SecretStore>, Fail> {
        match &self.store {
            Some(store) => Ok(Arc::clone(store)),
            None => {
                let (_, _, set) = app::load_from(&self.sources, Load::Listing)?;
                secrets::store_of(&set)
            }
        }
    }

    /// Whether the store answers.
    pub(super) fn keeps_keys(&self) -> bool {
        providers::admin::answers(self.store().ok())
    }

    fn shown(&self, file: &std::path::Path) -> String {
        shown_path(file, Some(&self.home))
    }
}

/// Write the rows of `offer` at `picked`.
pub(super) fn bring(offer: &Offer, picked: &[usize]) -> Result<ImportReport, Fail> {
    if picked.is_empty() {
        return Ok(ImportReport::default());
    }
    let places = &offer.places;
    let mut written = Vec::new();
    let commands = offer.commands_of(picked);
    let servers = offer.servers_of(picked);
    if !commands.is_empty() || !servers.is_empty() {
        let keys = servers.iter().map(|server| server.keys()).sum::<usize>();
        let store = match keys {
            0 => None,
            _ => {
                let store = places.store()?;
                let names = store.list().map_err(secrets::store_error)?;
                Some((store, names))
            }
        };
        let mut entries = Vec::new();
        let mut stored = Vec::new();
        for server in &servers {
            let taken = |name: &str| {
                let names = store.iter().flat_map(|(_, names)| names);
                names.into_iter().any(|stored| stored.name == name)
            };
            let (entry, values) = server.entry(taken);
            entries.push((server.name.clone(), entry));
            stored.extend(values);
        }
        let undo = |count: usize| {
            if let Some((store, _)) = &store {
                for (name, _) in &stored[..count] {
                    let _ = store.remove(name);
                }
            }
        };
        if let Some((store, _)) = &store {
            for (at, (name, value)) in stored.iter().enumerate() {
                if let Err(error) = store.set(name, value) {
                    undo(at);
                    return Err(secrets::store_error(error).hint_more("; nothing was written"));
                }
            }
        }
        let edits = Offer::edits(&commands, &entries);
        let paths: Vec<Vec<String>> = edits.iter().map(|(path, _)| path.clone()).collect();
        let file = config::user_path(&places.sources)?;
        let edit = set_user_config_keys_if(&places.sources, edits, |before, after| {
            // Somebody may have written it since the list was made.
            let there = |path: &&Vec<String>| {
                let value = path.iter().try_fold(before, |at, key| at.get(key));
                value.is_some()
            };
            if let Some(path) = paths.iter().find(there) {
                return Err(Fail::new(
                    format!("the config has {} by now", path.join(".")),
                    "nothing was written; start the import again",
                ));
            }
            config::validate(&places.sources, &file, after)
        });
        if let Err(fail) = edit {
            undo(stored.len());
            return Err(fail);
        }
        written.push((
            places.shown(&file),
            config_text(offer, picked, servers.len()),
        ));
        if !stored.is_empty() {
            let mut of: Vec<&str> = servers
                .iter()
                .filter(|server| server.keys() > 0)
                .map(|server| server.name.as_str())
                .collect();
            of.dedup();
            let count = match stored.len() {
                1 => "1 value".to_owned(),
                count => format!("{count} values"),
            };
            written.push((
                "Keychain".to_owned(),
                format!("{count}, for {}", of.join(", ")),
            ));
        }
    }
    let before = |written: &[(String, String)]| match written {
        [] => "; nothing was written".to_owned(),
        written => {
            let places: Vec<&str> = written.iter().map(|(place, _)| place.as_str()).collect();
            format!("; {} was written before that", places.join(" and "))
        }
    };
    if let Some(text) = offer.agents_with(picked) {
        let file = places.agents();
        let old = &offer.present.agents;
        let locks = places.servo_home.join(LOCKS_DIR);
        let replaced = replace_file(None, &locks, &file, old, Some(&text))
            .map_err(|error| Fail::from(error).hint_more(&before(&written)))?;
        if !replaced {
            return Err(Fail::new(
                format!("{} was changed by something else", places.shown(&file)),
                format!("start the import again{}", before(&written)),
            ));
        }
        let was = old.as_deref().unwrap_or_default();
        let (_, lines) = super::state::diff(was, &text);
        let lines = match lines {
            1 => "1 line".to_owned(),
            lines => format!("{lines} lines"),
        };
        let what = match text.starts_with(was.trim_end()) {
            true => format!("{lines} added"),
            false => format!("{lines} changed"),
        };
        written.insert(0, (places.shown(&file), what));
    }
    // It only decides what the next import offers, so one that cannot be kept changes nothing
    // that was asked for.
    let _ = remember(offer, picked);
    Ok(ImportReport::new(picked.len(), written))
}

/// What went into the config, such as `2 MCP servers, 3 denied commands`.
fn config_text(offer: &Offer, picked: &[usize], servers: usize) -> String {
    let mut parts = Vec::new();
    match servers {
        0 => {}
        1 => parts.push("1 MCP server".to_owned()),
        count => parts.push(format!("{count} MCP servers")),
    }
    let commands = offer.commands_of(picked);
    for effect in Effect::ALL {
        let count = commands.values().filter(|of| **of == effect).count();
        let noun = if count == 1 { "command" } else { "commands" };
        match (count, effect) {
            (0, _) => {}
            (_, Effect::Ask) => parts.push(format!("{count} {noun} asked about")),
            _ => parts.push(format!("{count} {} {noun}", effect.commands())),
        }
    }
    parts.join(", ")
}

fn remember(offer: &Offer, picked: &[usize]) -> Result<(), Fail> {
    let mut state = offer.present.state.clone();
    state.day = offer.today.to_string();
    state.seen.extend(offer.seen.iter().cloned());
    for part in picked.iter().map(|&at| &offer.parts[at]) {
        match part {
            Part::Instructions(tool, found) => {
                state
                    .texts
                    .insert(tool.word().to_owned(), found.text.clone());
            }
            Part::Servers(tool, servers) => {
                let shapes = servers
                    .iter()
                    .map(|server| (State::server_word(*tool, &server.name), server.shape()));
                state.servers.extend(shapes);
            }
            Part::Commands(..) | Part::Nothing => {}
        }
    }
    let file = offer.places.state();
    let old = fs::read_to_string(&file).ok();
    let locks = offer.places.servo_home.join(LOCKS_DIR);
    replace_file(None, &locks, &file, &old, Some(&state.text()))?;
    Ok(())
}

/// Every one of the person's own config files that can be read, the lowest first.
pub(super) fn configs(sources: &Sources) -> Vec<Value> {
    let read = |file: PathBuf| {
        let text = fs::read_to_string(file).ok()?;
        servo_agent_core::parse_jsonc(&text).ok()?
    };
    let files = sources.user_files().into_iter();
    files
        .map(|file| read(file).unwrap_or_else(|| Value::Object(Map::new())))
        .collect()
}
