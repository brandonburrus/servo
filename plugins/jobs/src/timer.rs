//! The wake that waits for time alone, in `/jobs` and over the prompt.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use servo_agent_plugin_sdk::{
    BackgroundProcesses, BrowserCell, BrowserRow, PagePart, PromptAdornment, PromptAdornmentEnv,
    PromptAdornmentSlot, PromptAdornmentSpan, Role, SessionOps, WakeTimer,
};

use crate::manager::now_ms;

/// The row's id, which no job has.
pub(crate) const ID: &str = "wake";
pub(crate) const NAME: &str = "Timed wake";

/// How long `timer` still waits, in minutes that have begun.
pub(crate) fn left(timer: &WakeTimer, now: u64) -> String {
    minutes(timer.left(now))
}

fn minutes(left: Duration) -> String {
    let minutes = left.as_millis().div_ceil(60_000).max(1);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

pub(crate) fn row(timer: &WakeTimer, now: u64) -> BrowserRow {
    BrowserRow::new(NAME, BrowserCell::new("○", Role::Dim), vec![0])
        .with_id(ID.to_owned())
        .with_cells(vec![BrowserCell::new(
            format!("in {}", left(timer, now)),
            Role::Dim,
        )])
}

pub(crate) fn details(timer: &WakeTimer, now: u64) -> Vec<PagePart> {
    vec![
        PagePart::field("State", "Waiting"),
        PagePart::field("Wakes in", left(timer, now)),
        PagePart::text(""),
        PagePart::note("The model asked for a new turn then, to look at something again."),
    ]
}

/// `Wake: 10m`, beside how many jobs run.
#[derive(Default)]
pub(crate) struct Readout {
    /// The jobs of the session that is shown. They end with it.
    shown: Mutex<Option<Weak<dyn BackgroundProcesses>>>,
}

impl PromptAdornment for Readout {
    fn id(&self) -> &str {
        "timed-wake"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    fn order(&self) -> i32 {
        1
    }

    fn shown(&self, session: &dyn SessionOps) {
        let background = session.background();
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) =
            background.map(|background| Arc::downgrade(&background));
    }

    fn render(&self, _env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let timer = shown.as_ref()?.upgrade()?.timer()?;
        Some(vec![
            PromptAdornmentSpan::new("Wake: ", Role::Dim),
            PromptAdornmentSpan::new(left(&timer, now_ms()), Role::Accent),
        ])
    }
}

#[cfg(test)]
mod tests;
