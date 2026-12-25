//! Writing out what a reader could not see.
//!
//! The rest of the transcript drops what a terminal would act on, because it is only
//! read. A question is answered on what it shows, so here each such character stands
//! as its escape: a line that hides something looks like one.

use servo_agent_sdk::{PermissionCause, PermissionItem};

/// Whether a reader could not see `character`, or would take it for something else:
/// what a terminal acts on, what turns the direction of the words around it, what
/// takes no room, and every space that is not the ordinary one.
pub(super) fn hidden(character: char) -> bool {
    character.is_control()
        || (character.is_whitespace() && character != ' ')
        || matches!(
            character,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

/// Spell out one row of text.
pub(in crate::app) fn spell(text: &mut String) {
    if text.contains(hidden) {
        *text = text.chars().map(spelled).collect();
    }
}

fn spelled(character: char) -> String {
    if hidden(character) {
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
        if character == '\n' || !hidden(character) {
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
        item.suggested.take_if(|glob| glob.contains(hidden));
        match &mut item.cause {
            PermissionCause::Entry { entry, source, .. } => {
                spell(entry);
                source.iter_mut().for_each(spell);
            }
            PermissionCause::Mode { source, .. } => source.iter_mut().for_each(spell),
            PermissionCause::Guard { reason, .. } | PermissionCause::Reviewer { reason, .. } => {
                spell(reason);
            }
            _ => {}
        }
    }
}
