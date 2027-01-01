//! What a turn changed, as diffs of the editor.

use std::path::Path;

use servo_agent_plugin_sdk::changes::{
    ChangeSet, ChangeStatus, ChangedFile, FileDiff, Hunk, LineSide,
};

use crate::acp::{Location, ToolCall, ToolContent, ToolStatus};
use crate::text;

/// How many files are shown with their lines. The rest is only named.
pub(crate) const FILES_MOST: usize = 50;

/// One entry with everything that a turn changed. `diffs` belongs to the first of the files.
pub(crate) fn entry(turn: &str, set: &ChangeSet, diffs: &[Option<FileDiff>]) -> ToolCall {
    let mut content = Vec::new();
    let mut locations = Vec::new();
    let mut named = Vec::new();
    for (at, file) in set.files.iter().enumerate() {
        let path = set
            .root
            .as_deref()
            .unwrap_or(Path::new(""))
            .join(&file.path);
        let hunks = match diffs.get(at) {
            Some(Some(FileDiff::Hunks { hunks })) => hunks.as_slice(),
            _ => &[],
        };
        if file.status != ChangeStatus::Deleted {
            let line = hunks.first().map(|hunk| hunk.after);
            locations.push(Location {
                path: path.clone(),
                line: line.and_then(|line| u32::try_from(line).ok()),
            });
        }
        if hunks.is_empty() {
            named.push(line(file, diffs.get(at).and_then(Option::as_ref)));
            continue;
        }
        if let Some(from) = &file.renamed_from {
            named.push(format!(
                "- {} was {}",
                text::code(&file.path),
                text::code(from)
            ));
        }
        content.extend(hunks.iter().map(|hunk| ToolContent::Diff {
            path: path.clone(),
            old_text: (file.status != ChangeStatus::Added).then(|| side(hunk, LineSide::Before)),
            new_text: side(hunk, LineSide::After),
        }));
    }
    if !named.is_empty() {
        content.push(ToolContent::text(named.join("\n")));
    }
    content.extend(
        set.notes
            .iter()
            .map(|note| ToolContent::text(text::plain(note))),
    );
    let files = match set.files.len() {
        1 => "1 file".to_owned(),
        files => format!("{files} files"),
    };
    ToolCall {
        tool_call_id: format!("changes-{turn}"),
        title: Some(format!("Changed {files}")),
        kind: Some("edit"),
        status: Some(ToolStatus::Completed),
        content: Some(content),
        locations: Some(locations),
        meta: None,
    }
}

/// A file without its lines.
fn line(file: &ChangedFile, diff: Option<&FileDiff>) -> String {
    let what = match file.status {
        ChangeStatus::Added => "added",
        ChangeStatus::Deleted => "deleted",
        ChangeStatus::Renamed => "renamed",
        _ => "changed",
    };
    let why = match diff {
        Some(FileDiff::Binary) => ", not text",
        Some(FileDiff::Filtered) => ", kept by a Git filter",
        Some(FileDiff::TooLarge) => ", too large to show",
        _ => "",
    };
    let from = file.renamed_from.as_deref();
    let from = from.map_or_else(String::new, |from| format!(" from {}", text::code(from)));
    format!("- {} {what}{from}{why}", text::code(&file.path))
}

/// The lines of one side of `hunk`, with those that both have.
fn side(hunk: &Hunk, side: LineSide) -> String {
    let mut out = String::new();
    let lines = hunk.lines.iter();
    for line in lines.filter(|line| line.side == side || line.side == LineSide::Both) {
        out.push_str(&line.text);
        if !line.unended {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests;
