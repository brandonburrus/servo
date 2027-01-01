//! What `voice` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::{Error, PluginConfig, RecordMode, Result};

use crate::ID;

/// The longest one recording runs when the config does not say.
pub(crate) const DEFAULT_MAX_RECORDING_S: u64 = 300;

/// The locales the multilingual model transcribes without more training.
const LOCALES: [&str; 32] = [
    "ar-AR", "bg-BG", "cs-CZ", "da-DK", "de-DE", "en-GB", "en-US", "es-ES", "es-US", "et-EE",
    "fi-FI", "fr-CA", "fr-FR", "hi-IN", "hr-HR", "hu-HU", "it-IT", "ja-JP", "ko-KR", "nb-NO",
    "nl-NL", "pl-PL", "pt-BR", "pt-PT", "ro-RO", "ru-RU", "sk-SK", "sv-SE", "tr-TR", "uk-UA",
    "vi-VN", "zh-CN",
];

/// What is spoken, which decides the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Language {
    /// `en`: the English model.
    #[default]
    English,
    /// `auto`: the multilingual model, which tells the language itself.
    Detected,
    /// A locale: the multilingual model, told what to expect.
    Locale(&'static str),
}

impl Language {
    /// The name the config gives it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Detected => "auto",
            Self::Locale(locale) => locale,
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "en" => Some(Self::English),
            "auto" => Some(Self::Detected),
            _ => LOCALES
                .into_iter()
                .find(|locale| locale.eq_ignore_ascii_case(name))
                .map(Self::Locale),
        }
    }
}

/// The `voice` block of the config, less the keys the host owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) language: Language,
    pub(crate) record: RecordMode,
    pub(crate) max_recording_s: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::default(),
            record: RecordMode::default(),
            max_recording_s: DEFAULT_MAX_RECORDING_S,
        }
    }
}

/// The block as written, so a value that is wrong can be refused by key name.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// What you speak: `en`, a locale such as `de-DE`, or `auto` to detect it. Anything
    /// but `en` uses the multilingual model.
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>", extend("default" = "en")))]
    language: Option<Value>,
    /// `toggle` starts and stops with a press. `hold` records while the key is held.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<String>", extend("default" = "toggle", "enum" = ["toggle", "hold", null]))
    )]
    record: Option<Value>,
    /// The longest one recording runs, in seconds.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<u64>", range(min = 1), extend("default" = DEFAULT_MAX_RECORDING_S))
    )]
    max_recording_s: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting the plugin does not have, or a value it cannot take. The message names
    /// the key.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let language = match &raw.language {
            None => Language::default(),
            Some(value) => value
                .as_str()
                .and_then(Language::parse)
                .ok_or_else(|| bad_language(value))?,
        };
        let record = match &raw.record {
            None => RecordMode::default(),
            Some(value) => match value.as_str() {
                Some("toggle") => RecordMode::Toggle,
                Some("hold") => RecordMode::Hold,
                _ => {
                    return Err(Error::Invalid(format!(
                        "{ID}.record is {value}, which is not \"toggle\" or \"hold\""
                    )));
                }
            },
        };
        let max_recording_s = match &raw.max_recording_s {
            None => DEFAULT_MAX_RECORDING_S,
            Some(value) => value.as_u64().filter(|&limit| limit > 0).ok_or_else(|| {
                Error::Invalid(format!(
                    "{ID}.max_recording_s is {value}, which is not a whole number of seconds \
                     from 1 upwards"
                ))
            })?,
        };
        Ok(Self {
            language,
            record,
            max_recording_s,
        })
    }
}

fn bad_language(value: &Value) -> Error {
    let meant = value.as_str().and_then(|name| {
        LOCALES
            .into_iter()
            .find(|locale| locale.split('-').next() == Some(name))
    });
    let hint = match meant {
        Some(locale) => format!("; did you mean \"{locale}\"? Otherwise"),
        None => ";".to_owned(),
    };
    Error::Invalid(format!(
        "{ID}.language is {value}, which voice input does not transcribe{hint} use \"en\", \
         \"auto\", or one of {}",
        LOCALES.join(", ")
    ))
}

#[cfg(test)]
mod tests;
