//! Which session a resume opens that names none, and what a run says of one that it cannot
//! resume because it runs.

use std::io::{self, IsTerminal as _};

use servo_agent_core::SessionStore;
use servo_agent_core::host::HostFiles;
use servo_agent_sdk::{ResumeTarget, SessionId, SessionMeta};

use super::running::{Running, unread};
use super::{fail, home, stamp, store};
use crate::args::{Access, Fail, Resume};
use crate::table::{Gives, column};
use crate::worktree_cmd::{Ask, on_terminal};
use crate::{assemble, table};

/// The session that a terminal resumes when it is given none: the one that runs in this
/// checkout, or the latest saved one when none does. The person is asked which when several
/// run.
pub(crate) fn unnamed() -> Result<ResumeTarget, Fail> {
    let running = Running::read(&home()?).map_err(|error| unread(&error))?;
    let (store, cwd) = store()?;
    let mut ask = on_terminal;
    let ask: Option<Ask<'_>> = match io::stdin().is_terminal() && io::stdout().is_terminal() {
        true => Some(&mut ask),
        false => None,
    };
    here(&store, &cwd, &running, ask)
}

/// [`unnamed`], seen from `cwd`. Without `ask` nobody is there to choose.
fn here(
    store: &SessionStore,
    cwd: &str,
    running: &Running,
    ask: Option<Ask<'_>>,
) -> Result<ResumeTarget, Fail> {
    if running.is_empty() {
        return Ok(ResumeTarget::Latest);
    }
    let mut here = store.list_here(cwd).map_err(fail)?.entries;
    // An agent's session is resumed by its id alone, also when it runs.
    here.retain(|meta| meta.parent_id.is_none() && running.of(&meta.id).is_some());
    let chosen = match &here[..] {
        [] => return Ok(ResumeTarget::Latest),
        [one] => one,
        several => choose(several, running, ask)?,
    };
    Ok(ResumeTarget::Id(chosen.id.to_string()))
}

/// Ask which of `sessions` to open.
fn choose<'a>(
    sessions: &'a [SessionMeta],
    running: &Running,
    ask: Option<Ask<'_>>,
) -> Result<&'a SessionMeta, Fail> {
    let headers = vec![
        column("#", Gives::Nothing),
        column("STATUS", Gives::Nothing),
        column("LAST-ACTIVITY", Gives::Nothing),
        column("TITLE", Gives::Title),
        column("ID", Gives::Id),
    ];
    let rows = sessions.iter().enumerate().map(|(at, meta)| {
        vec![
            (at + 1).to_string(),
            running.status(meta).to_owned(),
            stamp(&meta.updated_at),
            meta.title.clone().unwrap_or_default(),
            meta.id.to_string(),
        ]
    });
    let mut listed = format!("{} sessions are running here:", sessions.len());
    for line in table::render_message(headers, rows.collect(), 2).lines() {
        listed.push_str("\n  ");
        listed.push_str(line);
    }
    let Some(ask) = ask else {
        return Err(Fail::new(listed, "resume one by its id"));
    };
    let which = format!("Resume which one? [1-{}] ", sessions.len());
    let mut question = format!("{listed}\n{which}");
    loop {
        let answer = ask(&question).map_err(|error| {
            Fail::new(
                format!("the answer could not be read: {error}"),
                "resume one by its id",
            )
        })?;
        let answer = answer.trim();
        if answer.is_empty() {
            return Err(Fail::new(
                "no session was chosen, so none was opened",
                "servo session ls --running shows them; resume one by its id",
            ));
        }
        let chosen = answer.parse::<usize>().ok();
        if let Some(chosen) = chosen.and_then(|number| sessions.get(number.checked_sub(1)?)) {
            return Ok(chosen);
        }
        question.clone_from(&which);
    }
}

/// What `servo run` says when the session that `resume` names is open in another process,
/// which `held` says: one that runs in a host can be gone on with, or ended.
pub(crate) fn refused(resume: &Resume, held: Fail, access: Access) -> Fail {
    let Some(session) = running_as(resume) else {
        return held;
    };
    let hint = match access {
        // A command can do neither.
        Access::AgentBash => {
            "wait until it has ended, or start another one without --resume".into()
        }
        Access::Human => format!(
            "servo session resume {session} goes on with it in the terminal, and servo session \
             stop {session} ends it"
        ),
    };
    Fail::new(
        format!("session {session} is running, so servo run cannot resume it"),
        hint,
    )
}

/// The session `resume` names, if it runs in a host.
fn running_as(resume: &Resume) -> Option<SessionId> {
    let (store, cwd) = store().ok()?;
    let session = assemble::resolve(&store, resume, &cwd, &mut Vec::new()).ok()?;
    let files = HostFiles::new(&home().ok()?);
    files.find(&session).ok().flatten().map(|host| host.session)
}

#[cfg(test)]
mod tests;
