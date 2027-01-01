//! What was run since the goal was set, as Servo saw it.
//!
//! The model that works on the goal writes none of this, so it is what its words are held
//! against. What an agent ran is not in it: the session has to run the proof itself.

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::BashOutput;

use crate::words::{line, tail};

/// The most bytes that are kept of all commands together. The newest stay.
const ALL: usize = 24 * 1024;
/// The most bytes of one command, and of what it printed.
const COMMAND: usize = 600;
const OUTPUT: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ran {
    pub(crate) command: String,
    /// `exit code 0`, or how else it ended.
    pub(crate) ended: String,
    /// The end of what it printed.
    pub(crate) output: String,
}

impl Ran {
    fn size(&self) -> usize {
        self.command.len() + self.ended.len() + self.output.len()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub(crate) ran: Vec<Ran>,
    /// How many of the first ones are left out.
    pub(crate) left_out: u32,
}

impl Evidence {
    /// Keep that `command` ran. Both texts are redacted already.
    pub(crate) fn add(&mut self, command: &str, ended: String, output: &str) {
        self.ran.push(Ran {
            command: line(command, COMMAND),
            ended,
            output: tail(output.trim_end(), OUTPUT).to_owned(),
        });
        let mut size: usize = self.ran.iter().map(Ran::size).sum();
        while size > ALL {
            size -= self.ran.remove(0).size();
            self.left_out += 1;
        }
    }
}

/// How a command ended, in words.
pub(crate) fn ended(output: &BashOutput) -> String {
    if let Some(job) = &output.job {
        return format!("still running, as background job {job}");
    }
    match (output.exit_code, output.signal) {
        _ if output.timed_out => "stopped at its time limit".to_owned(),
        _ if output.interrupted => "interrupted".to_owned(),
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(signal)) => format!("ended by signal {signal}"),
        (None, None) => "no exit code".to_owned(),
    }
}

/// Whether `command` is one of the `goal` commands, which prove nothing.
pub(crate) fn is_ours(command: &str) -> bool {
    command.split_whitespace().next() == Some("goal")
}

#[cfg(test)]
mod tests;
