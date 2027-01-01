//! `servo session ls`, and the store the surfaces share.
//!
//! A listing is read-only: it takes no locks and opens nothing, because a
//! session someone is running right now is exactly the one a person wants to
//! find.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use servo_agent_core::host::HostError;
use servo_agent_core::{ForkRefusal, SessionStore, Skipped, Sources, StoreError, storage};
use servo_agent_plugin_sdk::protocol::rpc::SessionRow;
use servo_agent_plugin_sdk::resume::{self, Named};
use servo_agent_plugin_sdk::{
    ForkFiles, ForkOpts, METHOD_SESSION_RENAME, RenameParams, RenameResult, SessionId, SessionMeta,
    SessionStatus, TurnReason, Warning, joined,
};
use servo_agent_plugin_worktree::git;

use crate::app::Given;
use crate::args::{Access, Fail};
use crate::forks;
use crate::out::Out;
use crate::table::printable_json;
use crate::table::{Gives, column};
use crate::update::version::Version;
use running::{Now, Running};

/// Where sessions live, and the directory this process was started in.
///
/// The second half is what `--resume` with no id and a listing with no `--all`
/// mean by "here".
pub(crate) fn store() -> Result<(SessionStore, String), Fail> {
    store_in(&sources()?)
}

/// The servo home, as [`store`] finds it.
pub(crate) fn home() -> Result<PathBuf, Fail> {
    home_in(&sources()?)
}

fn sources() -> Result<Sources, Fail> {
    Sources::from_process().map_err(|error| {
        Fail::new(
            format!(
                "the working directory could not be read: {}",
                error.problem()
            ),
            "run servo from a directory that exists",
        )
    })
}

/// [`store`] over sources that are already read, so a caller that has settled where
/// the servo home is can say so.
pub(crate) fn store_in(sources: &Sources) -> Result<(SessionStore, String), Fail> {
    let home = home_in(sources)?;
    let cwd = working_directory(&sources.cwd)?;
    Ok((SessionStore::new(home), cwd))
}

pub(crate) fn home_in(sources: &Sources) -> Result<PathBuf, Fail> {
    let home = sources.servo_home().ok_or_else(|| {
        Fail::new(
            "there is no home directory to keep sessions in",
            "set SERVO_HOME to a directory servo may write to",
        )
    })?;
    absolute_home(&home).map_err(|error| {
        Fail::new(
            format!("the home directory could not be resolved: {error}"),
            "set SERVO_HOME to a directory servo may write to",
        )
    })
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
            "end it with servo session stop, or wait for that process to finish"
        }
        StoreError::NotFound(_) => "servo session ls shows what is stored",
        StoreError::InvalidId(_) => "session ids come from servo session ls",
        StoreError::InvalidBlob(_) => "a blob is named by the sha256 of its own bytes",
        StoreError::NotInitialized(_) => "start a new session instead of resuming this one",
        StoreError::NothingToResume {
            only_children: true,
            ..
        } => {
            "a child session is never the latest; resume one by its id, which servo session ls lists, while the session that started it is still stored"
        }
        StoreError::NothingToResume { .. } => {
            "start one without --resume; servo session ls --all shows every session, and \
             --archived those that are archived"
        }
        StoreError::Ambiguous { .. } => "type more of the id to name one session",
        StoreError::Unsaved(_) => {
            "its sessions go when the run ends; servo session ls shows what is stored"
        }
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
                "this log predates $SESSION naming, so it can be resumed but not forked"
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
fn skipped_message(skipped: &Skipped) -> String {
    format!("skipped {skipped}")
}

/// A skipped session as a typed warning, carrying the remedy its store error names.
fn skipped_warning(skipped: &Skipped) -> Warning {
    Warning::new(skipped_message(skipped), hint(&skipped.error))
}

/// What to warn of for the sessions that were passed over: one warning for all of those a
/// newer Servo wrote, and one for each that is broken.
///
/// Somebody who goes back to an older build has many of the first kind at once, and all of
/// them for one reason. A broken session has a reason of its own, so it keeps its line.
pub(crate) fn skipped_warnings(skipped: &[Skipped]) -> Vec<Warning> {
    let (newer, broken): (Vec<_>, Vec<_>) = skipped
        .iter()
        .partition(|skipped| matches!(skipped.error, StoreError::NewerLog { .. }));
    let newer = match newer.as_slice() {
        [] => None,
        [one] => Some(skipped_warning(one)),
        [first, ..] => Some(Warning::new(
            format!(
                "skipped {} sessions written by a newer Servo{}; \
                 servo session ls --unreadable lists them",
                newer.len(),
                writers(&newer)
            ),
            hint(&first.error),
        )),
    };
    newer
        .into_iter()
        .chain(broken.into_iter().map(skipped_warning))
        .collect()
}

/// The version that wrote `newer`, in parentheses, or the newest of several. Empty when no
/// log names one.
fn writers(newer: &[&Skipped]) -> String {
    let versions: BTreeSet<Version> = newer
        .iter()
        .filter_map(|skipped| match &skipped.error {
            StoreError::NewerLog { written_by, .. } => Version::parse(written_by.as_deref()?),
            _ => None,
        })
        .collect();
    match versions.last() {
        None => String::new(),
        Some(only) if versions.len() == 1 => format!(" ({only})"),
        Some(newest) => format!(" (up to {newest})"),
    }
}

/// How many sessions a refusal lists before it only counts the rest.
const CANDIDATES: usize = 10;

/// The stored session `words` name: an id, enough of one to name it, or words from
/// a title.
///
/// Every command that opens a session a person named reads it here, with the match
/// `/resume` makes and among the sessions `/resume` offers: those of this
/// repository, its worktrees included, or of this directory outside one. An id is
/// looked for in the whole store, because it can only mean one session.
pub(crate) fn find(words: &str) -> Result<SessionId, Fail> {
    let (store, cwd) = store()?;
    let listed = store.list_repository(&cwd).map_err(fail)?;
    let refusal = match resume::named(&listed.entries, words.trim()) {
        Named::Id(id) => return store.resolve(id).map_err(fail),
        Named::Several(matched) => several(words, &matched),
        _ => {
            // A whole id is one however it is spelled, and may be another project's.
            if let Ok(id) = store.resolve(words.trim()) {
                return Ok(id);
            }
            let place = match resume::checkout(Path::new(&cwd)) {
                None => "directory",
                Some(_) => "repository",
            };
            Fail::new(
                format!("no session in this {place} has a title that matches {words:?}"),
                "servo session ls --all shows every session; resume one by its id",
            )
        }
    };
    // The one the person means may be one that could not be read.
    warn_skipped(&listed.skipped);
    Err(refusal)
}

/// The refusal for words that several titles answer, which lists them so the next
/// command can name one.
pub(crate) fn several(words: &str, matched: &[&SessionMeta]) -> Fail {
    let headers = vec![
        column("LAST-ACTIVITY", Gives::Nothing),
        column("DIR", Gives::Start),
        column("TITLE", Gives::Title),
        column("ID", Gives::Id),
    ];
    let rows = matched
        .iter()
        .take(CANDIDATES)
        .map(|meta| {
            let title = meta.title.clone().unwrap_or_default();
            let dir = meta.cwd.clone();
            vec![stamp(&meta.updated_at), dir, title, meta.id.to_string()]
        })
        .collect();
    let mut problem = format!("{words:?} matches the titles of {} sessions", matched.len());
    for line in crate::table::render_message(headers, rows, 2).lines() {
        problem.push_str("\n  ");
        problem.push_str(line);
    }
    if matched.len() > CANDIDATES {
        problem.push_str(&format!("\n  and {} more", matched.len() - CANDIDATES));
    }
    Fail::new(problem, "resume one by its id, or type more of its title")
}

/// What to say of the sessions that may run and whose files could not be read: one line for
/// all of those a newer Servo runs, and one for each of the others.
fn unknown(unreadable: &[(SessionId, HostError)]) -> Vec<String> {
    let (newer, others): (Vec<_>, Vec<_>) = unreadable
        .iter()
        .partition(|(_, error)| matches!(error, HostError::Newer { .. }));
    let mut lines = Vec::new();
    let mut others = others;
    if newer.len() > 1 {
        let ids: Vec<_> = newer.iter().map(|(id, _)| id).collect();
        lines.push(format!(
            "whether {} are running is not known: a newer Servo started them",
            joined(&ids)
        ));
    } else {
        others.extend(newer);
    }
    let others = others.into_iter();
    lines
        .extend(others.map(|(id, error)| format!("whether {id} is running is not known: {error}")));
    lines
}

/// Say on stderr which sessions a listing left out.
fn warn_skipped(skipped: &[Skipped]) {
    for warning in skipped_warnings(skipped) {
        warn(format_args!("{}", warning.message));
    }
}

pub(crate) fn warn(what: std::fmt::Arguments<'_>) {
    crate::style::say(crate::style::stderr(format_args!("warning: {what}")));
}

/// Print the stored sessions, newest first, or those of them that are running or archived.
///
/// Sessions that cannot be read are warned of on stderr and do not fail the
/// listing: the rest of the store is still what the person asked to see. `limit`
/// keeps that many of the newest.
pub(crate) fn ls(
    all: bool,
    only_running: bool,
    only_archived: bool,
    json: bool,
    limit: Option<usize>,
    access: Access,
) -> Result<u8, Fail> {
    let (store, cwd) = store()?;
    let mut running = match Running::read(&home()?) {
        Ok(running) => running,
        Err(error) if only_running => return Err(running::unread(&error)),
        // The sessions are there to be listed all the same.
        Err(error) => {
            warn(format_args!("{}", running::unread(&error)));
            Running::default()
        }
    };
    if access == Access::AgentBash {
        running = running.without_lines();
    }
    for line in unknown(&running.unreadable) {
        warn(format_args!("{line}"));
    }
    let all = all || only_running;
    let mut listed = match all {
        true => store.list(None),
        false => store.list_repository(&cwd),
    }
    .map_err(fail)?;
    warn_skipped(&listed.skipped);
    if only_running {
        listed.entries.retain(|meta| running.of(&meta.id).is_some());
    }
    let archived = storage::marks(&store, &listed.entries).archived;
    // One that runs is there to be seen, whatever was said of it before.
    let archived =
        |meta: &SessionMeta| archived.contains(&meta.id) && running.of(&meta.id).is_none();
    listed
        .entries
        .retain(|meta| archived(meta) == only_archived);
    let newest = limit.map_or(listed.entries.len(), |limit| {
        limit.min(listed.entries.len())
    });
    let mut rows = rows(&listed.entries[..newest], &running);
    for row in &mut rows {
        row.archived = only_archived;
    }
    // The folder says which worktree a session is in, once one is in another.
    let folders = all || elsewhere(&cwd, rows.iter().map(|row| row.meta));
    print(&rows, folders, json)
}

/// Print the sessions of another machine, which its rows say all of.
pub(crate) fn print_there(rows: &[SessionRow], json: bool) -> Result<u8, Fail> {
    let rows = rows.iter().map(|row| {
        let running = row.running.as_ref().map(Now::there);
        let status = match (&running, row.meta.status) {
            (Some(now), _) => now.status(),
            (None, SessionStatus::Idle | SessionStatus::Active) => "",
            (None, status) => status_text(status),
        };
        Row {
            meta: &row.meta,
            branch: row.branch.clone(),
            running,
            archived: row.archived,
            status,
        }
    });
    print(&rows.collect::<Vec<_>>(), true, json)
}

/// Print `rows`, each with its folder if the `folders` differ.
fn print(rows: &[Row<'_>], folders: bool, json: bool) -> Result<u8, Fail> {
    let mut out = Out::stdout();
    if json {
        for row in rows {
            match serde_json::to_string(row) {
                Ok(line) => {
                    out.line(printable_json(line))?;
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
        out.text(table(rows, folders))?;
    }
    Ok(0)
}

/// Whether any of `sessions`, which are of the repository `cwd` is in, works in another of its
/// checkouts than that one.
fn elsewhere<'a>(cwd: &str, sessions: impl IntoIterator<Item = &'a SessionMeta>) -> bool {
    let Some(here) = resume::checkout(Path::new(cwd)) else {
        return false;
    };
    let folders: BTreeSet<_> = sessions.into_iter().map(|meta| meta.cwd.as_str()).collect();
    let is_here = |folder: &&str| resume::checkout(Path::new(folder)).as_ref() == Some(&here);
    !folders.iter().all(is_here)
}

/// Print the stored sessions that cannot be read, from every directory, and why.
///
/// A log that cannot be read does not say where its session worked, so there is no "here".
pub(crate) fn ls_unreadable(json: bool, limit: Option<usize>) -> Result<u8, Fail> {
    let (store, _) = store()?;
    let mut skipped = store.list(None).map_err(fail)?.skipped;
    // An id begins with the time the session was made.
    skipped.sort_by(|a, b| b.id.cmp(&a.id));
    skipped.truncate(limit.unwrap_or(usize::MAX));
    let mut out = Out::stdout();
    if json {
        for Skipped { id, error } in &skipped {
            let row = serde_json::json!({"id": id, "reason": error.to_string()});
            out.line(printable_json(row.to_string()))?;
        }
    } else {
        let headers = vec![column("ID", Gives::Id), column("REASON", Gives::Wraps)];
        let rows = skipped
            .iter()
            .map(|skipped| vec![skipped.id.to_string(), skipped.error.to_string()])
            .collect();
        out.text(crate::table::render(headers, rows))?;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    running: Option<Now<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    archived: bool,
    /// The word for it, which `--json` says in keys of their own.
    #[serde(skip)]
    status: &'static str,
}

/// The rows for `metas`, each with the branch its directory is on now, and what it does
/// when it is one of `running`.
///
/// Read live rather than recorded: the branch is git's state, and a checkout
/// switched since the session started would otherwise be listed on a branch it
/// has left. Detection reads files only, so a listing starts no process.
fn rows<'a>(metas: &'a [SessionMeta], running: &'a Running) -> Vec<Row<'a>> {
    metas
        .iter()
        .map(|meta| Row {
            meta,
            branch: git::branch_at(Path::new(&meta.cwd)),
            running: running.now(&meta.id),
            archived: false,
            status: running.status(meta),
        })
        .collect()
}

/// Copy a stored session up to a finished turn into a new one, and say how to
/// reach it.
///
/// The new id goes to stdout with the command that resumes it, because the fork
/// is what this command produces: a script that forks reads the id from where it
/// reads any answer.
pub(crate) fn fork(opts: &ForkOpts, given: &Given) -> Result<u8, Fail> {
    let (store, _) = store()?;
    let source = store.resolve(&opts.source).map_err(fail)?;
    let forked = forks::Asked::of(&store, &source, opts, given).fork()?;
    let mut out = Out::stdout();
    out.line(crate::style::stdout(format_args!(
        "Forked {source} at turn {}{} into {}.",
        forked.from.turn,
        ended(forked.reason),
        forked.id
    )))?;
    for (label, fact) in forks::facts(&forked) {
        out.line(crate::style::stdout(format_args!("{label}: {fact}")))?;
    }
    for note in &forked.notes {
        out.line(crate::style::stdout(note))?;
    }
    out.line(crate::style::stdout(format_args!(
        "Resume with: servo session resume {}",
        forked.id
    )))?;
    Ok(0)
}

/// A copy of the session `named` is, or of the newest one of this checkout, for `--fork` to
/// go on in. The original is read without its lock, so it can be running.
///
/// What was copied is said on stderr, since the copy is the session the caller drives.
pub(crate) fn fork_to_resume(named: Option<&str>, given: &Given) -> Result<SessionId, Fail> {
    let (store, cwd) = store()?;
    let source = match named {
        Some(id) => store.resolve(id).map_err(fail)?,
        None => {
            let (id, bypassed) = store.latest_in(&cwd).map_err(fail)?;
            warn_skipped(&bypassed);
            id
        }
    };
    // The copy ends on the latest finished turn, so its files are those of now.
    let opts = ForkOpts::new(source.to_string()).with_files(Some(ForkFiles::Now));
    let forked = forks::Asked::of(&store, &source, &opts, given).fork()?;
    crate::style::say(crate::style::stderr(format_args!(
        "servo: forked {source} at turn {}{} into {}",
        forked.from.turn,
        ended(forked.reason),
        forked.id
    )));
    if let [(_, worktree), (_, branch), ..] = forks::facts(&forked).as_slice() {
        crate::style::say(crate::style::stderr(format_args!(
            "servo: it works in {worktree} on branch {branch}"
        )));
    }
    for note in &forked.notes {
        crate::style::say(crate::style::stderr(format_args!("servo: {note}")));
    }
    Ok(forked.id)
}

/// Delete the copy `--fork` made for a start that did not come to open it, and the worktree
/// that was made for it.
pub(crate) fn drop_fork(id: &SessionId, given: &Given) {
    let dropped = store().and_then(|(store, _)| {
        let locked = store.lock_only(id).map_err(fail)?;
        forks::drop_worktree(&store, id, given);
        store.remove(locked).map(|_| ()).map_err(fail)
    });
    if dropped.is_err() {
        crate::style::say(crate::style::stderr(format_args!(
            "warning: the copy {id} was not opened and could not be deleted"
        )));
    }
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
        "Renamed {session} to {title}."
    )))?;
    Ok(0)
}

/// `servo session rename --current <name>`: name the session this command runs
/// inside, by asking it. It holds its own lock, so the store cannot be written
/// from here.
pub(crate) fn rename_current(name: &str) -> Result<u8, Fail> {
    let outside = || {
        Fail::new(
            "no session is running this command",
            "--current works inside a session; name any other with its id",
        )
    };
    if std::env::var_os("SERVO_SOCKET").is_none_or(|socket| socket.is_empty()) {
        return Err(outside());
    }
    let answer = crate::shim::Client::from_env()
        .and_then(|client| {
            let params = RenameParams::new(client.token(), name);
            client.ask::<_, RenameResult>(METHOD_SESSION_RENAME, params)
        })
        .map_err(|error| {
            Fail::new(
                error.problem().to_owned(),
                "see servo session rename --help",
            )
        })?
        .ok_or_else(outside)?;
    let session = std::env::var("SERVO_SESSION_ID").unwrap_or_else(|_| "the session".to_owned());
    let mut out = Out::stdout();
    out.line(crate::style::stdout(format_args!(
        "Renamed {session} to {}.",
        answer.title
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
        _ => " (ended)",
    }
}

/// What a listing says about a fork or an agent, after its title.
///
/// A fork starts with its source's first message, so without this the two rows
/// would read the same, and an agent works in the folder of the session that started it, so
/// its row could be taken for that one's. Where each came from is `forked_from` and
/// `parent_id` in `--json`, not a row's width.
pub(crate) fn lineage(meta: &SessionMeta) -> Option<String> {
    let mark = match (&meta.forked_from, &meta.parent_id) {
        (Some(_), _) => "(forked)",
        (None, Some(_)) => "(agent)",
        (None, None) => return None,
    };
    Some(mark.to_owned())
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
    let mut headers = vec![
        column("LAST-ACTIVITY", Gives::Nothing),
        column("STATUS", Gives::Nothing),
    ];
    if all {
        headers.push(column("DIR", Gives::Start));
    }
    let branch = column("BRANCH", Gives::End);
    // With the folder beside it there is less room, and the folder says more.
    headers.push(if all { branch.extra() } else { branch });
    headers.push(column("TITLE", Gives::Title));
    headers.push(column("ID", Gives::Id));

    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let Row {
                meta,
                branch,
                status,
                ..
            } = row;
            let mut row = vec![stamp(&meta.updated_at), (*status).to_owned()];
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
        _ => "unknown",
    }
}

pub(crate) mod archiving;
pub(crate) mod exporting;
pub(crate) mod moving;
pub(crate) mod removing;
pub(crate) mod resuming;
pub(crate) mod running;
pub(crate) mod searching;
pub(crate) mod sending;
pub(crate) mod stopping;
#[cfg(test)]
mod tests;
pub(crate) mod waiting;
pub(crate) mod working;
