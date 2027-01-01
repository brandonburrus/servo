//! What would happen to a command, in words.

use servo_agent_plugin_sdk::{
    PagePart, PermissionAccess, PermissionCause, PermissionCheck, PermissionCheckPart,
    PermissionMode, PermissionVerdict, Role,
};

use super::words::{file, group, mark, mode};
use crate::text::plain;

/// What `check` comes to, with what decided each part of the line.
pub(super) fn said(check: &PermissionCheck) -> Vec<PagePart> {
    let by_reviewer = check.reviewed && check.verdict != PermissionVerdict::Deny;
    let (text, tone) = match check.verdict {
        _ if by_reviewer => ("The reviewer would decide.", Role::Agent),
        PermissionVerdict::Allow => ("It would run.", Role::Key),
        PermissionVerdict::Ask => ("Servo would ask you first.", Role::Steer),
        _ => ("It would be refused.", Role::Alert),
    };
    let mut parts = vec![PagePart::Heading {
        text: text.to_owned(),
        note: None,
        tone,
        counts: None,
    }];
    if check.verdict == PermissionVerdict::Deny && check.parts.len() > 1 {
        parts.push(PagePart::note("One refused part refuses the whole line."));
    }
    if let Some(why) = &check.unreadable {
        let why = plain(why);
        parts.push(PagePart::note(format!(
            "Servo cannot read all of the command: {why}"
        )));
    }
    if by_reviewer && check.parts.iter().any(changes_a_file) {
        parts.push(PagePart::note(
            "One that only edits the project's files runs without a review when it can be undone.",
        ));
    }
    for part in &check.parts {
        let (name, tone) = match reviewed(part) {
            true => ("Reviewed", Role::Agent),
            // Short enough for the column that names have.
            false if part.verdict == PermissionVerdict::Ask => ("Asks first", Role::Steer),
            false => (group(part.verdict), mark(part.verdict).tone),
        };
        let what = plain(&part.text);
        parts.push(PagePart::note(""));
        parts.push(PagePart::Field {
            name: name.to_owned(),
            value: match part.access {
                None => what,
                Some(PermissionAccess::Read) => format!("Reading {what}"),
                Some(_) => format!("Changing {what}"),
            },
            tone,
        });
        parts.push(PagePart::field("", because(part.cause.as_ref())));
    }
    parts
}

fn changes_a_file(part: &PermissionCheckPart) -> bool {
    part.access == Some(PermissionAccess::Write)
}

/// Whether the part is left to the reviewer.
fn reviewed(part: &PermissionCheckPart) -> bool {
    part.verdict == PermissionVerdict::Ask
        && matches!(
            part.cause,
            Some(PermissionCause::Mode {
                mode: PermissionMode::Auto,
                ..
            })
        )
}

fn because(cause: Option<&PermissionCause>) -> String {
    match cause {
        Some(PermissionCause::Entry {
            entry,
            source: Some(source),
            ..
        }) => format!("The rule {}, in {}", plain(entry), file(source)),
        Some(PermissionCause::Entry { entry, .. }) => {
            format!("You allowed {} in this session", plain(entry))
        }
        Some(PermissionCause::Mode { mode: by, .. }) => {
            format!("The mode is {}, and no rule names it", mode(*by).0)
        }
        Some(PermissionCause::Guard { reason, .. }) => plain(reason),
        Some(PermissionCause::Start { .. }) => {
            "It starts work of its own, which Servo asks about in every mode".to_owned()
        }
        _ => "It only reads, or changes nothing but the session".to_owned(),
    }
}
