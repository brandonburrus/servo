//! `servo session archive` and `unarchive`: putting a session out of sight, and back.

use servo_agent_core::storage;
use servo_agent_core::{SessionStore, storage::TrimRefusal};

use super::{fail, store};
use crate::args::Fail;
use crate::out::Out;
use crate::style;

/// Archive the sessions that `ids` name, or bring them back. One that is refused does not
/// keep the others.
pub(crate) fn run(ids: &[String], archived: bool) -> Result<u8, Fail> {
    let (store, _) = store()?;
    let mut out = Out::stdout();
    let mut code = 0;
    for id in ids {
        match one(&store, id, archived) {
            Ok(said) => out.line(style::stdout(said))?,
            Err((why, came)) => {
                why.print();
                code = code.max(came);
            }
        }
    }
    Ok(code)
}

/// What to say of the session `id` names, or why nothing was done and the exit code for it.
fn one(store: &SessionStore, id: &str, archived: bool) -> Result<String, (Fail, u8)> {
    let id = store.resolve(id).map_err(|error| (fail(error), 2))?;
    let changed = storage::archive(store, &id, archived).map_err(|refusal| match refusal {
        TrimRefusal::Store(error) => (fail(error), 2),
        refusal => (refused(&refusal), 1),
    })?;
    Ok(match (archived, changed) {
        (true, true) => format!("Archived {id}. Going on in it brings it back."),
        (true, false) => format!("{id} is archived already."),
        (false, true) => format!("{id} is not archived any more."),
        (false, false) => format!("{id} was not archived."),
    })
}

/// Why a session was not archived, and what to do about it.
pub(crate) fn refused(refusal: &TrimRefusal) -> Fail {
    let hint = match refusal {
        TrimRefusal::Open(id) => {
            format!("servo session stop {id} ends it, or close it where it is open")
        }
        refusal => crate::storage::hint(refusal),
    };
    Fail::new(refusal.to_string(), hint)
}

#[cfg(test)]
mod tests;
