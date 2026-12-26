//! What `/sessions` does with a stored session besides opening it.
//!
//! The host's list of every session is the surface's own to ask, as its screen does, so the
//! surface runs these and not the command.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_sdk::resume::{self, Named};
use servo_agent_sdk::{
    Completion, Error, ExportFormat, ExportRequest, FrontendServices, NoticeKind, Result,
    SessionHandle, SessionId, SessionLibrary, SessionMeta,
};

use super::{Stored, pick_label};
use crate::frontend::here;
use crate::sessions::exported;
use crate::surface::Shared;

/// One of the words after `/sessions` that act on a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// Put the session that the words name out of sight, or back.
    Archive { words: String, archived: bool },
    /// Write the session that is open down, as the words say.
    Export { words: String },
}

impl Act {
    /// What `args` ask for, if they are not for something else.
    pub(crate) fn of(args: &str) -> Option<Self> {
        let args = args.trim();
        let (word, words) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let words = words.trim().to_owned();
        match word {
            "archive" | "unarchive" => Some(Self::Archive {
                words,
                archived: word == "archive",
            }),
            "export" => Some(Self::Export { words }),
            _ => None,
        }
    }

    pub(crate) async fn run(self, shared: &Shared, session: Arc<dyn SessionHandle>) -> Result<()> {
        let library = shared.library().ok_or_else(|| {
            Error::Invalid("there is no list of sessions to look in here".to_owned())
        })?;
        match self {
            Self::Archive { words, archived } => {
                archive(shared, &*library, &session.id(), &words, archived).await
            }
            Self::Export { words } => export(shared, &*library, &session.id(), &words).await,
        }
    }
}

/// What completes `args` of `/sessions`, given what the command itself has `offered`: only
/// the host's list knows which sessions are archived.
pub(crate) async fn offers(
    args: &str,
    services: &dyn FrontendServices,
    library: &dyn SessionLibrary,
    current: &SessionId,
    offered: Vec<Completion>,
) -> Vec<Completion> {
    let named = match Act::of(args) {
        // The word itself is still being typed.
        Some(Act::Archive { .. }) if !args.trim_start().contains(char::is_whitespace) => None,
        Some(Act::Archive { words, archived }) => Some((words, archived)),
        Some(Act::Export { .. }) | None => None,
    };
    if named.is_none() && !args.trim().is_empty() {
        return offered;
    }
    let Ok(already) = library.stored().await.map(|list| list.archived) else {
        return offered;
    };
    let Some((words, archived)) = named else {
        let shown = |offer: &Completion| !already.iter().any(|id| id.as_str() == offer.value);
        return offered.into_iter().filter(shown).collect();
    };
    let Ok(here) = here() else {
        return Vec::new();
    };
    let Ok(mut stored) = Stored::of(services, &here, current.as_str()).await else {
        return Vec::new();
    };
    stored
        .entries
        .retain(|meta| changes(meta, &already, archived));
    let word = if archived { "archive" } else { "unarchive" };
    let named = resume::offered(&stored.entries, &words).into_iter();
    named
        .map(|meta| {
            Completion::new(format!("{word} {}", meta.id), stored.detail(meta))
                .with_label(pick_label(meta))
        })
        .collect()
}

/// Whether the session of `meta` can be `archived`, or brought back, when the ones in
/// `already` are archived. An agent goes with its session.
fn changes(meta: &SessionMeta, already: &[SessionId], archived: bool) -> bool {
    meta.parent_id.is_none() && already.contains(&meta.id) != archived
}

async fn archive(
    services: &dyn FrontendServices,
    library: &dyn SessionLibrary,
    current: &SessionId,
    words: &str,
    archived: bool,
) -> Result<()> {
    let already = library.stored().await?.archived;
    let mut stored = Stored::of(services, &here()?, current.as_str()).await?;
    stored
        .entries
        .retain(|meta| changes(meta, &already, archived));
    let (question, none) = match archived {
        true => (
            "Archive which session?",
            "There is no other session here to archive",
        ),
        false => ("Bring back which session?", "No session here is archived"),
    };
    let chosen = match resume::named(&stored.entries, words) {
        _ if words.is_empty() => {
            stored
                .choose(services, stored.all(), question, none)
                .await?
        }
        Named::Id(id) => Some(id.to_owned()),
        Named::Several(matched) => stored.choose(services, matched, question, none).await?,
        _ => {
            let such = match archived {
                true => "session here that is not archived",
                false => "archived session here",
            };
            return Err(Error::Invalid(format!(
                "no {such} has a title that matches {words:?}"
            )));
        }
    };
    let Some(id) = chosen else {
        return Ok(());
    };
    let changed = library.archive(&SessionId::new(id), archived).await?;
    services.done();
    let said = match (archived, changed) {
        (true, true) => "Archived. A search still finds it",
        (true, false) => "It is archived already",
        (false, true) => "Not archived any more",
        (false, false) => "It was not archived",
    };
    services.notice(NoticeKind::Feedback, said);
    Ok(())
}

/// Write the session `id` down in the way and the file that `words` say.
async fn export(
    services: &dyn FrontendServices,
    library: &dyn SessionLibrary,
    id: &SessionId,
    words: &str,
) -> Result<()> {
    let path = library.export(id, requested(words)?).await?;
    services.done();
    services.notice(NoticeKind::Feedback, &exported(&path));
    Ok(())
}

/// What the words after `export` ask for: flags, then the name of a file, which can have
/// spaces in it.
fn requested(words: &str) -> Result<ExportRequest> {
    let mut request = ExportRequest::new();
    let mut rest = words.trim();
    while rest.starts_with("--") {
        let (flag, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        request = match flag {
            "--json" => request.with_format(ExportFormat::Json),
            "--thinking" => request.with_thinking(true),
            other => {
                return Err(Error::Invalid(format!(
                    "{other} is not a flag of /sessions export, which takes --json and --thinking"
                )));
            }
        };
        rest = after.trim_start();
    }
    let file = (!rest.is_empty()).then(|| PathBuf::from(rest));
    Ok(request.with_file(file))
}

#[cfg(test)]
mod tests;
