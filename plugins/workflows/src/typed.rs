//! The inputs of a workflow as a person types them after its name:
//! `file=src/cart.rs score=9 and mind the tests`.

use servo_agent_sdk::{Completion, CompletionKind, FormInput, InputTakes};

use crate::file::{Input, Workflow};
use crate::given::Given;
use crate::show;
use crate::value::Type;

/// One word at the start of `text`, and how long it is there with its quotes.
///
/// A quote that does not end takes the rest.
fn word(text: &str) -> (String, usize) {
    let mut read = String::new();
    let mut quoted = false;
    let mut chars = text.char_indices();
    while let Some((at, char)) = chars.next() {
        match char {
            '"' => quoted = !quoted,
            '\\' if quoted && text[at + 1..].starts_with(['"', '\\']) => {
                read.extend(chars.next().map(|(_, char)| char));
            }
            _ if char.is_whitespace() && !quoted => return (read, at),
            _ => read.push(char),
        }
    }
    (read, text.len())
}

/// The `name=value` words at the start of `text`, and where what follows them begins.
fn leading(workflow: &Workflow, text: &str) -> (Given, usize) {
    let mut given = Given::new();
    let mut at = 0;
    loop {
        let rest = &text[at..];
        let from = at + (rest.len() - rest.trim_start().len());
        let rest = &text[from..];
        let Some((input, value)) = named(workflow, rest) else {
            return (given, from);
        };
        let (read, length) = word(value);
        let values: &mut Vec<String> = given.entry(input.field.name.clone()).or_default();
        values.push(read);
        at = from + (rest.len() - value.len()) + length;
    }
}

/// The input that `text` begins with as `name=`, and what stands after that.
fn named<'a, 'b>(workflow: &'a Workflow, text: &'b str) -> Option<(&'a Input, &'b str)> {
    let (name, value) = text.split_once('=')?;
    let input = workflow.inputs.iter().find(|it| it.field.name == name)?;
    Some((input, value))
}

/// What `text` gives for each input. Text after the named ones is for the first that is
/// needed and has none, or else for the first that can be left out.
///
/// # Errors
///
/// Says that no input is left for that text.
pub(crate) fn read(workflow: &Workflow, text: &str) -> Result<Given, String> {
    let (mut given, from) = leading(workflow, text);
    let rest = text[from..].trim();
    if rest.is_empty() {
        return Ok(given);
    }
    let mut free = workflow
        .inputs
        .iter()
        .filter(|input| !given.contains_key(&input.field.name));
    let needed = free
        .clone()
        .find(|input| !input.optional && input.default.is_none());
    let Some(input) = needed.or_else(|| free.next()) else {
        return Err(match workflow.inputs.is_empty() {
            true => format!("{} takes no inputs", workflow.name),
            false => format!(
                "every input has a value already, so nothing takes `{}`",
                show::brief(rest, 60)
            ),
        });
    };
    given.insert(input.field.name.clone(), vec![rest.to_owned()]);
    Ok(given)
}

/// The line that gives these values, for the person to go on with.
pub(crate) fn line(command: &str, workflow: &Workflow, given: &Given) -> String {
    let mut line = format!("/{command}");
    for input in &workflow.inputs {
        let name = &input.field.name;
        for value in given.get(name).into_iter().flatten() {
            line.push_str(&format!(" {name}={}", written(value)));
        }
    }
    line.push(' ');
    line
}

/// A value as [`word`] reads it back.
fn written(value: &str) -> String {
    let is_plain = !value.is_empty() && !value.contains(|c: char| c.is_whitespace() || c == '"');
    if is_plain {
        return value.to_owned();
    }
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What the end of a line that is being typed asks to finish.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Typing<'a> {
    /// The rows that finish it.
    Rows(Vec<Completion>),
    /// The path of a file: what stands before it on the line, and what of it is there.
    File { before: &'a str, typed: String },
}

/// What finishes `text`, everything typed after the name.
pub(crate) fn finish<'a>(workflow: &Workflow, text: &'a str) -> Typing<'a> {
    let start = text.rfind(char::is_whitespace).map_or(0, |at| {
        at + text[at..].chars().next().map_or(1, char::len_utf8)
    });
    // Behind free text everything is text.
    let (given, from) = leading(workflow, text);
    let (before, last) = text.split_at(start);
    let (_, behind) = leading(workflow, before);
    if behind < before.trim_end().len() || (from < start && !last.is_empty()) {
        // A value in quotes can hold spaces. It is finished only from its beginning.
        return Typing::Rows(Vec::new());
    }
    if let Some((input, value)) = named(workflow, last) {
        let name = &input.field.name;
        let of = |values: &[String]| {
            let typed = value.to_lowercase();
            let fits = values
                .iter()
                .filter(|it| it.to_lowercase().starts_with(&typed));
            // One that stands there in full leaves nothing to finish.
            let fits = fits.filter(|it| **it != value);
            fits.map(|it| {
                let line = format!("{before}{name}={} ", written(it));
                Completion::new(line, "").with_label(it.clone())
            })
            .collect()
        };
        return match &input.field.ty {
            Type::File | Type::Image => {
                let value = value.trim_start_matches('"');
                Typing::File {
                    before: &text[..text.len() - value.len()],
                    typed: value.strip_prefix('@').unwrap_or(value).to_owned(),
                }
            }
            Type::OneOf(choices) => Typing::Rows(of(choices)),
            Type::YesNo => Typing::Rows(of(&["yes".to_owned(), "no".to_owned()])),
            _ => Typing::Rows(Vec::new()),
        };
    }
    let typed = last.to_lowercase();
    let open = workflow.inputs.iter().filter(|input| {
        let name = &input.field.name;
        let again = matches!(input.field.ty, Type::List | Type::ListOf(_));
        name.starts_with(&typed) && (again || !given.contains_key(name))
    });
    let rows = open.map(|input| {
        let name = &input.field.name;
        let about = match (&input.default, input.optional) {
            (Some(default), _) => format!("{} (default {})", input.about, default.text()),
            (None, true) => format!("{} (optional)", input.about),
            (None, false) => input.about.clone(),
        };
        Completion::new(format!("{before}{name}="), about)
            .with_label(format!("{name}="))
            .with_kind(Some(CompletionKind::Input))
    });
    Typing::Rows(rows.collect())
}

/// The input as a form asks for it, with what it has and what is wrong with that.
pub(crate) fn asked(input: &Input, values: Vec<String>, wrong: Option<String>) -> FormInput {
    let takes = match &input.field.ty {
        Type::Text => InputTakes::Text,
        Type::File | Type::Image => InputTakes::File,
        Type::Number => InputTakes::Number,
        Type::YesNo => InputTakes::Choice {
            choices: vec!["yes".to_owned(), "no".to_owned()],
        },
        Type::OneOf(choices) => InputTakes::Choice {
            choices: choices.clone(),
        },
        Type::List | Type::ListOf(_) => InputTakes::Several,
    };
    let asked = FormInput::new(&input.field.name, &input.about, takes)
        .with_values(values)
        .with_wrong(wrong);
    match (&input.default, input.optional) {
        (Some(default), _) => asked.or(Some(default.text())),
        (None, true) => asked.or(None),
        (None, false) => asked,
    }
}

#[cfg(test)]
mod tests;
