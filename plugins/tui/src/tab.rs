//! What the terminal's tab says of the session: its name with how it stands, and the
//! terminal's own progress bar.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::OwnerNotice;

use crate::app::App;
use crate::notify::{Between, Known};

/// How often a bar that goes on is sent again: Ghostty takes one away that has not been heard
/// of for 15 seconds.
const AGAIN: Duration = Duration::from_secs(5);

/// How the session stands, as far as a tab says it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stands {
    #[default]
    Idle,
    Works,
    /// It asks something, which nothing goes on without.
    Asks,
    /// It is through, and nobody has looked since.
    Done,
}

impl Stands {
    /// How the session of `app` stands after `self`, with nobody looking when `away`.
    pub(crate) fn next(self, app: &App, away: bool) -> Self {
        if app.asks() || app.startup.is_some() {
            Self::Asks
        } else if app.status.busy() {
            Self::Works
        } else if away && self != Self::Idle {
            Self::Done
        } else {
            Self::Idle
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Idle => "",
            Self::Works => "● ",
            Self::Asks => "? ",
            Self::Done => "✓ ",
        }
    }

    /// The bar: one that runs to and fro, one that waits in amber, or none.
    fn bar(self) -> &'static str {
        match self {
            Self::Works => "3",
            Self::Asks => "4;100",
            Self::Idle | Self::Done => "0",
        }
    }
}

/// The name of a tab: `● Fix the rounding · shop`.
pub(crate) fn name(stands: Stands, title: Option<&str>, folder: &str) -> String {
    // Without a control character, which would end the sequence early.
    let title = OwnerNotice::heading(title);
    let folder = folder.trim_end_matches('/').rsplit('/').next();
    match folder.filter(|folder| !folder.is_empty()) {
        Some(folder) => {
            let folder = OwnerNotice::heading(Some(folder));
            format!("{}{title} · {folder}", stands.mark())
        }
        None => format!("{}{title}", stands.mark()),
    }
}

/// What this terminal takes about its tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Takes {
    name: bool,
    bar: bool,
}

impl Takes {
    /// What the terminal this process runs in takes.
    pub(crate) fn here() -> Self {
        Self::of(Known::here(), |name| {
            std::env::var(name).unwrap_or_default()
        })
    }

    /// The bar shares its sequence with notifications, so it goes only to a terminal that is
    /// known to have it: another one could say `4;3` to the person.
    fn of(known: Known, read: impl Fn(&str) -> String) -> Self {
        let term = read("TERM");
        let version = read("TERM_PROGRAM_VERSION");
        let bar = match known {
            // Those too old to draw one drop it.
            Known::Kitty | Known::Ghostty => true,
            Known::ITerm => at_least(&version, [3, 6, 6]),
            Known::WezTerm => false,
            Known::Other => {
                !read("WT_SESSION").is_empty() && Between::of(&read) != Some(Between::Tmux)
            }
        };
        Self {
            // The Linux console prints what it does not know.
            name: !matches!(term.as_str(), "" | "dumb" | "linux"),
            bar,
        }
    }
}

/// Whether `version`, such as `3.6.6beta1`, is `least` or later.
fn at_least(version: &str, least: [u32; 3]) -> bool {
    let mut parts = version.split('.').map(|part| {
        let digits = part.find(|ch: char| !ch.is_ascii_digit());
        part[..digits.unwrap_or(part.len())].parse().unwrap_or(0)
    });
    let found: [u32; 3] = std::array::from_fn(|_| parts.next().unwrap_or(0));
    found >= least
}

/// What the tab was last told, so that it is told only what is new.
#[derive(Debug, Default)]
pub(crate) struct Tab {
    named: Option<String>,
    bar: Option<(&'static str, Instant)>,
}

impl Tab {
    /// What tells the terminal, which takes `takes`, that the tab is called `name` and the
    /// session stands as `stands` does at `now`. Empty when it knows.
    pub(crate) fn says(
        &mut self,
        takes: Takes,
        name: String,
        stands: Stands,
        now: Instant,
    ) -> String {
        let mut said = String::new();
        if takes.name && self.named.as_ref() != Some(&name) {
            if self.named.is_none() {
                // The name it had is kept by the terminal until it is given back.
                said.push_str("\x1b[22;2t");
            }
            said.push_str(&format!("\x1b]2;{name}\x1b\\"));
            self.named = Some(name);
        }
        let bar = stands.bar();
        let known = match self.bar {
            Some((told, at)) => told == bar && (bar == "0" || now.duration_since(at) < AGAIN),
            None => bar == "0",
        };
        if takes.bar && !known {
            said.push_str(&format!("\x1b]9;4;{bar}\x1b\\"));
            self.bar = Some((bar, now));
        }
        said
    }

    /// What gives the tab back as it was.
    pub(crate) fn given_back(&mut self) -> String {
        let mut said = String::new();
        if self.bar.take().is_some_and(|(bar, _)| bar != "0") {
            said.push_str("\x1b]9;4;0\x1b\\");
        }
        if self.named.take().is_some() {
            // An empty name is the terminal's own one, for those that keep none.
            said.push_str("\x1b]2;\x1b\\\x1b[23;2t");
        }
        said
    }
}

/// The tab of the terminal this process has, which whoever gives the terminal back can reach.
static TAB: Mutex<Tab> = Mutex::new(Tab {
    named: None,
    bar: None,
});

/// What tells the terminal that its tab is called `name`, as [`Tab::says`] does.
pub(crate) fn says(takes: Takes, name: String, stands: Stands) -> String {
    match TAB.try_lock() {
        Ok(mut tab) => tab.says(takes, name, stands, Instant::now()),
        Err(_) => String::new(),
    }
}

/// What gives the tab back as it was, once.
pub(crate) fn given_back() -> String {
    // A panic can come while it is held, and must not wait for it.
    TAB.try_lock()
        .map_or_else(|_| String::new(), |mut tab| tab.given_back())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn takes(known: Known, set: &[(&str, &str)]) -> Takes {
        Takes::of(known, |name| {
            let found = set.iter().find(|(key, _)| *key == name);
            found
                .map(|(_, value)| (*value).to_owned())
                .unwrap_or_default()
        })
    }

    const ALL: Takes = Takes {
        name: true,
        bar: true,
    };

    #[test]
    fn a_tab_has_the_name_the_folder_and_how_it_stands() {
        let title = Some("Fix the rounding");
        assert_eq!(
            name(Stands::Works, title, "~/shop"),
            "● Fix the rounding · shop"
        );
        assert_eq!(
            name(Stands::Asks, title, "/shop/"),
            "? Fix the rounding · shop"
        );
        assert_eq!(name(Stands::Done, title, ""), "✓ Fix the rounding");
        assert_eq!(name(Stands::Idle, None, "~/shop"), "Servo · shop");
        let hostile = name(Stands::Idle, Some("a\x1b\\\x07b"), "c\x1bd");
        assert!(!hostile.contains(char::is_control), "{hostile:?}");
    }

    #[test]
    fn it_is_told_what_is_new_and_a_bar_that_goes_on_again() {
        let mut tab = Tab::default();
        let start = Instant::now();
        let mut says = |name: &str, stands, after| {
            tab.says(
                ALL,
                name.to_owned(),
                stands,
                start + Duration::from_secs(after),
            )
        };
        assert_eq!(says("a", Stands::Idle, 0), "\x1b[22;2t\x1b]2;a\x1b\\");
        assert_eq!(says("a", Stands::Idle, 60), "");
        assert_eq!(
            says("b", Stands::Works, 61),
            "\x1b]2;b\x1b\\\x1b]9;4;3\x1b\\"
        );
        assert_eq!(says("b", Stands::Works, 63), "");
        assert_eq!(says("b", Stands::Works, 66), "\x1b]9;4;3\x1b\\");
        assert_eq!(says("b", Stands::Asks, 67), "\x1b]9;4;4;100\x1b\\");
        assert_eq!(says("b", Stands::Done, 68), "\x1b]9;4;0\x1b\\");
        assert_eq!(says("b", Stands::Done, 99), "");
        assert_eq!(tab.given_back(), "\x1b]2;\x1b\\\x1b[23;2t");
        assert_eq!(tab.given_back(), "");
    }

    #[test]
    fn a_terminal_is_told_only_what_it_takes() {
        let term = ("TERM", "xterm-256color");
        let version = |version| [term, ("TERM_PROGRAM_VERSION", version)];
        assert_eq!(takes(Known::Kitty, &[term]), ALL);
        assert_eq!(takes(Known::ITerm, &version("3.6.6")), ALL);
        assert_eq!(takes(Known::ITerm, &version("3.10.0beta2")), ALL);
        assert!(!takes(Known::ITerm, &version("3.6.5")).bar);
        assert!(!takes(Known::ITerm, &[term]).bar);
        assert!(!takes(Known::Other, &[term]).bar);
        assert_eq!(takes(Known::Other, &[term, ("WT_SESSION", "1")]), ALL);
        assert_eq!(takes(Known::Other, &[("TERM", "linux")]), Takes::default());

        let mut tab = Tab::default();
        let said = tab.says(
            Takes::default(),
            "a".to_owned(),
            Stands::Works,
            Instant::now(),
        );
        assert_eq!(said + &tab.given_back(), "");
    }
}
