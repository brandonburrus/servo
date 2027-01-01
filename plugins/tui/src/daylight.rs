//! Whether the terminal's page is light or dark, for a theme that follows it.
//!
//! The terminal is asked for the color of its page with OSC 11. It answers through the same
//! line as the keyboard, where the reader takes the answer for keys: `Alt+]`, then each of its
//! characters, then `Alt+\` or `Ctrl+G`. [`Daylight`] picks those out before anybody sees them.
//! The report a terminal can send by itself when its theme changes (mode 2031) is no way to
//! learn it here: the reader swallows the keys typed after one. So the terminal is asked again
//! when it comes to the front, and every few seconds while it is there.

use crate::notify::Between;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use servo_agent_plugin_sdk::palette::Ground;
use tokio::time::{Instant, Sleep};

use crate::terminal::Events;

/// What asks a terminal for the color of its page.
pub(crate) const ASK: &str = "\x1b]11;?\x1b\\";

/// How long the page is unknown to one that has just been asked. Then it is taken for dark.
const PATIENCE: Duration = Duration::from_millis(300);

/// How often it is asked again while it is in front.
const EVERY: Duration = Duration::from_secs(5);

/// How long the start of an answer waits for the rest, before it is what somebody typed.
const REST: Duration = Duration::from_millis(100);

/// How long after the question an answer is still expected by whoever leaves.
const LATE: Duration = Duration::from_secs(1);

/// The longest an answer is, from `11;` on.
const LONGEST: usize = 40;

/// What is known of the page, for whatever is drawn next.
static PAGE: AtomicU8 = AtomicU8::new(DARK);
const DARK: u8 = 0;
const PAPER: u8 = 1;
const ASKED: u8 = 2;

/// Whether the theme in use follows the page, so that it is worth asking.
static FOLLOWED: AtomicBool = AtomicBool::new(false);

/// The page's ground, or `None` while the terminal is still to say.
pub(crate) fn ground() -> Option<Ground> {
    match PAGE.load(Ordering::Relaxed) {
        ASKED => None,
        PAPER => Some(Ground::Paper),
        _ => Some(Ground::Dark),
    }
}

/// Say whether the theme that is drawn with follows the page.
pub(crate) fn follow(follows: bool) {
    FOLLOWED.store(follows, Ordering::Relaxed);
}

/// Whether a terminal is known to say what color its page has.
///
/// One that does not know the question shows nothing for it, but would be asked for nothing.
pub(crate) fn tells(read: impl Fn(&str) -> String) -> bool {
    let (program, term) = (read("TERM_PROGRAM"), read("TERM"));
    // It answers with what it was told of the terminal around it, if anything.
    if matches!(Between::of(&read), Some(Between::Tmux | Between::Screen)) {
        return false;
    }
    let terms = [
        "xterm-kitty",
        "xterm-ghostty",
        "wezterm",
        "alacritty",
        "foot",
    ];
    let programs = [
        "ghostty",
        "WezTerm",
        "iTerm.app",
        "Apple_Terminal",
        "vscode",
    ];
    terms.contains(&term.as_str())
        || programs.contains(&program.as_str())
        || !read("WT_SESSION").is_empty()
}

/// The ground of the page an answer such as `11;rgb:1717/1515/1c1c` names.
fn read_answer(answer: &str) -> Option<Ground> {
    let color = answer.strip_prefix("11;")?;
    let (_, parts) = color.split_once(':')?;
    let mut parts = parts.split('/').map(|part| {
        // One to four digits, each a share of the most they can say.
        let most = 16f32.powi(part.len() as i32) - 1.0;
        let value = u32::from_str_radix(part, 16).ok()?;
        (part.len() <= 4).then_some(value as f32 / most)
    });
    let (red, green, blue) = (parts.next()??, parts.next()??, parts.next()??);
    let light = 0.299 * red + 0.587 * green + 0.114 * blue;
    Some(if light > 0.5 {
        Ground::Paper
    } else {
        Ground::Dark
    })
}

/// What the events so far are.
enum Reads {
    /// The start of an answer.
    Part,
    /// All of one.
    Whole(String),
    /// What somebody typed.
    Typed,
}

/// Read `held` as an answer.
fn reads(held: &[Event]) -> Reads {
    let mut answer = String::new();
    for (at, event) in held.iter().enumerate() {
        let Event::Key(key) = event else {
            return Reads::Typed;
        };
        let alt = key.modifiers == KeyModifiers::ALT;
        let ends = match key.code {
            _ if key.kind != KeyEventKind::Press => return Reads::Typed,
            KeyCode::Char(']') if at == 0 && alt => continue,
            _ if at == 0 => return Reads::Typed,
            KeyCode::Char('\\') if alt => true,
            KeyCode::Char('g') if key.modifiers == KeyModifiers::CONTROL => true,
            // The two bytes of the end came apart.
            KeyCode::Esc => continue,
            KeyCode::Char('\\') => held[at - 1] == Event::Key(KeyCode::Esc.into()),
            KeyCode::Char(ch)
                if (key.modifiers - KeyModifiers::SHIFT).is_empty()
                    && (ch.is_ascii_hexdigit() || ";:/rgba".contains(ch)) =>
            {
                answer.push(ch);
                false
            }
            _ => return Reads::Typed,
        };
        if ends {
            return Reads::Whole(answer);
        }
        let begun = &answer[..answer.len().min(3)];
        if !"11;".starts_with(begun) || answer.len() > LONGEST {
            return Reads::Typed;
        }
    }
    Reads::Part
}

/// The asking, and what the keyboard reads while an answer can come.
#[derive(Default)]
pub(crate) struct Daylight {
    /// Whether this terminal is one to ask.
    tells: bool,
    /// Whether it was asked and has not answered. It is not asked again until it has, so one
    /// that never does is asked once.
    out: bool,
    /// When it was asked last.
    asked: Option<Instant>,
    /// Whether it is asked again without waiting for the time.
    soon: bool,
    away: bool,
    /// What can be the start of an answer.
    held: Vec<Event>,
    /// What turned out to be none, for the reader.
    typed: std::collections::VecDeque<Event>,
    /// Wakes the reader for whichever comes next.
    alarm: Option<Pin<Box<Sleep>>>,
    changed: bool,
}

impl Daylight {
    /// Ask this terminal from now on, if the theme follows its page. Until it has answered
    /// nothing is known.
    pub(crate) fn begin(&mut self) {
        self.tells = true;
        if FOLLOWED.load(Ordering::Relaxed) {
            PAGE.store(ASKED, Ordering::Relaxed);
        }
    }

    /// Whether the terminal has to be asked now. It is taken to be when this says so.
    pub(crate) fn asks(&mut self) -> bool {
        if !self.tells || self.out || self.away || !FOLLOWED.load(Ordering::Relaxed) {
            return false;
        }
        let due = self.asked.is_none_or(|asked| asked.elapsed() >= EVERY);
        if !due && !self.soon {
            return false;
        }
        self.soon = false;
        self.out = true;
        self.asked = Some(Instant::now());
        true
    }

    /// Whether an answer can still be on its way, which nobody but this may read.
    pub(crate) fn is_out(&self) -> bool {
        self.out && self.asked.is_some_and(|asked| asked.elapsed() < LATE)
    }

    /// Whether the page turned out to be another one since this was last asked.
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn know(&mut self, ground: Ground) {
        let page = match ground {
            Ground::Paper => PAPER,
            Ground::Dark => DARK,
        };
        self.changed |= PAGE.swap(page, Ordering::Relaxed) != page;
    }

    /// The next event of `events` that is no answer.
    pub(crate) fn poll(
        &mut self,
        events: &mut Events,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Event>> {
        loop {
            if let Some(event) = self.typed.pop_front() {
                return Poll::Ready(Some(event));
            }
            match events.poll_next_unpin(cx) {
                Poll::Ready(Some(Ok(event))) => self.take_in(event),
                Poll::Ready(_) => return Poll::Ready(None),
                Poll::Pending if self.rings(cx) => {}
                Poll::Pending => return Poll::Pending,
            }
        }
    }

    fn take_in(&mut self, event: Event) {
        match event {
            Event::FocusLost => self.away = true,
            Event::FocusGained => (self.away, self.soon) = (false, true),
            _ => {}
        }
        if !self.out {
            self.typed.push_back(event);
            return;
        }
        self.held.push(event);
        match reads(&self.held) {
            Reads::Part => self.alarm = None,
            Reads::Whole(answer) => {
                self.held.clear();
                self.out = false;
                self.alarm = None;
                self.know(read_answer(&answer).unwrap_or(Ground::Dark));
            }
            Reads::Typed => {
                self.alarm = None;
                self.typed.extend(self.held.drain(..));
            }
        }
    }

    /// Whether a wait is over that lets something be read or known.
    fn rings(&mut self, cx: &mut Context<'_>) -> bool {
        let unknown = self.out && ground().is_none();
        let until = match (self.held.is_empty(), unknown, self.asked) {
            (false, ..) => Instant::now() + REST,
            (true, true, Some(asked)) => asked + PATIENCE,
            // The one who polls asks then.
            (true, _, Some(asked)) if self.tells && !self.out && !self.away => asked + EVERY,
            _ => {
                self.alarm = None;
                return false;
            }
        };
        let alarm = self
            .alarm
            .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(until)));
        if alarm.as_mut().poll(cx).is_pending() {
            return false;
        }
        self.alarm = None;
        if self.held.is_empty() {
            if unknown {
                self.know(Ground::Dark);
            }
            return false;
        }
        self.typed.extend(self.held.drain(..));
        true
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;

    use crossterm::event::KeyEvent;
    use futures::stream;

    use super::*;

    fn key(code: char, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(code), modifiers))
    }

    fn typed(text: &str) -> Vec<Event> {
        text.chars().map(|ch| key(ch, KeyModifiers::NONE)).collect()
    }

    fn answer(color: &str) -> Vec<Event> {
        let mut events = vec![key(']', KeyModifiers::ALT)];
        events.extend(typed(&format!("11;{color}")));
        events.push(key('\\', KeyModifiers::ALT));
        events
    }

    /// The events that are read out of `events`, which the terminal then has no more of.
    async fn read(daylight: &mut Daylight, events: Vec<Event>) -> Vec<Event> {
        let mut events: Events = stream::iter(events.into_iter().map(Ok))
            .chain(stream::pending())
            .boxed();
        let mut read = Vec::new();
        loop {
            let next = poll_fn(|cx| daylight.poll(&mut events, cx));
            match tokio::time::timeout(Duration::from_secs(1), next).await {
                Ok(event) => read.extend(event),
                Err(_) => return read,
            }
        }
    }

    fn asked() -> Daylight {
        follow(true);
        let mut daylight = Daylight::default();
        daylight.begin();
        assert_eq!(ground(), None);
        assert!(daylight.asks());
        daylight
    }

    #[test]
    fn an_answer_says_which_ground_the_page_is() {
        for (answer, ground) in [
            ("11;rgb:1717/1515/1c1c", Some(Ground::Dark)),
            ("11;rgb:ffff/ffff/ffff", Some(Ground::Paper)),
            ("11;rgb:fd/f6/e3", Some(Ground::Paper)),
            ("11;rgba:0000/0000/8000/ffff", Some(Ground::Dark)),
            ("11;rgb:ff/ff", None),
            ("11;", None),
        ] {
            assert_eq!(read_answer(answer), ground, "{answer}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_is_heard_and_nobody_sees_it() {
        let mut daylight = asked();
        let mut events = typed("ab");
        events.extend(answer("rgb:ffff/ffff/ffff"));
        events.extend(typed("cd"));
        assert_eq!(read(&mut daylight, events).await, typed("abcd"));
        assert_eq!(ground(), Some(Ground::Paper));
        assert!(daylight.take_changed() && !daylight.take_changed());
        assert!(!daylight.is_out());

        // Whoever comes back is asked for at once, and else it takes its time.
        assert!(!daylight.asks());
        read(&mut daylight, vec![Event::FocusLost]).await;
        tokio::time::advance(EVERY).await;
        assert!(!daylight.asks(), "nobody looks");
        read(&mut daylight, vec![Event::FocusGained]).await;
        assert!(daylight.asks());
        assert_eq!(ground(), Some(Ground::Paper), "it is known until then");
        read(&mut daylight, answer("rgb:0000/0000/0000")).await;
        assert_eq!(ground(), Some(Ground::Dark));
        assert!(!daylight.asks());
        tokio::time::advance(EVERY).await;
        assert!(daylight.asks());
    }

    #[tokio::test(start_paused = true)]
    async fn what_only_begins_like_an_answer_is_typed() {
        let mut daylight = asked();
        for text in ["", "1", "11;rgb:12", "12", "x"] {
            let mut events = vec![key(']', KeyModifiers::ALT)];
            events.extend(typed(text));
            assert_eq!(read(&mut daylight, events.clone()).await, events);
        }
        assert!(daylight.out, "it is still to come");
        // The end can come in two pieces, and as the other of the two there are.
        let mut events = answer("rgb:ffff/ffff/ffff");
        events.pop();
        events.push(Event::Key(KeyCode::Esc.into()));
        events.push(key('\\', KeyModifiers::NONE));
        assert_eq!(read(&mut daylight, events).await, []);
        assert_eq!(ground(), Some(Ground::Paper));
    }

    #[tokio::test(start_paused = true)]
    async fn a_terminal_that_says_nothing_is_dark_and_asked_once() {
        let mut daylight = asked();
        assert_eq!(read(&mut daylight, Vec::new()).await, []);
        assert_eq!(ground(), Some(Ground::Dark));
        assert!(daylight.take_changed());
        tokio::time::advance(EVERY * 3).await;
        assert!(!daylight.asks());
    }

    #[test]
    fn only_a_terminal_that_is_known_to_answer_is_asked() {
        let of = |set: &[(&str, &str)]| {
            tells(|name| {
                let found = set.iter().find(|(key, _)| *key == name);
                found
                    .map(|(_, value)| (*value).to_owned())
                    .unwrap_or_default()
            })
        };
        assert!(of(&[("TERM", "xterm-ghostty")]));
        assert!(of(&[
            ("TERM", "xterm-256color"),
            ("TERM_PROGRAM", "Apple_Terminal")
        ]));
        assert!(!of(&[("TERM", "xterm-256color")]));
        assert!(!of(&[("TERM", "tmux-256color"), ("TERM_PROGRAM", "tmux")]));
        assert!(!of(&[("TERM_PROGRAM", "ghostty"), ("TMUX", "/tmp/tmux-1")]));
    }
}
