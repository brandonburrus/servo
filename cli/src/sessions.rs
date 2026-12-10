//! `servo session ls`, and the store the surfaces share.
//!
//! A listing is read-only: it takes no locks and opens nothing, because a
//! session someone is running right now is exactly the one a person wants to
//! find.

use std::io;
use std::path::{Path, PathBuf};

use servo_core::{OpenSession, SessionStore, Skipped, Sources, StoreError};
use servo_protocol::{SessionId, SessionMeta, SessionStatus};

use crate::args::{Fail, Resume};

/// Where sessions live, and the directory this process was started in.
///
/// The second half is what `--resume` with no id and a listing with no `--all`
/// mean by "here".
pub(crate) fn store() -> Result<(SessionStore, String), Fail> {
    let sources = Sources::from_process().map_err(|error| {
        Fail::new(
            format!(
                "the working directory could not be read: {}",
                error.problem()
            ),
            "run servo from a directory that exists",
        )
    })?;
    let home = sources.servo_home().ok_or_else(|| {
        Fail::new(
            "there is no home directory to keep sessions in",
            "set SERVO_HOME to a directory servo may write to",
        )
    })?;
    let home = absolute_home(&home).map_err(|error| {
        Fail::new(
            format!("the home directory could not be resolved: {error}"),
            "set SERVO_HOME to a directory servo may write to",
        )
    })?;
    let cwd = sources.cwd.to_string_lossy().into_owned();
    Ok((SessionStore::new(home), cwd))
}

/// The configured home, made absolute before anything is derived from it.
///
/// `SERVO_HOME=./state` is relative to whichever shell typed it, and the store
/// derives every path it hands out from this root: the session directory, the
/// `outputs/` a stored tool result points at, the `run/` a resume reads. A
/// relative root would name a different directory on the next run from another
/// directory, and a stored relative path would resolve against it. `absolute`
/// anchors to the process directory without touching the filesystem, so a root
/// that does not exist yet still resolves; `.` is dropped and `..` is left for
/// the operating system, which reads it the same way from any directory once
/// the path is absolute.
///
/// servo expands no `~` anywhere in its home lookup, so a `~` in `SERVO_HOME`
/// is a literal directory name and is absolutised like any other.
fn absolute_home(home: &Path) -> io::Result<PathBuf> {
    std::path::absolute(home)
}

/// The session `--resume` names, locked and described, with its log not yet read.
///
/// The lock comes first and the log second on purpose: the caller reconciles what
/// this session left running between the two, so a log that cannot be scanned
/// costs a warning instead of leaving a process unsupervised. Nothing that reads
/// the history is available until [`OpenSession::scan`] has run.
pub(crate) fn resume(
    store: &SessionStore,
    request: &Resume,
    cwd: &str,
) -> Result<OpenSession, Fail> {
    let id = match request {
        Resume::Id(id) => SessionId::from(id.clone()),
        Resume::Latest => {
            let (id, bypassed) = store.latest_in(cwd).map_err(fail)?;
            // The newest session may be one this listing could not read, and
            // resuming an older one without a word would look like the newest
            // conversation simply continued.
            for skipped in &bypassed {
                eprintln!("{}", skipped_line(skipped));
            }
            id
        }
    };
    store.open_locked(&id).map_err(fail)
}

/// A store failure as a person reads it.
pub(crate) fn fail(error: StoreError) -> Fail {
    let hint = match &error {
        StoreError::SessionLocked { .. } => {
            "wait for that process to finish, or resume another session"
        }
        StoreError::NotFound(_) => "`servo session ls` shows what is stored",
        StoreError::InvalidId(_) => "session ids come from `servo session ls`",
        StoreError::NotInitialized(_) => "start a new session instead of resuming this one",
        StoreError::NothingToResume(_) => "start one without `--resume`",
        StoreError::Corrupt { .. } | StoreError::Io { .. } => {
            "check that the session directory is readable"
        }
    };
    Fail::new(error.to_string(), hint)
}

/// The one line a session that had to be passed over costs.
///
/// Both places that can pass one over print the same line: a listing showing what
/// it left out, and `--resume` continuing an older conversation because the newest
/// one could not be read.
fn skipped_line(skipped: &Skipped) -> String {
    format!("warning: skipped {skipped}")
}

/// Print the stored sessions, newest first.
///
/// A session that cannot be read is one warning on stderr, not a failed
/// listing: the rest of the store is still what the person asked to see.
pub(crate) fn ls(all: bool, json: bool) -> Result<u8, Fail> {
    let (store, cwd) = store()?;
    let filter = (!all).then_some(cwd.as_str());
    let listed = store.list(filter).map_err(fail)?;
    for skipped in &listed.skipped {
        eprintln!("{}", skipped_line(skipped));
    }
    let metas = listed.entries;
    if json {
        for meta in &metas {
            match serde_json::to_string(meta) {
                Ok(line) => println!("{line}"),
                Err(error) => {
                    return Err(Fail::new(
                        format!("a session could not be serialized: {error}"),
                        "this is a bug in servo",
                    ));
                }
            }
        }
    } else {
        print!("{}", table(&metas, all));
    }
    Ok(0)
}

/// The listing as a table, header included: an empty one still says what the
/// columns are.
fn table(metas: &[SessionMeta], all: bool) -> String {
    let mut headers = vec![
        "ID".to_owned(),
        "LAST-ACTIVITY".to_owned(),
        "STATUS".to_owned(),
    ];
    if all {
        headers.push("DIR".to_owned());
    }
    headers.push("TITLE".to_owned());

    let rows: Vec<Vec<String>> = metas
        .iter()
        .map(|meta| {
            let mut row = vec![
                meta.id.to_string(),
                stamp(&meta.updated_at),
                status_text(meta.status).to_owned(),
            ];
            if all {
                row.push(meta.cwd.clone());
            }
            row.push(meta.title.clone().unwrap_or_default());
            row
        })
        .collect();
    render(headers, rows)
}

fn render(headers: Vec<String>, rows: Vec<Vec<String>>) -> String {
    let columns = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|text| text.chars().count()).collect();
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }

    let mut out = String::new();
    for row in std::iter::once(headers).chain(rows) {
        let mut line = String::new();
        for (index, cell) in row.iter().enumerate() {
            line.push_str(cell);
            if index + 1 < columns {
                for _ in 0..widths[index] - cell.chars().count() + 2 {
                    line.push(' ');
                }
            }
        }
        // A row whose last cell is empty would otherwise end in its separators.
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// An RFC 3339 stamp as far as a listing needs it: minutes, no seconds or zone.
fn stamp(rfc3339: &str) -> String {
    let head: String = rfc3339.chars().take(16).collect();
    head.replacen('T', " ", 1)
}

fn status_text(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Active => "active",
        SessionStatus::Idle => "idle",
        SessionStatus::Interrupted => "interrupted",
        SessionStatus::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, title: Option<&str>, updated_at: &str) -> SessionMeta {
        SessionMeta {
            id: SessionId::from(id.to_owned()),
            cwd: "/work".to_owned(),
            title: title.map(str::to_owned),
            created_at: "2026-01-01T00:00:00.000Z".to_owned(),
            updated_at: updated_at.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat-completions".to_owned(),
            parent_id: None,
            status: SessionStatus::Idle,
            servo_version: "0.1.0".to_owned(),
        }
    }

    /// A session a resume cannot read is named on stderr before the older one is
    /// opened, so the person is not left believing the newest conversation simply
    /// continued.
    #[test]
    fn a_skipped_session_is_named_with_its_reason() {
        let skipped = Skipped {
            id: SessionId::from("20260101-120000-dead".to_owned()),
            error: StoreError::Corrupt {
                path: PathBuf::from("/state/sessions/20260101-120000-dead/events.jsonl"),
                reason: "expected value at line 1".to_owned(),
            },
        };

        let line = skipped_line(&skipped);
        assert!(line.starts_with("warning: skipped "), "{line}");
        assert!(line.contains(skipped.id.as_str()), "{line}");
        assert!(line.contains("expected value at line 1"), "{line}");
    }

    #[test]
    fn a_relative_home_resolves_against_the_current_directory() {
        let cwd = std::env::current_dir().expect("cwd");
        assert_eq!(
            absolute_home(Path::new("state")).expect("resolve"),
            cwd.join("state")
        );
        assert_eq!(
            absolute_home(Path::new("./state")).expect("resolve"),
            cwd.join("state")
        );
        assert_eq!(absolute_home(Path::new(".")).expect("resolve"), cwd);

        // Nothing here expands `~`, so it stays a literal directory name
        // instead of quietly becoming the home the person meant.
        assert_eq!(
            absolute_home(Path::new("~/state")).expect("resolve"),
            cwd.join("~/state")
        );

        let elsewhere = cwd.join("elsewhere");
        assert_eq!(absolute_home(&elsewhere).expect("resolve"), elsewhere);
    }

    #[test]
    fn a_listing_names_its_columns_when_it_is_empty() {
        let text = table(&[], false);
        assert_eq!(text, "ID  LAST-ACTIVITY  STATUS  TITLE\n");
    }

    #[test]
    fn a_listing_pads_to_the_widest_cell() {
        let text = table(
            &[
                meta("b", Some("do the thing"), "2026-01-02T03:04:05.000Z"),
                meta("a", None, "2026-01-01T00:00:00.000Z"),
            ],
            false,
        );
        assert_eq!(
            text,
            "ID  LAST-ACTIVITY     STATUS  TITLE\n\
             b   2026-01-02 03:04  idle    do the thing\n\
             a   2026-01-01 00:00  idle\n"
        );
    }

    #[test]
    fn a_listing_with_directories_keeps_its_columns_aligned() {
        let mut first = meta(
            "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            Some("write the store"),
            "2026-01-02T03:04:05.000Z",
        );
        first.cwd = "/work/servo".to_owned();
        let mut second = meta(
            "01ARZ3NDEKTSV4RRFFQ69G5FAW",
            None,
            "2026-01-01T00:00:00.000Z",
        );
        second.cwd = "/work/servo-with-a-longer-name".to_owned();
        insta::assert_snapshot!(table(&[first, second], true));
    }
}
