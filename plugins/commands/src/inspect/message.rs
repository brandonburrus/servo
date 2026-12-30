//! What Servo sent with a message besides what the person typed.

use servo_agent_sdk::{ContentPart, EventPayload, InspectedStep, PagePart, Role};

use super::figures::{many, tokens};

/// How the note that `/undo` leaves for the model begins.
const UNDONE: &str = "[checkpoints: the person ran /undo";

/// Something the model was sent with the words of a person.
#[derive(Debug, PartialEq, Eq)]
enum Added<'a> {
    Skill { name: &'a str, text: &'a str },
    File { path: &'a str, text: &'a str },
    Undone(&'a str),
    Other(&'a str),
}

impl Added<'_> {
    /// What one of them is called in the list, and what more than one of them are.
    fn kind(&self) -> &'static str {
        match self {
            Self::Skill { .. } => "skill",
            Self::File { .. } => "file",
            Self::Undone(_) => "note",
            Self::Other(_) => "text",
        }
    }
}

/// What the person typed, when the log says that the message holds more than that.
pub(super) fn typed(step: &InspectedStep) -> Option<&str> {
    message(step).map(|(typed, _)| typed)
}

fn message(step: &InspectedStep) -> Option<(&str, &[ContentPart])> {
    step.events.iter().find_map(|event| match &event.payload {
        EventPayload::UserMessage {
            content,
            typed: Some(typed),
            // What a handoff sent is the message, and what was typed only a part of it.
            drafted: false,
            ..
        } => Some((typed.as_str(), content.as_slice())),
        _ => None,
    })
}

/// What `step` holds besides what was typed, in the order the model reads it.
fn added(step: &InspectedStep) -> Vec<Added<'_>> {
    let Some((typed, content)) = message(step) else {
        return Vec::new();
    };
    let texts = content.iter().filter_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.flat_map(|text| taken_apart(text, typed)).collect()
}

/// `text` without `typed`. It has the shape that the plugins which add to a message give
/// it: skills before the words, files after them, and notes at the end.
fn taken_apart<'a>(text: &'a str, typed: &str) -> Vec<Added<'a>> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((name, after)) = tagged(rest, "<skill name=\"") {
        let Some((body, after)) = after.split_once("\n</skill>") else {
            break;
        };
        found.push(Added::Skill { name, text: body });
        rest = after.trim_start_matches('\n');
    }
    if !found.is_empty() {
        rest = rest.strip_prefix("ARGUMENTS: ").unwrap_or(rest);
    }
    let typed = typed.trim();
    // A skill is sent the line without its own name.
    let after_name = typed.split_once(char::is_whitespace);
    let given = after_name.map_or("", |(_, given)| given.trim());
    rest = rest.trim_start();
    rest = match (rest.strip_prefix(typed), found.is_empty()) {
        (Some(after), _) => after,
        (None, false) => rest.strip_prefix(given).unwrap_or(rest),
        (None, true) => rest,
    };
    loop {
        rest = rest.trim_start_matches('\n');
        let file = tagged(rest, "<file path=\"")
            .and_then(|(path, after)| Some((path, after.split_once("\n</file>")?)));
        let Some((path, (body, after))) = file else {
            break;
        };
        found.push(Added::File { path, text: body });
        rest = after;
    }
    let (other, note) = match rest.find(UNDONE) {
        Some(at) => (&rest[..at], Some(&rest[at..])),
        None => (rest, None),
    };
    if !other.trim().is_empty() {
        found.push(Added::Other(other.trim()));
    }
    found.extend(note.map(Added::Undone));
    found
}

/// The name in the tag that `text` begins with, and what comes after the tag.
fn tagged<'a>(text: &'a str, open: &str) -> Option<(&'a str, &'a str)> {
    text.strip_prefix(open)?.split_once("\">\n")
}

/// `+ skill` or `+ 2 files, note`, for a message that has more than what was typed.
pub(super) fn plus(step: &InspectedStep) -> Option<String> {
    let added = added(step);
    let mut kinds: Vec<(&str, u64)> = Vec::new();
    for one in &added {
        match kinds.iter_mut().find(|(kind, _)| *kind == one.kind()) {
            Some((_, count)) => *count += 1,
            None => kinds.push((one.kind(), 1)),
        }
    }
    let said: Vec<String> = kinds
        .into_iter()
        .map(|(kind, count)| match count {
            1 => kind.to_owned(),
            count => many(count, kind),
        })
        .collect();
    (!said.is_empty()).then(|| format!("+ {}", said.join(", ")))
}

/// What the person typed and the files they sent, and below it what Servo added.
pub(super) fn details(step: &InspectedStep) -> Option<Vec<PagePart>> {
    let (typed, content) = message(step)?;
    let mut parts = vec![PagePart::text(typed)];
    let files: Vec<ContentPart> = content
        .iter()
        .filter(|part| !matches!(part, ContentPart::Text { .. }))
        .cloned()
        .collect();
    super::sheets::contents(&mut parts, &files);
    let added = added(step);
    if added.is_empty() {
        return Some(parts);
    }
    parts.push(PagePart::heading_with(
        "Added by Servo",
        "the model got this with your message",
        Role::Prose,
    ));
    for one in added {
        let (name, value, text) = match one {
            Added::Skill { name, text } => {
                ("Skill", format!("{name}, {}", tokens(text.len())), text)
            }
            Added::File { path, text } => (
                "File",
                format!(
                    "{path}, {}, {}",
                    many(text.lines().count() as u64, "line"),
                    tokens(text.len())
                ),
                text,
            ),
            Added::Undone(text) => ("Note", "from /undo".to_owned(), text),
            Added::Other(text) => ("Text", tokens(text.len()), text),
        };
        parts.push(PagePart::field(name, value));
        parts.push(PagePart::Output {
            text: text.to_owned(),
        });
    }
    Some(parts)
}
