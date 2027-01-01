//! The colors of a workflow's file, for a reply that has one and for the page that shows it.

use std::collections::BTreeSet;
use std::ops::Range;

use servo_agent_plugin_sdk::helpers::front_matter;
use servo_agent_plugin_sdk::{Code, Role, Snippet, SnippetInk as Ink, SnippetReader, SnippetSpan};

use crate::check::check;
use crate::file::{Step, Workflow, parse};

/// The words of a setting that are the format's own.
const WORDS: [&str; 24] = [
    "a", "all", "and", "any", "at", "default", "in", "least", "most", "no", "none", "of",
    "optional", "or", "parallel", "row", "skip", "stop", "time", "times", "to", "until", "up",
    "yes",
];

/// Knows a workflow that could be started as it is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reader;

impl SnippetReader for Reader {
    fn read(&self, text: &str) -> Option<Snippet> {
        // Nearly every block of code ends here.
        let front = front_matter::split(text).ok()??;
        if !front.yaml.contains("name") {
            return None;
        }
        let workflow = parse(text).ok()?;
        if !check(&workflow).is_empty() {
            return None;
        }
        Some(Snippet::new(
            "workflow",
            Role::Workflow,
            Painter::of(&workflow).lines(text),
        ))
    }
}

struct Painter {
    /// The names of the steps, the longest first, so that one is not taken for the start of
    /// another.
    steps: Vec<String>,
    /// The lines of their headings.
    headings: BTreeSet<usize>,
    /// The inputs and the entries of `for each`.
    known: BTreeSet<String>,
}

type Line = Vec<SnippetSpan>;

fn add(line: &mut Line, text: &str, ink: Ink) {
    if text.is_empty() {
        return;
    }
    match line.last_mut() {
        Some(last) if last.ink == ink => last.text.push_str(text),
        _ => line.push(SnippetSpan::new(text, ink)),
    }
}

fn is_word(letter: char) -> bool {
    letter.is_alphanumeric() || letter == '_'
}

impl Painter {
    fn of(workflow: &Workflow) -> Self {
        let inputs = workflow.inputs.iter().map(|input| input.field.name.clone());
        let mut painter = Self {
            steps: Vec::new(),
            headings: BTreeSet::new(),
            known: inputs.collect(),
        };
        painter.learn(&workflow.steps);
        painter
            .steps
            .sort_by_key(|name| std::cmp::Reverse(name.len()));
        painter
    }

    fn learn(&mut self, steps: &[Step]) {
        for step in steps {
            self.steps.push(step.name.clone());
            self.headings.insert(step.line as usize);
            self.known
                .extend(step.each.iter().map(|each| each.entry.clone()));
            self.learn(step.steps());
        }
    }

    fn lines(&self, text: &str) -> Vec<Line> {
        let mut painted = Vec::new();
        // The last of the lines above the steps, which is a mark as the first is.
        let front = front_matter::split(text).ok().flatten();
        let end = front.map_or(0, |front| front.body_line() - 1);
        let mut block = "";
        // Whether settings can still come, which stand right below a heading.
        let mut has_settings = false;
        for (at, text) in text.lines().enumerate() {
            let mut line = Line::new();
            if at < end {
                if at == 0 || at + 1 == end {
                    add(&mut line, text, Ink::Mark);
                } else {
                    let is_inside = text.starts_with([' ', '\t']);
                    if !is_inside {
                        block = text.split(':').next().unwrap_or_default();
                    }
                    self.front(text, block, is_inside, &mut line);
                }
            } else if self.headings.contains(&(at + 1)) {
                let name = text.trim_start_matches('#').trim_start();
                add(&mut line, &text[..text.len() - name.len()], Ink::Mark);
                add(&mut line, name, Ink::Part);
                has_settings = true;
            } else if let Some(setting) = text.strip_prefix("- ").filter(|_| has_settings) {
                add(&mut line, "- ", Ink::Mark);
                self.setting(setting, &mut line);
            } else {
                has_settings &= text.trim().is_empty();
                self.prose(text, &mut line);
            }
            painted.push(line);
        }
        painted
    }

    /// A line above the steps. `block` is the key that it is, or that it is under.
    fn front(&self, text: &str, block: &str, is_inside: bool, line: &mut Line) {
        // The type of an input can have a colon in it, but not one before a space.
        let at = text.find(": ").or_else(|| {
            let ends = text.trim_end().ends_with(':');
            ends.then(|| text.trim_end().len() - 1)
        });
        let Some(at) = at.filter(|_| !is_inside || block != "description") else {
            return add(line, text, Ink::Plain);
        };
        let (key, value) = (&text[..at], &text[at + 1..]);
        match is_inside && block == "inputs" {
            true => typed(key, line),
            false => add(line, key, Ink::Code(Code::Keyword)),
        }
        add(line, ":", Ink::Mark);
        match block {
            "name" => add(line, value, Ink::Name),
            "limits" if is_inside => self.words(value, line),
            "limits" => limits(value, line),
            _ => add(line, value, Ink::Plain),
        }
    }

    /// A setting of a step, behind its `- `.
    fn setting(&self, text: &str, line: &mut Line) {
        let (key, value) = match text.find(':') {
            Some(at) => (&text[..at], Some(&text[at + 1..])),
            None => (text, None),
        };
        add(line, key, Ink::Code(Code::Keyword));
        let Some(value) = value else {
            return;
        };
        add(line, ":", Ink::Mark);
        match key.trim() {
            "outputs" => typed(value, line),
            "run" => self.prose(value, line),
            "agent" | "model" | "effort" | "skills" => add(line, value, Ink::Plain),
            _ => self.words(value, line),
        }
    }

    /// Text that an agent or a shell gets, which only has names in it.
    fn prose(&self, text: &str, line: &mut Line) {
        let mut rest = text;
        while let Some(range) = name_in(rest) {
            add(line, &rest[..range.start], Ink::Plain);
            self.named(&rest[range.clone()], line);
            rest = &rest[range.end..];
        }
        add(line, rest, Ink::Plain);
    }

    /// `{{` with a name and `}}`.
    fn named(&self, text: &str, line: &mut Line) {
        let name = &text[2..text.len() - 2];
        add(line, "{{", Ink::Mark);
        match self.step_at(name.trim_start()) {
            Some(step) => {
                let from = name.len() - name.trim_start().len();
                add(line, &name[..from], Ink::Plain);
                add(line, step, Ink::Part);
                fields(&name[from + step.len()..], line);
            }
            None => fields(name, line),
        }
        add(line, "}}", Ink::Mark);
    }

    /// The name of a step that `text` begins with.
    fn step_at<'a>(&self, text: &'a str) -> Option<&'a str> {
        let mut steps = self.steps.iter();
        let step = steps.find(|step| {
            let rest = text.strip_prefix(step.as_str());
            rest.is_some_and(|rest| !rest.starts_with(is_word))
        })?;
        Some(&text[..step.len()])
    }

    /// A value of the format itself, such as a condition.
    fn words(&self, text: &str, line: &mut Line) {
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            if name_in(rest).is_some_and(|range| range.start == 0) {
                let range = name_in(rest).unwrap_or_default();
                self.named(&rest[range.clone()], line);
                rest = &rest[range.end..];
                continue;
            }
            if let Some(step) = self.step_at(rest) {
                add(line, step, Ink::Part);
                rest = &rest[step.len()..];
                if let Some(field) = rest.strip_prefix('.') {
                    let end = field.find(|c| !is_word(c)).unwrap_or(field.len());
                    fields(&rest[..=end], line);
                    rest = &field[end..];
                }
                continue;
            }
            if !is_word(first) {
                let ink = match first.is_whitespace() {
                    true => Ink::Plain,
                    false => Ink::Mark,
                };
                add(line, &rest[..first.len_utf8()], ink);
                rest = &rest[first.len_utf8()..];
                continue;
            }
            let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            let word = &rest[..end];
            let ink = if first.is_ascii_digit() {
                Ink::Code(Code::Constant)
            } else if self.known.contains(word) {
                Ink::Code(Code::Variable)
            } else if WORDS.contains(&word) {
                Ink::Code(Code::Keyword)
            } else {
                Ink::Plain
            };
            add(line, word, ink);
            rest = &rest[end..];
        }
    }
}

/// Where the first `{{name}}` of `text` is.
fn name_in(text: &str) -> Option<Range<usize>> {
    let from = text.find("{{")?;
    let to = text[from + 2..].find("}}")?;
    Some(from..from + 2 + to + 2)
}

/// Names with points between them.
fn fields(text: &str, line: &mut Line) {
    for (at, field) in text.split('.').enumerate() {
        if at > 0 {
            add(line, ".", Ink::Mark);
        }
        add(line, field, Ink::Code(Code::Variable));
    }
}

/// Names, each with its type in parentheses.
fn typed(text: &str, line: &mut Line) {
    let mut depth = 0_usize;
    let mut is_value = false;
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let is_part = |c: char| is_word(c) || (depth > 0 && "/-".contains(c));
        if is_part(first) {
            let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
            let word = &rest[..end];
            let ink = match (depth, word) {
                (0, _) => Code::Variable,
                (_, "default" | "optional") if !is_value => Code::Keyword,
                _ if is_value => Code::Constant,
                _ => Code::Type,
            };
            add(line, word, Ink::Code(ink));
            is_value |= depth > 0 && word == "default";
            rest = &rest[end..];
            continue;
        }
        match first {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                is_value = false;
            }
            _ => {}
        }
        let ink = match first.is_whitespace() {
            true => Ink::Plain,
            false => Ink::Mark,
        };
        add(line, &rest[..first.len_utf8()], ink);
        rest = &rest[first.len_utf8()..];
    }
}

/// The limits on one line, as in `{ cost: 3, time: 20 minutes }`.
fn limits(text: &str, line: &mut Line) {
    let mut is_key = true;
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let is_part = |c: char| is_word(c) || c == '.';
        let end = match is_part(first) {
            true => rest.find(|c| !is_part(c)).unwrap_or(rest.len()),
            false => first.len_utf8(),
        };
        let ink = match first {
            _ if first.is_ascii_digit() => Ink::Code(Code::Constant),
            _ if is_part(first) && is_key => Ink::Code(Code::Keyword),
            _ if is_part(first) || first.is_whitespace() => Ink::Plain,
            _ => Ink::Mark,
        };
        is_key = match first {
            '{' | ',' => true,
            ':' => false,
            _ => is_key,
        };
        add(line, &rest[..end], ink);
        rest = &rest[end..];
    }
}

#[cfg(test)]
mod tests;
