//! What the terminal and the helper process say to each other: one JSON value a line.
//!
//! Only text goes from the helper to the terminal. The audio stays where it is recorded.

use serde::{Deserialize, Serialize};

/// What the terminal asks for, on the helper's standard input. Its end ends the helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub(crate) enum Order {
    /// Listen, under a number that everything said about this recording carries.
    Start {
        recording: u64,
        /// As the config writes it.
        language: String,
        /// The longest it may run, in seconds.
        limit_s: u64,
        /// Whether to say how loud it is.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        levels: bool,
    },
    /// Stop listening, and settle what was heard.
    Stop { recording: u64 },
    /// Stop listening, and drop what was heard.
    Cancel { recording: u64 },
}

/// What the helper says, on its standard output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "say", rename_all = "snake_case")]
pub(crate) enum Report {
    /// It is there. A helper that is silent is stuck.
    Alive,
    /// The model is loaded, so words can follow.
    Ready {
        recording: u64,
    },
    Partial {
        recording: u64,
        text: String,
    },
    Settled {
        recording: u64,
        text: String,
    },
    Level {
        recording: u64,
        level: u8,
    },
    Warning {
        recording: u64,
        message: String,
        hint: String,
    },
    /// The recording cannot go on, and nothing more is said about it.
    Failed {
        recording: u64,
        message: String,
        hint: String,
    },
    /// Everything that was heard is settled.
    Over {
        recording: u64,
    },
}

impl Report {
    /// Which recording it is about, if it is about one.
    pub(crate) fn recording(&self) -> Option<u64> {
        match self {
            Self::Alive => None,
            Self::Ready { recording }
            | Self::Partial { recording, .. }
            | Self::Settled { recording, .. }
            | Self::Level { recording, .. }
            | Self::Warning { recording, .. }
            | Self::Failed { recording, .. }
            | Self::Over { recording } => Some(*recording),
        }
    }
}
