//! Telling the person about their session while they are in another window: whether they
//! are, and what the terminal is sent to say it.
//!
//! What is worth telling, and how far apart, is the SDK's (`OwnerNotice`, `OwnerNotices`),
//! because the host of a session that no terminal shows goes by the same rules.

use std::time::{Duration, Instant};

use crossterm::event::Event;
use servo_agent_plugin_sdk::{NotifyMethod, OwnerNotice};

/// How long nothing is typed before the person counts as away, in a terminal that has not
/// shown that it reports its focus.
const AWAY: Duration = Duration::from_secs(30);

/// What the terminal is known to understand.
///
/// It is told by its name and never asked, because its answer would arrive as typed
/// characters.
/// What stands between Servo and the terminal, which may not pass on what is meant for
/// it. Each part of the surface asks this one value what it can still use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Between {
    Tmux,
    Screen,
    /// It keeps the name of the terminal around it.
    Zellij,
}

impl Between {
    /// What the environment that `read` reads says is between.
    pub(crate) fn of(read: impl Fn(&str) -> String) -> Option<Self> {
        let set = |name| !read(name).is_empty();
        let term = read("TERM");
        // tmux calls its terminal `screen` too, so it is asked first.
        if set("TMUX") || read("TERM_PROGRAM") == "tmux" || term.starts_with("tmux") {
            Some(Self::Tmux)
        } else if set("STY") || term.starts_with("screen") {
            Some(Self::Screen)
        } else {
            set("ZELLIJ").then_some(Self::Zellij)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Known {
    Kitty,
    Ghostty,
    WezTerm,
    ITerm,
    /// Anything else, and tmux and screen whatever they run in: they drop a sequence they
    /// do not know, and show a bell in their own way.
    #[default]
    Other,
}

impl Known {
    /// The terminal this process runs in.
    pub(crate) fn here() -> Self {
        let read = |name| std::env::var(name).unwrap_or_default();
        Self::of(&read("TERM_PROGRAM"), &read("TERM"))
    }

    /// The terminal that a notification reaches: one behind something that may not pass
    /// it on is told as any other, by its bell.
    pub(crate) fn reached() -> Self {
        Self::behind(|name| std::env::var(name).unwrap_or_default())
    }

    fn behind(read: impl Fn(&str) -> String) -> Self {
        match Between::of(&read) {
            Some(_) => Self::Other,
            None => Self::of(&read("TERM_PROGRAM"), &read("TERM")),
        }
    }

    /// `TERM` goes first: each of these sets it, and a terminal that was started from
    /// another one can have that one's `TERM_PROGRAM`.
    fn of(program: &str, term: &str) -> Self {
        let within = |name: &str| {
            let rest = term.strip_prefix(name);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
        };
        if program == "tmux" || within("tmux") || within("screen") {
            return Self::Other;
        }
        match term {
            "xterm-kitty" => return Self::Kitty,
            "xterm-ghostty" => return Self::Ghostty,
            "wezterm" => return Self::WezTerm,
            _ => {}
        }
        match program {
            "ghostty" => Self::Ghostty,
            "WezTerm" => Self::WezTerm,
            "iTerm.app" => Self::ITerm,
            _ => Self::Other,
        }
    }

    /// What has it say `notice` of the session called `title`, or `None` when the person
    /// wants nothing of it. `id` is told apart from every other notification.
    pub(crate) fn says(
        self,
        method: NotifyMethod,
        title: Option<&str>,
        notice: &OwnerNotice,
        id: &str,
    ) -> Option<String> {
        match method {
            NotifyMethod::Off => return None,
            NotifyMethod::Auto => {}
            // The bell, which every terminal has, for a method this build does not know.
            _ => return Some(BELL.to_owned()),
        }
        // Neither holds a control character, which would end the sequence early.
        let title = OwnerNotice::heading(title);
        let line = OwnerNotice::heading(Some(&notice.line));
        Some(match self {
            Self::Kitty => {
                format!("\x1b]99;i={id}:d=0;{title}\x1b\\\x1b]99;i={id}:p=body;{line}\x1b\\")
            }
            // A semicolon ends the title.
            Self::Ghostty | Self::WezTerm => {
                format!("\x1b]777;notify;{};{line}\x1b\\", title.replace(';', ","))
            }
            // A message that starts with a digit and a semicolon is a progress report, and
            // a title can. The line never does.
            Self::ITerm => format!("\x1b]9;{line} · {title}\x1b\\"),
            Self::Other => BELL.to_owned(),
        })
    }
}

const BELL: &str = "\x07";

/// Whether the person is at the terminal.
#[derive(Debug)]
pub(crate) struct Presence {
    known: Known,
    /// Whether it is in front, once it has said so.
    in_front: Option<bool>,
    typed: Instant,
}

impl Presence {
    /// Somebody who started this just `now`.
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            known: Known::default(),
            in_front: None,
            typed: now,
        }
    }

    pub(crate) fn known(&self) -> Known {
        self.known
    }

    pub(crate) fn is_in(&mut self, known: Known) {
        self.known = known;
    }

    /// Take in what the terminal reported at `now`. `typed` is whether the person did it.
    pub(crate) fn heard(&mut self, event: &Event, typed: bool, now: Instant) {
        match event {
            Event::FocusGained => self.in_front = Some(true),
            Event::FocusLost => self.in_front = Some(false),
            _ if typed => self.typed = now,
            _ => {}
        }
    }

    /// The person was in their editor until `now`, where the terminal reports nothing.
    pub(crate) fn edited(&mut self, now: Instant) {
        self.typed = now;
    }

    /// Whether they are looking elsewhere at `now`.
    pub(crate) fn away(&self, now: Instant) -> bool {
        match (self.in_front, self.known) {
            (Some(in_front), _) => !in_front,
            // A terminal reports changes alone, so one that would have done so has had none.
            (None, Known::Other) => now.saturating_duration_since(self.typed) >= AWAY,
            (None, _) => false,
        }
    }
}

#[cfg(test)]
mod tests;
