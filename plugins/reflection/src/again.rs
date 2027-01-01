//! What the owner had to say again although it was written down: a line that they accepted, or a
//! memory that the session was told of.
//!
//! The first call points at the words and at the command that went against them, and code looks
//! both up. When a command did, a rule that asks before it can stop what the words did not.

use serde::Deserialize;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{Memories, PastWhat, SessionMemory};

use crate::kept::Shown;
use crate::observe;
use crate::suggest::{self, Does, Project, State, Suggestion};
use crate::text::{self, Text};

/// How long an accepted change is kept in view, in seconds.
const VIEW: i64 = 30 * 24 * 60 * 60;
/// The most of one session.
const MOST: usize = 3;
/// The longest start of a command that a rule is made of, in characters.
const START: usize = 100;

/// What the first call is told besides, when there is something that could come up again.
pub(crate) const LOOKS: &str = "\n\n\
     Then look for a rule that did not help. `rules` holds lines that the project's instructions \
     had before this session started. The agent may have gone against one of them, or against a \
     note with `was_listed` true, so that the user had to say it again. Add `again` to the \
     object, a list with one entry for each such rule: {\"rule\": \"...\", \"quotes\": [{\"n\": \
     20, \"text\": \"...\"}], \"command\": 14 or null, \"starts\": \"npm install\" or null}.\n\
     - `rule`: its `id`, or the name of the note.\n\
     - `quotes`: what the user typed to say it again, exactly as it stands.\n\
     - `command`: the `n` of a command that the agent ran against the rule before the user said \
     it again, when there is one.\n\
     - `starts`: the first words of that command, as many as it takes to see from them alone \
     that the rule is broken.\n\
     Leave out a rule that the user only mentioned or changed, and one that the agent kept to. \
     Most sessions have none, and an empty list is a good answer.";

/// The part of the answer's schema that goes with [`LOOKS`].
pub(crate) fn seen_schema() -> Value {
    json!({ "type": "array", "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["rule", "quotes", "command", "starts"],
        "properties": {
            "rule": { "type": "string" },
            "quotes": { "type": "array", "items": observe::quote_schema() },
            "command": { "type": ["integer", "null"] },
            "starts": { "type": ["string", "null"] }
        }
    } })
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    again: Vec<Seen>,
}

#[derive(Deserialize)]
struct Seen {
    rule: String,
    #[serde(default)]
    quotes: Vec<Quote>,
    command: Option<u64>,
    starts: Option<String>,
}

#[derive(Deserialize)]
struct Quote {
    n: u64,
    text: String,
}

/// Something that was written down before a session started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    /// The suggestion that it was, or the name of a memory.
    pub(crate) id: String,
    pub(crate) says: String,
    /// The file that has it, and since when. `None` for a memory.
    pub(crate) file: Option<(String, i64)>,
}

/// The lines among `there` that a session was told of which started at `started`, and that the
/// files still have. It reads files.
pub(crate) fn accepted(project: &Project, there: &[Suggestion], started: i64) -> Vec<Rule> {
    let in_view = there.iter().filter_map(|one| match (&one.does, one.state) {
        (Does::Line { line, .. }, State::Accepted) => Some((one, line, one.decided?)),
        _ => None,
    });
    let in_view: Vec<_> = in_view
        .filter(|(.., since)| (0..VIEW).contains(&(started - since)))
        .collect();
    if in_view.is_empty() {
        return Vec::new();
    }
    let files = project.files(&project.sources.find(&project.root));
    let rules = in_view.into_iter().filter_map(|(one, line, since)| {
        let (_, path, _) = files.iter().find(|(.., text)| text.contains(line))?;
        Some(Rule {
            id: one.id.clone(),
            says: line.clone(),
            file: Some((path.clone(), since)),
        })
    });
    rules.collect()
}

/// The memories of the project that the session was told of.
pub(crate) fn listed(memories: &Memories, start: &[SessionMemory]) -> Vec<Rule> {
    let notes = memories.notes.iter().filter(|note| !note.everywhere);
    let notes = notes.filter(|note| observe::started(note, start).is_some_and(|it| it.listed));
    let rules = notes.map(|note| Rule {
        id: note.name.clone(),
        says: note.about.clone(),
        file: None,
    });
    rules.collect()
}

/// The lines as the first call reads them. The memories it has already.
pub(crate) fn input(rules: &[Rule]) -> Value {
    let lines = rules.iter().filter(|rule| rule.file.is_some());
    lines
        .map(|rule| json!({ "id": rule.id, "line": rule.says }))
        .collect()
}

/// A rule that the owner had to say again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Again {
    pub(crate) rule: Rule,
    pub(crate) quotes: Vec<String>,
    /// All that they typed in the messages that the quotes are from.
    messages: Vec<String>,
    /// The command that went against it, and how it starts.
    ran: Option<(String, String)>,
}

const NO_RULE: &str = "it names no rule that the session was told of";
const NOT_SAID: &str = "you did not type that again";

/// The rules of `rules` that `answer` names and that the owner said again in `text`, and why
/// others were dropped.
pub(crate) fn check(answer: &str, text: &Text, rules: &[Rule]) -> (Vec<Again>, Vec<&'static str>) {
    let answer: Option<Answer> = crate::answer(answer);
    let seen = answer.map(|answer| answer.again).unwrap_or_default();
    let (mut found, mut dropped): (Vec<Again>, _) = (Vec::new(), Vec::new());
    for seen in seen.into_iter().take(MOST) {
        // It was looked at when that was new.
        if !seen.quotes.iter().any(|quote| text.is_new(quote.n)) {
            continue;
        }
        match look_up(seen, text, rules) {
            Ok(again) if found.iter().any(|one| one.rule == again.rule) => {}
            Ok(again) => found.push(again),
            Err(why) => dropped.push(why),
        }
    }
    (found, dropped)
}

fn look_up(seen: Seen, text: &Text, rules: &[Rule]) -> Result<Again, &'static str> {
    let rule = rules.iter().find(|rule| rule.id == seen.rule);
    let rule = rule.ok_or(NO_RULE)?.clone();
    let mut messages = Vec::new();
    for quote in &seen.quotes {
        let words = text.part(quote.n).and_then(text::owners);
        let words = words.filter(|words| text::has_typed(words, &quote.text));
        let typed = words.and_then(text::typed).ok_or(NOT_SAID)?;
        if !messages.contains(&typed) {
            messages.push(typed);
        }
    }
    let first = seen.quotes.iter().map(|quote| quote.n).min();
    let ran = seen.command.filter(|at| first.is_some_and(|n| *at < n));
    let ran = ran.and_then(|at| match text.part(at) {
        Some(PastWhat::Command(command)) if !command.by_owner => Some(&command.line),
        _ => None,
    });
    let ran = ran.and_then(|line| {
        let starts = start_in(line, &seen.starts?)?;
        Some((crate::weaken::masked(line), starts))
    });
    Ok(Again {
        rule,
        quotes: seen.quotes.into_iter().map(|quote| quote.text).collect(),
        messages,
        ran,
    })
}

/// Whether a command ends with `word`.
fn is_end(word: &str) -> bool {
    ["&&", "||", "|", ";", "&"].contains(&word) || word.ends_with(';')
}

/// `starts` as one command of `line` starts with it, by whole words. An entry is held against
/// each command of a line by itself, so one with `cd web && ` before it would never apply.
fn start_in(line: &str, starts: &str) -> Option<String> {
    let words: Vec<&str> = starts.split_whitespace().collect();
    let commands = words.split_inclusive(|word| is_end(word)).map(|command| {
        let words = command.iter().map(|word| word.trim_end_matches(';'));
        let words = words.filter(|word| !word.is_empty() && !is_end(word));
        words.collect::<Vec<_>>()
    });
    let mut commands: Vec<_> = commands.filter(|words| !words.is_empty()).collect();
    if commands.len() > 1 {
        commands.retain(|words| words[0] != "cd");
    }
    // With two of them nothing says which one it was.
    let [wanted] = commands.as_slice() else {
        return None;
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let is_start = |at: usize| at.checked_sub(1).is_none_or(|at| is_end(words[at]));
    let is_there = (0..words.len()).any(|at| {
        let here = words[at..].iter().zip(wanted);
        is_start(at)
            && words.len() - at >= wanted.len()
            && here
                .clone()
                .all(|(word, it)| word.trim_end_matches(';') == *it)
    });
    let starts = wanted.join(" ");
    (starts.chars().count() <= START && is_there).then_some(starts)
}

impl Again {
    /// The rule for commands that stops it, and what that rests on. `on` is when the session was.
    pub(crate) fn stronger(&self, on: i64) -> Option<(Does, Shown)> {
        let (command, starts) = self.ran.as_ref()?;
        let does = suggest::rule(starts, false)?;
        let (file, since) = self.rule.file.clone().unzip();
        let from = Shown::Again {
            rule: self.rule.says.clone(),
            file,
            since,
            on,
            ran: command.clone(),
            said: self.messages.clone(),
        };
        Some((does, from))
    }

    /// What is kept with the accepted line.
    pub(crate) fn repeated(&self, on: i64) -> suggest::Repeated {
        suggest::Repeated {
            on,
            said: self.messages.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
