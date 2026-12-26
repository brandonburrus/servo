//! Changed files as the pages of `/fork` show them.

use servo_agent_sdk::{ChangeStatus, ChangedFile, LineCounts, PagePart, Role};

pub(super) fn counted(files: usize) -> String {
    match files {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    }
}

/// What became of a file, and the sign and tone it has.
pub(super) fn became(status: ChangeStatus) -> (&'static str, &'static str, Role) {
    match status {
        ChangeStatus::Added => ("New", "+", Role::User),
        ChangeStatus::Deleted => ("Deleted", "✗", Role::Alert),
        ChangeStatus::Renamed => ("Renamed", "~", Role::Steer),
        _ => ("Changed", "~", Role::Steer),
    }
}

pub(super) fn sum(files: &[ChangedFile]) -> LineCounts {
    let counts = files.iter().filter_map(|file| file.counts);
    counts.fold(LineCounts::default(), |sum, counts| {
        LineCounts::new(sum.added + counts.added, sum.removed + counts.removed)
    })
}

/// `files` a line each. Those in `misfits` say that they do not fit.
pub(super) fn listed<'a>(
    files: &'a [ChangedFile],
    misfits: &'a [String],
) -> impl Iterator<Item = PagePart> + 'a {
    files.iter().map(|file| PagePart::File {
        path: file.path.clone(),
        status: file.status,
        note: match misfits.contains(&file.path) {
            true => "Does not fit",
            false => became(file.status).0,
        }
        .to_owned(),
        counts: file.counts,
    })
}

/// Whether the name of any of `files` has `text`, which is in lower case.
pub(super) fn say(files: &[ChangedFile], text: &str) -> bool {
    files
        .iter()
        .any(|file| file.path.to_lowercase().contains(text))
}
