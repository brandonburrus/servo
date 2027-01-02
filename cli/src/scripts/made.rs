//! The files with a language of their own, of which only the names and their comments are read.

use super::{Beside, Found, named};

pub(super) fn makefile(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let lines: Vec<&str> = text.lines().collect();
    let phony: Vec<&str> = lines
        .iter()
        .filter_map(|line| line.strip_prefix(".PHONY"))
        .filter_map(|line| line.trim_start().strip_prefix(':'))
        .flat_map(str::split_whitespace)
        .collect();
    let mut all: Vec<Found> = Vec::new();
    let mut is_text = false;
    let mut goes_on = false;
    for (at, line) in lines.iter().enumerate() {
        let is_more = std::mem::replace(&mut goes_on, line.ends_with('\\'));
        // What is between these is the value of a variable.
        is_text = (is_text || line.starts_with("define ")) && !line.starts_with("endef");
        if is_text || is_more || line.starts_with(['\t', ' ', '#', '.']) {
            continue;
        }
        let Some((names, rest)) = line.split_once(':') else {
            continue;
        };
        // `name := value`, `name ::= value`, and a variable of one target.
        let rest = rest.trim_start_matches(':');
        let (needs, said) = rest.split_once('#').unwrap_or((rest, ""));
        if names.contains(['=', '$', '%', '#']) || needs.contains('=') {
            continue;
        }
        for name in names.split_whitespace() {
            // One with a path or an ending is a file that is made, unless it says otherwise.
            let is_file = name.contains(['/', '.']) && !phony.contains(&name);
            if is_file || all.iter().any(|found| found.name == name) {
                continue;
            }
            let said = match said.trim_start_matches('#').trim() {
                "" => above(&lines[..at]).unwrap_or_else(|| match goes_on {
                    true => String::new(),
                    false => first_step(&lines[at + 1..]),
                }),
                said => said.to_owned(),
            };
            let said = match said.is_empty() {
                true => needs.trim_end_matches('\\').trim().to_owned(),
                false => said,
            };
            all.extend(named("make", name).map(|command| Found::new(name, command, said)));
        }
    }
    Some(all)
}

/// The comment right above a name.
fn above(lines: &[&str]) -> Option<String> {
    let said = lines.last()?.strip_prefix('#')?;
    let said = said.trim_start_matches('#').trim();
    // A line of signs parts the file.
    said.contains(char::is_alphanumeric)
        .then(|| said.to_owned())
}

/// The first line of what a name runs, without the signs that only make it quiet.
fn first_step(lines: &[&str]) -> String {
    let step = lines.first().filter(|line| line.starts_with(['\t', ' ']));
    let step = step.map(|line| line.trim().trim_start_matches(['@', '-', '+']));
    step.unwrap_or_default().to_owned()
}

pub(super) fn justfile(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut all = Vec::new();
    let mut said: Option<String> = None;
    let mut is_private = false;
    for (at, line) in lines.iter().enumerate() {
        if let Some(comment) = line.strip_prefix('#') {
            said = Some(comment.trim().to_owned());
            continue;
        }
        if line.starts_with('[') {
            is_private |= line.contains("private");
            if let Some((_, doc)) = line.split_once("doc(") {
                let doc = doc.split(")]").next().unwrap_or_default();
                said = Some(doc.trim_matches([')', ']', '"', '\'']).to_owned());
            }
            continue;
        }
        let comment = said.take().filter(|said| !said.is_empty());
        let was_private = std::mem::take(&mut is_private);
        if line.starts_with([' ', '\t']) || was_private {
            continue;
        }
        let Some(name) = recipe(line) else {
            continue;
        };
        let does = comment.unwrap_or_else(|| first_step(&lines[at + 1..]));
        all.extend(named("just", name).map(|command| Found::new(name, command, does)));
    }
    Some(all)
}

/// The name of the recipe that `line` begins, when it runs without anything to fill in.
fn recipe(line: &str) -> Option<&str> {
    let line = line.strip_prefix('@').unwrap_or(line);
    let end = line.find(|it: char| !(it.is_ascii_alphanumeric() || it == '_' || it == '-'))?;
    let (name, rest) = line.split_at(end);
    if name.is_empty() || name.starts_with('_') {
        return None;
    }
    let (mut needs, mut quote) = (String::new(), None);
    let mut signs = rest.chars().peekable();
    loop {
        let sign = signs.next()?;
        match quote {
            Some(open) if sign == open => quote = None,
            Some(_) => {}
            None if sign == '"' || sign == '\'' => quote = Some(sign),
            // `name := value` is a variable.
            None if sign == ':' => match signs.peek() {
                Some('=') => return None,
                _ => break,
            },
            None => needs.push(sign),
        }
    }
    // What has a value by itself, or can be left out, needs none.
    let is_met = |it: &str| it.contains('=') || it.starts_with('*');
    needs.split_whitespace().all(is_met).then_some(name)
}

pub(super) fn procfile(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let all = text.lines().filter_map(|line| {
        let (name, command) = line.split_once(':')?;
        let is_name = |it: char| it.is_ascii_alphanumeric() || it == '_' || it == '-';
        let is_one = !name.is_empty() && name.chars().all(is_name);
        is_one.then(|| Found::new(name, command.trim().to_owned(), ""))
    });
    Some(all.collect())
}
