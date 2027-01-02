//! What the last turn and the whole session changed, for a screen that shows it.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    ChangeCause, ChangeSet, ChangeSide, ChangeSource, ChangeView, ChangedFile, Error, FileDiff,
    Result, SessionOps,
};

use crate::ID;
use crate::git::Refusal;
use crate::hooks::{LABEL_CHARS, checkout_root, ended};
use crate::shadow::compared::{self, ByCommand};
use crate::shadow::{Compared, Shadow, Since, history_was_removed};

/// What both views hold beside the commands' work.
const EVERYONE: &str = "Includes your own edits and jobs.";

/// The source of [`ChangeView::Turn`] and [`ChangeView::Session`], and of what each file
/// was changed by.
pub(crate) struct Turns;

/// Where the session's shadow repository is, and what it is of. `None` when the session
/// keeps none.
fn place(session: &dyn SessionOps) -> Option<(PathBuf, PathBuf)> {
    // A hook that is off no longer takes the states that are compared here.
    if !session.hooks_active(ID) {
        return None;
    }
    let dir = session.plugin_dir(ID)?;
    let root = checkout_root(&session.cwd()?);
    root.join(".git").exists().then_some((dir, root))
}

/// Run `work` on the session's shadow, off the caller's thread. `None` when nothing was
/// kept yet.
async fn on_shadow<T: Send + 'static>(
    session: &dyn SessionOps,
    work: impl FnOnce(&Shadow) -> std::result::Result<T, Refusal> + Send + 'static,
) -> Result<Option<T>> {
    let Some((dir, root)) = place(session) else {
        return Err(Error::Invalid(
            "this session keeps no checkpoints".to_owned(),
        ));
    };
    ended(&dir).await;
    tokio::task::spawn_blocking(move || {
        if !dir.join("repo/HEAD").is_file() {
            return Ok(None);
        }
        let Some(shadow) = Shadow::open(&dir, &root, None)? else {
            return Ok(None);
        };
        work(&shadow).map(Some)
    })
    .await
    .map_err(|error| Error::Other(format!("comparing the files stopped: {error}")))?
    .map_err(|refusal: Refusal| Error::Other(refusal.to_string()))
}

/// A set for each command that changed a file of the checkout at `root`.
fn sets_of(commands: impl IntoIterator<Item = ByCommand>, root: &Path) -> Vec<ChangeSet> {
    let set = |(call, files)| {
        ChangeSet::new(
            ChangeView::command(call),
            "What this command changed.",
            files,
        )
        .with_root(Some(root.to_owned()))
    };
    commands.into_iter().map(set).collect()
}

/// What the commands of `calls` changed in a session that need not be open, as far as it is
/// kept. `plugin_dir` is this plugin's directory of the session, and `folder` the one the
/// session is in. Nothing is written.
///
/// # Errors
///
/// git could not read what is kept.
pub fn commands_of(
    plugin_dir: &Path,
    folder: &Path,
    calls: &[String],
) -> std::result::Result<Vec<ChangeSet>, String> {
    let root = checkout_root(folder);
    match compared::kept(plugin_dir, &root) {
        Some(repo) => compared::commands(&repo, calls)
            .map(|found| sets_of(found, &root))
            .map_err(|refusal| refusal.to_string()),
        None => Ok(Vec::new()),
    }
}

/// How one file that [`commands_of`] found differs, with up to `around` unchanged lines before
/// and after each change.
///
/// # Errors
///
/// It is not kept any more, or git could not read it.
pub fn file_of(
    plugin_dir: &Path,
    folder: &Path,
    file: &ChangedFile,
    around: u32,
) -> std::result::Result<FileDiff, String> {
    let repo = compared::kept(plugin_dir, &checkout_root(folder))
        .ok_or("what this command changed is not kept any more")?;
    compared::hunks(&repo, file, around).map_err(|refusal| refusal.to_string())
}

/// What the last turn was asked, as the start of a sentence.
fn asked(prompt: Option<&str>) -> String {
    match prompt.map(str::trim).filter(|prompt| !prompt.is_empty()) {
        Some(prompt) => {
            let cut = if prompt.chars().count() >= LABEL_CHARS {
                "\u{2026}"
            } else {
                ""
            };
            format!("Since you asked \u{201c}{prompt}{cut}\u{201d}.")
        }
        None => "Since the last turn started.".to_owned(),
    }
}

#[async_trait]
impl ChangeSource for Turns {
    fn id(&self) -> &str {
        "turns"
    }

    async fn has(&self, session: &dyn SessionOps, view: &ChangeView) -> bool {
        let of_turns = matches!(
            view,
            ChangeView::Turn
                | ChangeView::OneTurn { .. }
                | ChangeView::Command { .. }
                | ChangeView::Session
        );
        of_turns && place(session).is_some()
    }

    async fn views(&self, session: &dyn SessionOps) -> Vec<ChangeView> {
        match place(session) {
            Some(_) => vec![ChangeView::Turn, ChangeView::Session],
            None => Vec::new(),
        }
    }

    async fn files(&self, session: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet> {
        let since = match view {
            ChangeView::Turn => Since::Turn,
            ChangeView::OneTurn { turn_id } => Since::OneTurn(turn_id.clone()),
            ChangeView::Session => Since::Session,
            ChangeView::Command { call } => {
                let sets = self.commands(session, std::slice::from_ref(call)).await?;
                return Ok(sets.into_iter().next().unwrap_or_else(|| {
                    let why =
                        "This command changed no file, or what it changed is not kept any more.";
                    ChangeSet::new(view.clone(), why, Vec::new())
                }));
            }
            _ => return Err(Error::Invalid("checkpoints has no such view".to_owned())),
        };
        let removed = session
            .plugin_dir(ID)
            .is_some_and(|dir| history_was_removed(&dir));
        let busy = session.activity().busy;
        let asked_since = since.clone();
        let found = on_shadow(session, move |shadow| {
            let kept = shadow.kept_a_turn()?;
            Ok((shadow.compare(asked_since)?, shadow.prompt(), kept))
        })
        .await?;
        let kept = matches!(found, Some((_, _, true)));
        let Some((Some(Compared { files, ended }), prompt, _)) = found else {
            let why = if kept && matches!(since, Since::OneTurn(_)) {
                "What this turn changed is not kept any more."
            } else if kept {
                "The files were not kept when the last turn started, because there was no room."
            } else if removed {
                "The checkpoints this compares with were removed to save space."
            } else {
                "No turn has run in this session yet."
            };
            return Ok(ChangeSet::new(view.clone(), why, Vec::new()));
        };
        let start = match since {
            Since::Turn => asked(prompt.as_deref()),
            Since::OneTurn(_) => "Since this turn started.".to_owned(),
            Since::Session => "Since before this session's first turn.".to_owned(),
        };
        let set = ChangeSet::new(view.clone(), format!("{start} {EVERYONE}"), files)
            .with_root(place(session).map(|(_, root)| root));
        // Only a crash leaves a turn without its end.
        Ok(if since != Since::Session && !ended && !busy {
            set.with_note("Servo did not see this turn end, so this compares with the files now")
        } else {
            set
        })
    }

    async fn hunks(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        around: u32,
    ) -> Result<FileDiff> {
        let file = set
            .files
            .get(file)
            .cloned()
            .ok_or_else(|| Error::Invalid("there is no such file in the set".to_owned()))?;
        on_shadow(session, move |shadow| shadow.hunks(&file, around))
            .await?
            .ok_or_else(|| Error::Other("the checkpoints were removed".to_owned()))
    }

    async fn content(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        side: ChangeSide,
    ) -> Result<Vec<u8>> {
        let file = set
            .files
            .get(file)
            .cloned()
            .ok_or_else(|| Error::Invalid("there is no such file in the set".to_owned()))?;
        on_shadow(session, move |shadow| shadow.content(&file, side))
            .await?
            .ok_or_else(|| Error::Other("the checkpoints were removed".to_owned()))
    }

    async fn causes(
        &self,
        session: &dyn SessionOps,
        paths: &[String],
    ) -> Option<Vec<Option<Vec<ChangeCause>>>> {
        let paths = paths.to_vec();
        let busy = session.activity().busy;
        on_shadow(session, move |shadow| shadow.causes(&paths, busy))
            .await
            .ok()
            .flatten()
    }

    async fn commands(&self, session: &dyn SessionOps, calls: &[String]) -> Result<Vec<ChangeSet>> {
        let Some((_, root)) = place(session) else {
            return Ok(Vec::new());
        };
        if calls.is_empty() {
            return Ok(Vec::new());
        }
        let calls = calls.to_vec();
        let found = on_shadow(session, move |shadow| shadow.commands(&calls)).await?;
        let sets = found.into_iter().flatten().map(|(call, files)| {
            ChangeSet::new(
                ChangeView::command(call),
                "What this command changed.",
                files,
            )
            .with_root(Some(root.clone()))
        });
        Ok(sets.collect())
    }
}

#[cfg(test)]
mod tests;
