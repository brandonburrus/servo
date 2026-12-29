//! What the attention line says that needs nothing from the person, which fades out in time.
//!
//! A line stays for as long as it takes to read, and that time only runs while the terminal is
//! in front, where it says so. What waits for the person is never in here.

use std::time::{Duration, Instant};

use crate::app::App;

/// How long a line stays: this much for a character, within these two.
const READ: Duration = Duration::from_millis(80);
const SHORTEST: Duration = Duration::from_secs(3);
const LONGEST: Duration = Duration::from_secs(8);

/// How long a line takes to fade out.
const FADE: Duration = Duration::from_millis(600);

#[derive(Debug)]
struct Line {
    said: String,
    /// How long it was in front of the person.
    shown: Duration,
}

impl Line {
    fn stays(&self) -> Duration {
        (READ * self.said.chars().count() as u32).clamp(SHORTEST, LONGEST)
    }

    /// How much of its color it has.
    fn strength(&self) -> f32 {
        let gone = self.shown.saturating_sub(self.stays());
        (1.0 - gone.as_secs_f32() / FADE.as_secs_f32()).max(0.0)
    }
}

/// The lines that are up, or were and are still true.
#[derive(Debug, Default)]
pub(crate) struct Passing {
    lines: Vec<Line>,
    /// Whether the terminal said that another window is in front.
    away: bool,
    ticked: Option<Instant>,
}

impl Passing {
    /// The terminal says whether it is `in_front`.
    pub(crate) fn looks(&mut self, in_front: bool) {
        self.away = !in_front;
    }

    /// Whether another window is in front.
    pub(crate) fn is_away(&self) -> bool {
        self.away
    }

    /// Let `said` start again, because it is said anew.
    fn again(&mut self, said: &str) {
        self.lines.retain(|line| line.said != said);
    }

    /// How much of its color `said` has, from 1 down to 0, where it is gone.
    pub(crate) fn strength(&self, said: &str) -> f32 {
        let line = self.lines.iter().find(|line| line.said == said);
        line.map_or(1.0, Line::strength)
    }

    /// As if the time of every line had passed.
    #[cfg(test)]
    pub(crate) fn pass(&mut self) {
        for line in &mut self.lines {
            line.shown = line.stays() + FADE;
        }
    }

    /// Move on to `now` with the lines that are true. Says whether one of them looks different,
    /// which is only at its end where nothing `fades`.
    fn tick(&mut self, said: Vec<String>, fades: bool, now: Instant) -> bool {
        let passed = (self.ticked.replace(now)).map_or(Duration::ZERO, |last| now - last);
        self.lines.retain(|line| said.contains(&line.said));
        for said in said {
            if self.lines.iter().all(|line| line.said != said) {
                let shown = Duration::ZERO;
                self.lines.push(Line { said, shown });
            }
        }
        if self.away {
            return false;
        }
        let mut changed = false;
        for line in &mut self.lines {
            let before = line.strength();
            line.shown += passed;
            if !fades && line.shown >= line.stays() {
                line.shown = line.stays() + FADE;
            }
            changed |= before != line.strength();
        }
        changed
    }
}

impl App {
    /// Say what was just done, until the next key or until it was read.
    pub(crate) fn say(&mut self, said: String) {
        self.passing.again(&said);
        self.aside_note = Some(said);
    }

    /// The news of a start as one line.
    pub(crate) fn news_line(&self) -> Option<String> {
        let texts = || self.news.iter().map(|cell| cell.text.as_str());
        (!self.news.is_empty()).then(|| texts().collect())
    }

    /// Let what was read go. Says whether that changes what is drawn.
    pub(crate) fn news_passes(&mut self) -> bool {
        let said = [
            self.aside_note.clone(),
            self.notice.clone(),
            self.news_line(),
            self.backup_line(),
        ];
        let said: Vec<String> = said.into_iter().flatten().collect();
        self.passing.tick(said, self.look.motion, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The strength of `said` after `ms` more, in steps of the clock.
    fn after(passing: &mut Passing, clock: &mut Instant, said: &str, fades: bool, ms: u64) -> f32 {
        for _ in 0..ms / 50 {
            *clock += Duration::from_millis(50);
            passing.tick(vec![said.to_owned()], fades, *clock);
        }
        passing.strength(said)
    }

    #[test]
    fn a_line_stays_long_enough_to_be_read_and_then_fades_out() {
        let (mut passing, mut clock) = (Passing::default(), Instant::now());
        let mut at = |ms| after(&mut passing, &mut clock, "Copied the answer", true, ms);
        assert_eq!(at(3_000), 1.0);
        let half = at(350);
        assert!((0.3..0.7).contains(&half), "{half}");
        assert_eq!(at(400), 0.0);
        assert_eq!(at(60_000), 0.0, "it does not come back");
        passing.again("Copied the answer");
        assert_eq!(passing.strength("Copied the answer"), 1.0, "said anew");
    }

    #[test]
    fn a_long_line_stays_longer_and_goes_at_once_without_motion() {
        let (mut passing, mut clock) = (Passing::default(), Instant::now());
        let long = "a".repeat(200);
        assert_eq!(after(&mut passing, &mut clock, &long, false, 7_900), 1.0);
        assert_eq!(after(&mut passing, &mut clock, &long, false, 200), 0.0);
    }

    #[test]
    fn a_line_waits_while_another_window_is_in_front() {
        let (mut passing, mut clock) = (Passing::default(), Instant::now());
        passing.looks(false);
        assert_eq!(after(&mut passing, &mut clock, "news", true, 60_000), 1.0);
        passing.looks(true);
        assert_eq!(after(&mut passing, &mut clock, "news", true, 2_900), 1.0);
        assert_eq!(after(&mut passing, &mut clock, "news", true, 1_000), 0.0);
    }
}
