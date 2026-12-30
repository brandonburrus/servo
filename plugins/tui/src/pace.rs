//! Tells keys that a person presses from text that a terminal hands over as keys.
//!
//! A terminal that does not mark a paste, dictation by the system, and another program that
//! writes into the terminal all look like very fast typing. What reflection learns from may
//! only be what the owner typed, so text that comes in a burst does not count as that.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

/// A key that follows the one before it sooner than this came at once with it.
const AT_ONCE: Duration = Duration::from_millis(5);
/// So many characters at once are a burst. Fewer come from a slow connection too.
const BURST: usize = 8;

/// How the keys that write come in.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Pace {
    /// Since when nothing waited to be read, after the last key.
    idle: Option<Instant>,
    /// How many keys came at once, the last one with them.
    run: usize,
    /// Whether they are a burst.
    bursts: bool,
}

impl Pace {
    /// Nothing waits to be read.
    pub(crate) fn caught_up(&mut self) {
        self.idle.get_or_insert_with(Instant::now);
    }

    /// A key was read that writes, or that `breaks` the line. Says whether it came in a burst,
    /// and how many keys before it did that were not known to.
    pub(crate) fn key(&mut self, breaks: bool) -> (bool, usize) {
        self.key_at(breaks, Instant::now())
    }

    fn key_at(&mut self, breaks: bool, now: Instant) -> (bool, usize) {
        let idle = self.idle.take();
        // One that was there before anybody looked waited while the screen was drawn, or came
        // with the one before it, and those cannot be told apart.
        let at_once = idle.is_none_or(|idle| now.saturating_duration_since(idle) < AT_ONCE);
        if !at_once {
            *self = Self::default();
        }
        let before = self.run;
        self.run += 1;
        if self.bursts {
            return (true, 0);
        }
        self.bursts = self.run >= BURST || (breaks && before > 1);
        (self.bursts, if self.bursts { before } else { 0 })
    }
}

/// Whether `event` is a key that writes in a field, and then whether it is one that breaks the
/// line or sends it.
pub(crate) fn writes(event: &Event) -> Option<bool> {
    let Event::Key(key) = event else {
        return None;
    };
    if key.kind == KeyEventKind::Release {
        return None;
    }
    match key.code {
        KeyCode::Enter => Some(true),
        // How a line feed arrives.
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(true),
        KeyCode::Char(_) if !key.modifiers.contains(KeyModifiers::CONTROL) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `keys` are, each with how long nothing waited before it. A line break is `\n`.
    fn paced(keys: &str, gap: Option<Duration>) -> Vec<(bool, usize)> {
        let mut pace = Pace::default();
        let mut now = Instant::now();
        let keys = keys.chars().map(|key| {
            if let Some(gap) = gap {
                pace.idle = Some(now);
                now += gap;
            }
            pace.key_at(key == '\n', now)
        });
        keys.collect()
    }

    #[test]
    fn typing_is_no_burst() {
        let typed = paced("use pnpm, not npm\n", Some(Duration::from_millis(30)));
        assert!(typed.iter().all(|key| *key == (false, 0)));
    }

    #[test]
    fn many_keys_at_once_are_one_from_the_first() {
        let pasted = paced("use pnpm now", None);
        assert!(pasted[..7].iter().all(|key| *key == (false, 0)));
        assert_eq!(pasted[7], (true, 7));
        assert!(pasted[8..].iter().all(|key| *key == (true, 0)));
    }

    #[test]
    fn a_line_break_among_keys_at_once_is_one() {
        assert_eq!(paced("rm\n", Some(Duration::from_millis(1)))[2], (true, 2));
        assert_eq!(paced("y\n", None)[1], (false, 0));
    }

    #[test]
    fn a_burst_ends_with_a_pause() {
        let mut pace = Pace::default();
        for _ in 0..20 {
            pace.key(false);
        }
        assert!(pace.bursts);
        pace.idle = Some(Instant::now());
        let later = Instant::now() + Duration::from_secs(1);
        assert_eq!(pace.key_at(false, later), (false, 0));
    }
}
