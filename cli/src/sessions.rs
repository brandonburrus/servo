//! `servo session ls`, and the store the surfaces share.
//!
//! A listing is read-only: it takes no locks and opens nothing, because a
//! session someone is running right now is exactly the one a person wants to
//! find.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use servo_agent_core::{ForkRefusal, SessionStore, Skipped, Sources, StoreError};
use servo_agent_plugin_worktree::git;
use servo_agent_sdk::{SessionMeta, SessionStatus, TurnReason};

use crate::args::Fail;
use crate::out::Out;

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
    store_in(&sources)
}

/// [`store`] over sources that are already read, so a caller that has settled where
/// the servo home is can say so.
pub(crate) fn store_in(sources: &Sources) -> Result<(SessionStore, String), Fail> {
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
    let cwd = working_directory(&sources.cwd)?;
    Ok((SessionStore::new(home), cwd))
}

/// The directory this process was started in, as the string the store keys a
/// session by.
///
/// A session's cwd is a key, so it has to be the directory's real bytes: two
/// directories that differ only in an invalid sequence would otherwise collapse
/// into one key under a lossy conversion, and `--resume` with no id could pick
/// the other one's session. The string is also the execution directory a fresh
/// run records and a resume reconstructs from the index, so refusing here is what
/// makes that round trip lossless.
fn working_directory(cwd: &Path) -> Result<String, Fail> {
    cwd.to_str().map(str::to_owned).ok_or_else(|| {
        Fail::new(
            format!(
                "the working directory is not valid UTF-8: {}",
                cwd.display()
            ),
            "run servo from a directory whose name is valid UTF-8; sessions are keyed by it",
        )
    })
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
pub(crate) fn absolute_home(home: &Path) -> io::Result<PathBuf> {
    std::path::absolute(home)
}

/// A store failure as a person reads it.
pub(crate) fn fail(error: StoreError) -> Fail {
    Fail::new(error.to_string(), hint(&error))
}

/// The fix a store failure suggests, for a caller that is reporting the same
/// failure under a name of its own — `session inspect request` replaying a record
/// the store could not read.
pub(crate) fn hint(error: &StoreError) -> &'static str {
    match error {
        StoreError::SessionLocked { .. } => {
            "wait for that process to finish, or resume another session"
        }
        StoreError::NotFound(_) => "`servo session ls` shows what is stored",
        StoreError::InvalidId(_) => "session ids come from `servo session ls`",
        StoreError::InvalidBlob(_) => "a blob is named by the sha256 of its own bytes",
        StoreError::NotInitialized(_) => "start a new session instead of resuming this one",
        StoreError::NothingToResume {
            only_children: true,
            ..
        } => {
            "a child session is never the latest; resume one by its id, which `servo session ls` lists, while the session that started it is still stored"
        }
        StoreError::NothingToResume { .. } => "start one without `--resume`",
        StoreError::Ambiguous { .. } => "type more of the id to name one session",
        StoreError::Fork { refusal, .. } => match refusal {
            ForkRefusal::NoFinishedTurn => "fork it once a turn has finished",
            ForkRefusal::NoSuchTurn { .. } => "turns are counted from 1, in the order they ran",
            ForkRefusal::Unfinished { .. } => {
                "fork an earlier turn, or resume the session so the turn is settled first"
            }
            ForkRefusal::Child => "fork the session that started it",
            ForkRefusal::Missing { .. } => {
                "the session lost a file its log cites, so it cannot be copied whole"
            }
            ForkRefusal::AbsoluteSpill { .. } => {
                "this log predates `$SESSION` naming, so it can be resumed but not forked"
            }
        },
        StoreError::Name(_) => "give a name of one line with at least one visible character",
        StoreError::NewerLog { .. } => "upgrade Servo to read a log written by a newer version",
        StoreError::Corrupt { .. } | StoreError::Io { .. } => {
            "check that the session directory is readable"
        }
    }
}

/// What a session that had to be passed over costs, without the `warning:` label.
///
/// Bare, like every other warning the manager hands a frontend, because each
/// frontend draws its own label: one that added it here would show it twice. Both
/// places that can pass a session over say the same thing: a listing showing what
/// it left out, and `--resume` continuing an older conversation because the newest
/// one could not be read.
pub(crate) fn skipped_message(skipped: &Skipped) -> String {
    format!("skipped {skipped}")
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
        eprintln!(
            "{}",
            crate::style::stderr(format_args!("warning: {}", skipped_message(skipped)))
        );
    }
    let rows = rows(&listed.entries);
    let mut out = Out::stdout();
    if json {
        for row in &rows {
            match serde_json::to_string(row) {
                Ok(line) => {
                    out.line(line)?;
                    if out.is_closed() {
                        break;
                    }
                }
                Err(error) => {
                    return Err(Fail::new(
                        format!("a session could not be serialized: {error}"),
                        "this is a bug in servo",
                    ));
                }
            }
        }
    } else {
        out.text(table(&rows, all))?;
    }
    Ok(0)
}

/// A stored session as a listing shows it: its index, and the branch its
/// directory is on now.
#[derive(Debug, Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    meta: &'a SessionMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
}

/// The rows for `metas`, each with the branch its directory is on now.
///
/// Read live rather than recorded: the branch is git's state, and a checkout
/// switched since the session started would otherwise be listed on a branch it
/// has left. Detection reads files only, so a listing starts no process.
fn rows(metas: &[SessionMeta]) -> Vec<Row<'_>> {
    metas
        .iter()
        .map(|meta| Row {
            meta,
            branch: git::branch_at(Path::new(&meta.cwd)),
        })
        .collect()
}

/// Copy a stored session up to a finished turn into a new one, and say how to
/// reach it.
///
/// The new id goes to stdout with the command that resumes it, because the fork
/// is what this command produces: a script that forks reads the id from where it
/// reads any answer.
pub(crate) fn fork(id: &str, at: Option<u32>) -> Result<u8, Fail> {
    let (store, _) = store()?;
    let source = store.resolve(id).map_err(fail)?;
    let forked = store.fork(&source, at).map_err(fail)?;
    let mut out = Out::stdout();
    out.line(crate::style::stdout(format_args!(
        "Forked `{source}` at turn {}{} into `{}`.",
        forked.from.turn,
        ended(forked.reason),
        forked.id
    )))?;
    out.line(crate::style::stdout(format_args!(
        "Resume with: `servo session resume {}`",
        forked.id
    )))?;
    Ok(0)
}

/// `servo session rename <id> <name>`: put a name on a stored session.
///
/// The session is opened under its lock, so one another process is running is
/// refused with the usual in-use error; `/rename` is how a running one is named.
pub(crate) fn rename(id: &str, name: &str) -> Result<u8, Fail> {
    let (store, _) = store()?;
    let session = store.resolve(id).map_err(fail)?;
    let title = store.rename(&session, name).map_err(fail)?;
    let mut out = Out::stdout();
    out.line(crate::style::stdout(format_args!(
        "Renamed `{session}` to `{title}`."
    )))?;
    Ok(0)
}

/// How a turn that did not simply complete ended, for the line that names it.
fn ended(reason: TurnReason) -> &'static str {
    match reason {
        TurnReason::Completed => "",
        TurnReason::Interrupted => " (interrupted)",
        TurnReason::Error => " (ended in an error)",
        TurnReason::Stopped => " (stopped by a plugin)",
    }
}

/// What a listing says about a fork, after its title.
///
/// A fork starts with its source's first message, so without this the two rows
/// would read the same. Where it came from is `forked_from` in `--json`, not a
/// row's width.
pub(crate) fn lineage(meta: &SessionMeta) -> Option<String> {
    meta.forked_from.as_ref().map(|_| "(forked)".to_owned())
}

/// The listing as a table, header included: an empty one still says what the
/// columns are.
///
/// The id is the last column and not the first: a row is read for what the
/// session is — when it was last used, what it is doing, where it runs, what it
/// was about — and a ULID is a fixed 26 cells of noise ahead of all of that. It
/// stays on the row because the id is what `resume` takes, and the end of a line
/// is where a handle nobody reads unprompted belongs.
fn table(rows: &[Row<'_>], all: bool) -> String {
    let mut headers = vec!["LAST-ACTIVITY".to_owned(), "STATUS".to_owned()];
    if all {
        headers.push("DIR".to_owned());
    }
    headers.push("BRANCH".to_owned());
    headers.push("TITLE".to_owned());
    headers.push("ID".to_owned());

    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|Row { meta, branch }| {
            let mut row = vec![stamp(&meta.updated_at), status_text(meta.status).to_owned()];
            if all {
                row.push(meta.cwd.clone());
            }
            row.push(branch.clone().unwrap_or_else(|| "-".to_owned()));
            let title = meta.title.clone().unwrap_or_default();
            row.push(match lineage(meta) {
                Some(lineage) if title.is_empty() => lineage,
                Some(lineage) => format!("{title} {lineage}"),
                None => title,
            });
            row.push(meta.id.to_string());
            row
        })
        .collect();
    crate::table::render(headers, rows)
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
    use servo_agent_sdk::SessionId;

    fn meta(id: &str, title: Option<&str>, updated_at: &str) -> SessionMeta {
        SessionMeta {
            id: SessionId::from(id.to_owned()),
            cwd: "/work".to_owned(),
            title: title.map(str::to_owned),
            created_at: "2026-01-01T00:00:00.000Z".to_owned(),
            updated_at: updated_at.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            parent_id: None,
            depth: 0,
            forked_from: None,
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

        let line = skipped_message(&skipped);
        assert!(line.starts_with("skipped "), "{line}");
        assert!(
            !line.contains("warning:"),
            "the frontend adds the label: {line}"
        );
        assert!(line.contains(skipped.id.as_str()), "{line}");
        assert!(line.contains("expected value at line 1"), "{line}");
    }

    /// A directory holding only children is not an empty one, and the person is
    /// told where they went; an empty one keeps the advice to start a session.
    /// A child resumes by id only while the session that started it is stored, so
    /// the hint does not promise the id works once that session is deleted.
    #[test]
    fn a_resume_with_only_children_is_pointed_at_their_ids() {
        let only_children = StoreError::NothingToResume {
            cwd: "/work".to_owned(),
            only_children: true,
        };
        let hint = hint(&only_children);
        assert_eq!(
            hint,
            "a child session is never the latest; resume one by its id, which \
             `servo session ls` lists, while the session that started it is still stored"
        );

        let empty = StoreError::NothingToResume {
            cwd: "/work".to_owned(),
            only_children: false,
        };
        assert_eq!(super::hint(&empty), "start one without `--resume`");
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

    /// The branch is a column of its own between what the session is doing and
    /// what it was about, and a directory on no branch reads `-`.
    #[test]
    fn a_listing_names_the_branch_each_session_is_on() {
        let on_branch = meta("b", Some("fix it"), "2026-01-02T03:04:05.000Z");
        let off_branch = meta("a", None, "2026-01-01T00:00:00.000Z");
        let listed = [
            Row {
                meta: &on_branch,
                branch: Some("servo/fix".to_owned()),
            },
            Row {
                meta: &off_branch,
                branch: None,
            },
        ];
        assert_eq!(
            table(&listed, false),
            "LAST-ACTIVITY     STATUS  BRANCH     TITLE   ID\n\
             2026-01-02 03:04  idle    servo/fix  fix it  b\n\
             2026-01-01 00:00  idle    -                  a\n"
        );
        let all = table(&listed, true);
        assert!(
            all.starts_with("LAST-ACTIVITY     STATUS  DIR    BRANCH     TITLE"),
            "{all}"
        );
    }

    /// A script reads the same keys as before, and `branch` only when the
    /// directory is on one.
    #[test]
    fn a_json_row_adds_the_branch_only_when_there_is_one() {
        let session = meta("a", Some("fix it"), "2026-01-01T00:00:00.000Z");
        let bare = serde_json::to_string(&session).expect("json");
        let without = serde_json::to_string(&Row {
            meta: &session,
            branch: None,
        })
        .expect("json");
        assert_eq!(without, bare, "no branch, no key");
        let with = serde_json::to_string(&Row {
            meta: &session,
            branch: Some("servo/fix".to_owned()),
        })
        .expect("json");
        assert_eq!(
            with,
            format!("{},\"branch\":\"servo/fix\"}}", &bare[..bare.len() - 1]),
            "the stored keys first, in their order, then the branch"
        );
    }

    /// The branch is read from the directory now, not from the log, so a
    /// session whose checkout switched branches shows where it is.
    #[test]
    fn the_branch_is_read_live_from_the_sessions_directory() {
        let temp = tempfile::tempdir().expect("temp");
        let repo = temp.path().join("proj");
        crate::worktree::testing::repository(&repo, false);
        crate::worktree::testing::git_in(&repo, &["switch", "--quiet", "-c", "feature"]);
        let mut in_repo = meta("a", None, "2026-01-01T00:00:00.000Z");
        in_repo.cwd = repo.to_string_lossy().into_owned();
        let mut gone = meta("b", None, "2026-01-01T00:00:00.000Z");
        gone.cwd = temp.path().join("gone").to_string_lossy().into_owned();

        let metas = [in_repo, gone];
        let listed = rows(&metas);
        assert_eq!(listed[0].branch.as_deref(), Some("feature"));
        assert_eq!(listed[1].branch, None);
    }

    #[test]
    fn a_fork_is_listed_as_forked() {
        let source = meta(
            "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            Some("write the store"),
            "2026-01-02T03:04:05.000Z",
        );
        let mut fork = meta(
            "01ARZ3NDEKTSV4RRFFQ69G5FAW",
            Some("write the store"),
            "2026-01-01T00:00:00.000Z",
        );
        fork.forked_from = Some(servo_agent_sdk::ForkedFrom {
            session_id: source.id.clone(),
            turn: 2,
            seq: 40,
        });
        let mut untitled = fork.clone();
        untitled.id = SessionId::from("c");
        untitled.title = None;
        let metas = [source, fork, untitled];
        assert_eq!(
            table(&rows(&metas), false),
            "LAST-ACTIVITY     STATUS  BRANCH  TITLE                     ID\n\
             2026-01-02 03:04  idle    -       write the store           01ARZ3NDEKTSV4RRFFQ69G5FAV\n\
             2026-01-01 00:00  idle    -       write the store (forked)  01ARZ3NDEKTSV4RRFFQ69G5FAW\n\
             2026-01-01 00:00  idle    -       (forked)                  c\n"
        );
    }

    #[test]
    fn a_turn_that_did_not_complete_is_named_in_the_fork_line() {
        assert_eq!(ended(TurnReason::Completed), "");
        assert_eq!(ended(TurnReason::Interrupted), " (interrupted)");
        assert_eq!(ended(TurnReason::Error), " (ended in an error)");
        assert_eq!(ended(TurnReason::Stopped), " (stopped by a plugin)");
    }

    #[test]
    fn every_fork_refusal_has_a_hint() {
        use servo_agent_core::ForkRefusal;
        for refusal in [
            ForkRefusal::NoFinishedTurn,
            ForkRefusal::NoSuchTurn { asked: 3, turns: 2 },
            ForkRefusal::Unfinished { turn: 2 },
            ForkRefusal::Child,
            ForkRefusal::Missing {
                path: PathBuf::from("/s/blobs/x"),
            },
            ForkRefusal::AbsoluteSpill {
                path: PathBuf::from("/s/outputs/call_1.txt"),
            },
        ] {
            let error = StoreError::Fork {
                source: SessionId::from("01S"),
                refusal,
            };
            let fail = fail(error);
            let problem = fail.to_string();
            assert!(problem.starts_with("cannot fork 01S: "), "{problem}");
            assert!(
                fail.message().len() > problem.len() + 3,
                "{}",
                fail.message()
            );
        }
    }

    #[test]
    fn every_name_refusal_has_a_hint() {
        for refusal in [
            servo_agent_core::NameRefusal::Empty,
            servo_agent_core::NameRefusal::Control,
        ] {
            let fail = fail(StoreError::Name(refusal));
            assert_eq!(fail.to_string(), refusal.to_string());
            assert!(
                fail.message().len() > fail.to_string().len() + 3,
                "{}",
                fail.message()
            );
        }
    }

    #[test]
    fn a_listing_names_its_columns_when_it_is_empty() {
        let text = table(&[], false);
        assert_eq!(text, "LAST-ACTIVITY  STATUS  BRANCH  TITLE  ID\n");
    }

    #[test]
    fn a_listing_pads_to_the_widest_cell() {
        let text = table(
            &rows(&[
                meta("b", Some("do the thing"), "2026-01-02T03:04:05.000Z"),
                meta("a", None, "2026-01-01T00:00:00.000Z"),
            ]),
            false,
        );
        assert_eq!(
            text,
            "LAST-ACTIVITY     STATUS  BRANCH  TITLE         ID\n\
             2026-01-02 03:04  idle    -       do the thing  b\n\
             2026-01-01 00:00  idle    -                     a\n"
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
        insta::assert_snapshot!(table(&rows(&[first, second]), true));
    }

    /// A title comes from task text, which can come from stdin, and a directory
    /// name can hold anything the filesystem allows: a control character in a cell
    /// has to reach the terminal as text, or a later `session ls` replays whatever
    /// the session was given.
    #[test]
    fn a_cell_carries_no_control_character_to_the_terminal() {
        let text = table(
            &rows(&[meta(
                "a",
                Some("\u{1b}[2J\n\t\u{9b}"),
                "2026-01-01T00:00:00.000Z",
            )]),
            false,
        );
        assert_eq!(
            text,
            "LAST-ACTIVITY     STATUS  BRANCH  TITLE                      ID\n\
             2026-01-01 00:00  idle    -       \\u{1b}[2J\\u{a}\\u{9}\\u{9b}  a\n"
        );
        assert!(
            !text.lines().any(|line| line.chars().any(char::is_control)),
            "a cell kept a control character: {text:?}"
        );
    }

    /// Escaping happens before the widths are taken, so a cell that grows when it
    /// is escaped is padded by what it prints and the columns still line up with a
    /// plain cell of the same rendered width.
    #[test]
    fn an_escaped_cell_is_padded_by_what_it_prints() {
        let mut escaped = meta("a", Some("first"), "2026-01-01T00:00:00.000Z");
        escaped.cwd = "\u{9b}".to_owned();
        let mut plain = meta("b", Some("second"), "2026-01-01T00:00:00.000Z");
        plain.cwd = "xxxxxx".to_owned();

        let text = table(&rows(&[escaped, plain]), true);
        assert_eq!(
            text,
            "LAST-ACTIVITY     STATUS  DIR     BRANCH  TITLE   ID\n\
             2026-01-01 00:00  idle    \\u{9b}  -       first   a\n\
             2026-01-01 00:00  idle    xxxxxx  -       second  b\n"
        );
        assert!(
            !text.lines().any(|line| line.chars().any(char::is_control)),
            "a cell kept a control character: {text:?}"
        );
    }

    /// A working directory is a session key, so two directories cannot be allowed
    /// to arrive at one key through a lossy conversion.
    #[cfg(unix)]
    #[test]
    fn a_working_directory_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStringExt as _;

        let dir = tempfile::tempdir().expect("a temporary directory");
        // Nothing has to exist: the key is decided from the bytes alone.
        let path = dir
            .path()
            .join(std::ffi::OsString::from_vec(b"not-\xff-utf8".to_vec()));

        let error = working_directory(&path).expect_err("a non-UTF-8 directory is not a key");
        let text = error.to_string();
        assert!(text.contains("not valid UTF-8"), "{text}");
        assert!(text.contains("not-\u{fffd}-utf8"), "{text}");
    }

    /// A directory that is UTF-8 is keyed by its own bytes, which is what the
    /// listing filters on and a resume looks up.
    #[test]
    fn a_utf8_working_directory_is_its_own_key() {
        assert_eq!(
            working_directory(Path::new("/work")).expect("a key"),
            "/work"
        );
        let dir = tempfile::tempdir().expect("a temporary directory");
        assert_eq!(
            working_directory(dir.path()).expect("a key"),
            dir.path().to_str().expect("a UTF-8 temporary directory")
        );
    }

    /// The status a listing shows is the one field a person scans for, so every
    /// status a session can be stored in has a word of its own and the column is
    /// as wide as the longest of them.
    #[test]
    fn a_listing_names_every_status_a_session_can_be_in() {
        let listed: Vec<SessionMeta> = [
            ("active", SessionStatus::Active),
            ("interrupted", SessionStatus::Interrupted),
            ("error", SessionStatus::Error),
        ]
        .into_iter()
        .map(|(id, status)| {
            let mut session = meta(id, None, "2026-01-01T00:00:00.000Z");
            session.status = status;
            session
        })
        .collect();

        assert_eq!(
            table(&rows(&listed), false),
            "LAST-ACTIVITY     STATUS       BRANCH  TITLE  ID\n\
             2026-01-01 00:00  active       -              active\n\
             2026-01-01 00:00  interrupted  -              interrupted\n\
             2026-01-01 00:00  error        -              error\n"
        );
    }

    /// A store failure offers the move that fixes it. A mistyped id is the one
    /// person-caused failure of the set, and the hint has to name where ids come
    /// from — the listing, not the session directory.
    #[test]
    fn a_mistyped_id_points_at_the_listing_that_shows_the_real_ones() {
        let error = fail(StoreError::InvalidId(SessionId::from(
            "../escape".to_owned(),
        )));
        assert!(
            error.to_string().contains("../escape"),
            "the id it refused was dropped: {error}"
        );
        assert_eq!(
            error.message(),
            format!("{error} (session ids come from `servo session ls`)")
        );
    }

    /// A prefix that names several sessions is refused rather than guessed at, and
    /// the hint is the only thing that turns the refusal into a fix.
    #[test]
    fn an_ambiguous_prefix_asks_for_more_of_the_id() {
        let error = fail(StoreError::Ambiguous {
            prefix: "20260101".to_owned(),
            matches: vec![
                SessionId::from("20260101-120000-dead".to_owned()),
                SessionId::from("20260101-120000-beef".to_owned()),
            ],
        });
        assert!(
            error.to_string().contains("20260101"),
            "the prefix it refused was dropped: {error}"
        );
        assert!(
            error
                .message()
                .ends_with("(type more of the id to name one session)"),
            "{}",
            error.message()
        );
    }
}
