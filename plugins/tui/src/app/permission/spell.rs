//! Writing out what a reader could not see.
//!
//! The rest of the transcript drops what a terminal would act on, because it is only
//! read. A question is answered on what it shows, so here each such character stands
//! as its escape: a line that hides something looks like one.

use servo_agent_plugin_sdk::{PermissionCause, PermissionItem, is_hidden};

/// Spell out one row of text.
pub(in crate::app) fn spell(text: &mut String) {
    if text.contains(is_hidden) {
        *text = text.chars().map(spelled).collect();
    }
}

/// Spell out text of more than one line, and leave its line breaks alone.
pub(crate) fn spell_lines(text: &mut String) {
    let hidden = |character| character != '\n' && is_hidden(character);
    if text.contains(hidden) {
        let written = |character| match character {
            '\n' => "\n".to_owned(),
            _ => spelled(character),
        };
        *text = text.chars().map(written).collect();
    }
}

fn spelled(character: char) -> String {
    if is_hidden(character) {
        character.escape_default().to_string()
    } else {
        character.to_string()
    }
}

/// Spell out a question, and move each item's place in the line with the text.
///
/// A line break stays one, because the box draws each row of a line on its own.
pub(in crate::app) fn spell_question(
    line: &mut String,
    items: &mut [PermissionItem],
    unreadable: &mut Option<String>,
) {
    let mut out = String::with_capacity(line.len());
    // How far each place that follows a spelled character has moved.
    let mut moves: Vec<(usize, usize)> = Vec::new();
    for (at, character) in line.char_indices() {
        if character == '\n' || !is_hidden(character) {
            out.push(character);
            continue;
        }
        out.push_str(&spelled(character));
        let after = at + character.len_utf8();
        moves.push((after, out.len() - after));
    }
    let moved = |at: usize| {
        let passed = moves.partition_point(|(after, _)| *after <= at);
        at + passed.checked_sub(1).map_or(0, |last| moves[last].1)
    };
    *line = out;
    unreadable.iter_mut().for_each(spell);
    for item in items {
        item.start = item.start.map(moved);
        item.end = item.end.map(moved);
        item.words.iter_mut().flatten().for_each(spell);
        item.path.iter_mut().for_each(spell);
        // A glob nobody could read is not one to remember.
        item.suggested.take_if(|glob| glob.contains(is_hidden));
        match &mut item.cause {
            PermissionCause::Entry { entry, source, .. } => {
                spell(entry);
                source.iter_mut().for_each(spell);
            }
            PermissionCause::Mode { source, .. } => source.iter_mut().for_each(spell),
            PermissionCause::Guard { reason, .. } | PermissionCause::Reviewer { reason, .. } => {
                spell(reason);
            }
            PermissionCause::Start {
                question,
                about,
                workflow,
                ..
            } => {
                spell(question);
                about.iter_mut().for_each(spell);
                if let Some(start) = workflow {
                    spell_lines(&mut start.diagram);
                    // The breaks of the diagram are its own, and no other text has one.
                    let diagram = std::mem::take(&mut start.diagram);
                    start.texts().for_each(spell);
                    start.diagram = diagram;
                }
            }
            _ => {}
        }
    }
}
