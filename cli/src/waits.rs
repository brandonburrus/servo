//! Says on stderr what a command waits for its owner to do.
//!
//! A surface shows that in its status row. A command without one would stand still
//! without a word, such as behind the keychain prompt of another servo.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use servo_agent_sdk::StatusContribution;

use crate::style;

/// How often the plugins are asked.
const LOOK: Duration = Duration::from_secs(1);

/// Says each wait once, for as long as this is kept.
#[must_use]
pub(crate) struct Waits {
    _kept: mpsc::Sender<()>,
}

impl Waits {
    /// Say what any of `statuses` waits for its owner with.
    pub(crate) fn say(statuses: Vec<Arc<dyn StatusContribution>>) -> Self {
        Self::tell(statuses, LOOK, |line| {
            // Not `eprintln`, which panics once stderr is gone.
            let _ = writeln!(std::io::stderr(), "{}", style::stderr(line));
        })
    }

    fn tell(
        statuses: Vec<Arc<dyn StatusContribution>>,
        look: Duration,
        tell: impl Fn(String) + Send + 'static,
    ) -> Self {
        let (kept, dropped) = mpsc::channel();
        // A thread, because a command can be waiting on the only one it has.
        std::thread::spawn(move || {
            let mut said = vec![false; statuses.len()];
            while dropped.recv_timeout(look) == Err(RecvTimeoutError::Timeout) {
                for (status, said) in statuses.iter().zip(&mut said) {
                    let need = status.needs_owner();
                    if let Some(need) = need.filter(|_| !*said) {
                        let shown = status.status();
                        tell(format!(
                            "servo: {}",
                            shown.as_deref().unwrap_or_else(|| need.line())
                        ));
                    }
                    *said = need.is_some();
                }
            }
        });
        Self { _kept: kept }
    }
}

#[cfg(test)]
mod tests;
