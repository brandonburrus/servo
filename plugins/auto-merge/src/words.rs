//! What is typed after `/auto-merge`.

use crate::settings::{Merge, Settings, Switch};

/// What the owner asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// Take care of these pull requests, or of whichever there is.
    Start {
        numbers: Vec<u64>,
        /// What the words say is to be done, when there are any. It is all that is.
        settings: Option<Settings>,
    },
    Status(Option<u64>),
    /// Stop these, or all.
    Stop(Vec<u64>),
    Configure,
}

/// The words that turn something on, and what each is for.
fn turned_on() -> impl Iterator<Item = (&'static str, &'static str)> {
    let switches = Switch::ALL.into_iter().map(|switch| {
        let says = match switch {
            Switch::Conflicts => "Wake it for conflicts and an outdated branch",
            Switch::Ci => "Wake it for failed checks",
            Switch::Comments => "Wake it for review comments",
            Switch::Resolve => "Let it resolve comments",
            Switch::Reply => "Let it reply to comments",
        };
        (switch.name(), says)
    });
    switches.chain([(ALL, "All of these")])
}

/// The first words that ask for something else than to start, and what each is for.
pub(crate) const VERBS: [(&str, &str); 3] = [
    ("status", "Your pull requests and how they stand"),
    ("stop", "Turn it off"),
    ("configure", "Change your defaults"),
];

const ALL: &str = "all";
const MERGE: &str = "merge=";

/// The number that `word` writes, with or without a `#`.
pub(crate) fn number(word: &str) -> Option<u64> {
    let digits = word.strip_prefix('#').unwrap_or(word);
    let plain = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    digits.parse().ok().filter(|number| plain && *number > 0)
}

/// Read `args`.
///
/// # Errors
///
/// What is wrong with them, for the owner.
pub(crate) fn read(args: &str) -> Result<Asked, String> {
    let mut words = args.split_whitespace();
    let first = words.clone().next();
    match first {
        Some("status") => {
            let rest: Vec<&str> = words.skip(1).collect();
            match rest.as_slice() {
                [] => Ok(Asked::Status(None)),
                [one] => number(one)
                    .map(|number| Asked::Status(Some(number)))
                    .ok_or_else(|| not_a_number(one)),
                _ => Err("status takes one pull request".to_owned()),
            }
        }
        Some("stop") => words
            .skip(1)
            .map(|word| number(word).ok_or_else(|| not_a_number(word)))
            .collect::<Result<_, _>>()
            .map(Asked::Stop),
        Some("configure") => match words.nth(1) {
            None => Ok(Asked::Configure),
            Some(_) => Err("configure takes nothing after it".to_owned()),
        },
        _ => start(words),
    }
}

fn start<'a>(words: impl Iterator<Item = &'a str>) -> Result<Asked, String> {
    let mut numbers = Vec::new();
    let mut settings: Option<Settings> = None;
    for word in words {
        if let Some(number) = number(word) {
            if !numbers.contains(&number) {
                numbers.push(number);
            }
            continue;
        }
        let set = settings.get_or_insert(Settings::NOTHING);
        if let Some(merge) = word.strip_prefix(MERGE) {
            set.merge = Merge::named(merge)
                .ok_or_else(|| format!("merge={merge} is not one of none, ask, and auto"))?;
            continue;
        }
        if word == ALL {
            for switch in Switch::ALL {
                set.set(switch, true);
            }
            continue;
        }
        let switch = Switch::named(word).ok_or_else(|| unknown(word))?;
        set.set(switch, true);
        // It has to hear of a comment to do something about it.
        if matches!(switch, Switch::Resolve | Switch::Reply) {
            set.comments = true;
        }
    }
    Ok(Asked::Start { numbers, settings })
}

fn not_a_number(word: &str) -> String {
    format!("{word} is not the number of a pull request")
}

fn unknown(word: &str) -> String {
    let words: Vec<&str> = turned_on().map(|(word, _)| word).collect();
    let verbs: Vec<&str> = VERBS.iter().map(|(word, _)| *word).collect();
    format!(
        "{word} is not one of {}, merge=none|ask|auto, {}, or a pull request's number",
        words.join(", "),
        verbs.join(", ")
    )
}

/// Where the last word of `args` begins.
pub(crate) fn last_word(args: &str) -> usize {
    args.trim_end_matches(|letter: char| !letter.is_whitespace())
        .len()
}

/// What can stand where the last word of `args` is: each word with what it is for.
/// `numbers` are the pull requests that can be named, each with its title.
pub(crate) fn complete(args: &str, numbers: &[(u64, String)]) -> Vec<(String, String)> {
    let (before, typed) = args.split_at(last_word(args));
    let given: Vec<&str> = before.split_whitespace().collect();
    let hashed = typed.starts_with('#');
    let digits = typed.strip_prefix('#').unwrap_or(typed);
    let pulls = numbers.iter().filter_map(|(number, title)| {
        let there = given.iter().any(|word| self::number(word) == Some(*number));
        let begins = number.to_string().starts_with(digits);
        let spelled = if hashed {
            format!("#{number}")
        } else {
            number.to_string()
        };
        (begins && !there).then(|| (spelled, title.clone()))
    });
    let own = |(word, says): &(&str, &str)| ((*word).to_owned(), (*says).to_owned());
    let mut found: Vec<(String, String)> =
        match given.first() {
            Some(&"status") if given.len() == 1 => pulls.collect(),
            Some(&"stop") => pulls.collect(),
            Some(&("status" | "configure")) => Vec::new(),
            first => {
                let mut all: Vec<_> = turned_on()
                    .filter(|(word, _)| !given.contains(word))
                    .map(|word| own(&word))
                    .collect();
                if !given.iter().any(|word| word.starts_with(MERGE)) {
                    all.extend(Merge::ALL.iter().map(|merge| {
                        (format!("{MERGE}{}", merge.name()), merge.note().to_owned())
                    }));
                }
                if first.is_none() {
                    all.extend(VERBS.iter().map(own));
                }
                all.retain(|(word, _)| word.starts_with(typed));
                pulls.chain(all).collect()
            }
        };
    found.dedup();
    found
}

#[cfg(test)]
mod tests;
