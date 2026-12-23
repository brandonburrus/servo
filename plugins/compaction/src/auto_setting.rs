//! Whether automatic compaction is on, and changing that without a reload.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use servo_agent_sdk::{ConfigScope, PluginConfig, SettingsLayer};

/// What one config file says `compaction.auto` is.
#[derive(Clone, Debug)]
struct Said {
    scope: ConfigScope,
    file: PathBuf,
    auto: Option<bool>,
}

/// `compaction.auto` as this session uses it: read by the turn-start hook, changed
/// by `/compact auto`.
///
/// A reload would pick a change up too, but it can rebuild the prompt, which costs a
/// prompt cache miss, and a changed project file is no longer a trusted one.
#[derive(Debug)]
pub(crate) struct AutoSetting {
    on: AtomicBool,
    /// Lowest precedence first, as the config is read.
    files: Mutex<Vec<Said>>,
    /// Set for this run with `-c`, which is above every file.
    forced: bool,
}

/// What the host names the layer of `-c` overrides, which it reads last and calls
/// the user's.
const COMMAND_LINE: &str = "-c";

impl AutoSetting {
    /// `on` is what the merged config came to; `config` says which file said what.
    pub(crate) fn new(on: bool, config: &PluginConfig) -> Self {
        let mut files: Vec<Said> = config
            .extension::<Vec<SettingsLayer>>()
            .into_iter()
            .flatten()
            .map(|layer| Said {
                scope: layer.scope,
                file: layer.file.clone(),
                auto: layer.settings.get("auto").and_then(|auto| auto.as_bool()),
            })
            .collect();
        // Not a file, so nothing written to one goes above it.
        let command_line = files.pop_if(|said| said.file == Path::new(COMMAND_LINE));
        Self {
            on: AtomicBool::new(on),
            forced: command_line.is_some_and(|said| said.auto.is_some()),
            files: Mutex::new(files),
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Take in that `file` now sets `auto`, and answer what outranks it when
    /// something does.
    pub(crate) fn wrote(&self, scope: ConfigScope, file: &Path, auto: bool) -> Option<String> {
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        match files.iter_mut().find(|said| said.file == file) {
            Some(said) => said.auto = Some(auto),
            None => {
                // The user's file is under every project file, and the project root's,
                // the only new one a command writes, is under the nearer ones.
                let at = match scope {
                    ConfigScope::User => 0,
                    _ => files
                        .iter()
                        .position(|said| said.scope != ConfigScope::User)
                        .unwrap_or(files.len()),
                };
                files.insert(
                    at,
                    Said {
                        scope,
                        file: file.to_owned(),
                        auto: Some(auto),
                    },
                );
            }
        }
        if self.forced {
            return (self.is_on() != auto).then(|| "the command line".to_owned());
        }
        let wins = deciding(&files)?;
        self.on.store(wins.auto == Some(true), Ordering::Relaxed);
        (wins.auto != Some(auto)).then(|| wins.file.display().to_string())
    }
}

/// The file whose word stands: the last one read that says anything.
fn deciding(files: &[Said]) -> Option<&Said> {
    files.iter().rev().find(|said| said.auto.is_some())
}

#[cfg(test)]
mod tests;
