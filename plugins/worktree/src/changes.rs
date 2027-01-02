//! What is not committed, what a branch changed, and what an agent changed in its own
//! worktree, for a screen that shows it.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    ChangeSet, ChangeSide, ChangeSource, ChangeView, ChangedFile, Error, FileDiff, Result,
    SessionCtx, SessionEndAnswer, SessionEndHook, SessionEndInput, SessionOps,
};

use crate::ID;
use crate::git::Refusal;
use crate::git::compared::{Compared, Difference, From, forget};

/// The source of the views that git's history gives.
pub(crate) struct Commits {
    /// Where worktrees are made, when that is known.
    pub(crate) root: Option<PathBuf>,
}

/// Run `work` off the caller's thread.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, Refusal> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Other(format!("comparing the files stopped: {error}")))?
        .map_err(|refusal| Error::Other(refusal.to_string()))
}

fn compared(session: &dyn SessionOps) -> Option<Compared> {
    Compared::at(&session.cwd()?, &session.plugin_dir(ID)?)
}

/// What is compared, in one sentence for the person. `agent` is what they know it by.
fn about(from: &From, agent: &str) -> String {
    match from {
        From::Nothing => "This repository has no commit yet, so every file is new.".to_owned(),
        From::Commit(subject) => format!("Since the last commit, \u{201c}{subject}\u{201d}."),
        From::Branch { branch, default } => match branch {
            Some(branch) => format!("Since {branch} left {default}."),
            None => format!("Since this checkout left {default}."),
        },
        From::Parent { commit, subject } => {
            let short = commit.get(..7).unwrap_or(commit);
            format!("What commit {short}, \u{201c}{subject}\u{201d}, changed.")
        }
        From::Agent { there: true } => {
            format!("Agent {agent} works in its own copy. None of this is in your folder yet.")
        }
        From::Agent { there: false } => {
            format!("Agent {agent}'s copy is gone. This is what it left on its branch.")
        }
    }
}

fn no_checkout() -> Refusal {
    Refusal::new("this folder is not in a git checkout")
}

/// What is not committed in the checkout around `folder`, where no session has to be.
/// `dir` is a private folder that keeps what the comparison needs, for one checkout alone.
///
/// # Errors
///
/// `folder` is in no checkout, or git refused.
pub fn uncommitted(folder: &Path, dir: &Path) -> std::result::Result<ChangeSet, Refusal> {
    let compared = Compared::at(folder, dir).ok_or_else(no_checkout)?;
    let Difference { files, from, root } = compared.uncommitted()?;
    Ok(ChangeSet::new(ChangeView::Uncommitted, about(&from, ""), files).with_root(root))
}

/// How one of the files that [`uncommitted`] found differs, with the same `folder` and `dir`.
///
/// # Errors
///
/// `folder` is in no checkout, or the file's content cannot be read any more.
pub fn uncommitted_file(
    folder: &Path,
    dir: &Path,
    file: &ChangedFile,
    around: u32,
) -> std::result::Result<FileDiff, Refusal> {
    let compared = Compared::at(folder, dir).ok_or_else(no_checkout)?;
    compared.hunks(file, around)
}

/// What one of the files that [`uncommitted`] found held on `side`, with the same `folder` and
/// `dir`.
///
/// # Errors
///
/// As [`uncommitted_file`], and when it is larger than
/// [`MOST_CONTENT`](servo_agent_plugin_sdk::changes::MOST_CONTENT).
pub fn uncommitted_content(
    folder: &Path,
    dir: &Path,
    file: &ChangedFile,
    side: ChangeSide,
) -> std::result::Result<Vec<u8>, Refusal> {
    let compared = Compared::at(folder, dir).ok_or_else(no_checkout)?;
    compared.content(file, side)
}

#[async_trait]
impl ChangeSource for Commits {
    fn id(&self) -> &str {
        "commits"
    }

    async fn views(&self, session: &dyn SessionOps) -> Vec<ChangeView> {
        let Some(compared) = compared(session) else {
            return Vec::new();
        };
        let mut views = vec![ChangeView::Uncommitted];
        if let Ok(Some(_)) = blocking(move || compared.default_branch()).await {
            views.push(ChangeView::Branch);
        }
        views
    }

    async fn has(&self, session: &dyn SessionOps, view: &ChangeView) -> bool {
        matches!(
            view,
            ChangeView::Uncommitted
                | ChangeView::Branch
                | ChangeView::Commit { .. }
                | ChangeView::Agent { .. }
        ) && compared(session).is_some()
    }

    async fn files(&self, session: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet> {
        let compared = compared(session)
            .ok_or_else(|| Error::Invalid("this folder is not in a git checkout".to_owned()))?;
        let mut agent = String::new();
        let Difference { files, from, root } = match view {
            ChangeView::Uncommitted => blocking(move || compared.uncommitted()).await?,
            ChangeView::Branch => {
                blocking(move || {
                    let default = compared.default_branch()?.ok_or_else(|| {
                        Refusal::new("there is no other branch to compare this one with")
                    })?;
                    compared.branch(&default)
                })
                .await?
            }
            ChangeView::Commit { id } => {
                let id = id.clone();
                blocking(move || compared.commit(&id)).await?
            }
            ChangeView::Agent { id } => {
                let info = match session.agent(id).await? {
                    Some(agent) => agent.info().await,
                    None => {
                        return Err(Error::Invalid(format!("this session has no agent {id}")));
                    }
                };
                let branch = info.branch.ok_or_else(|| {
                    Error::Invalid(format!(
                        "agent {id} works in the same files as this session"
                    ))
                })?;
                agent = info.label;
                let own = self.root.clone();
                blocking(move || compared.agent(&branch, own.as_deref())).await?
            }
            _ => return Err(Error::Invalid("worktree has no such view".to_owned())),
        };
        Ok(ChangeSet::new(view.clone(), about(&from, &agent), files).with_root(root))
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
        let compared = compared(session)
            .ok_or_else(|| Error::Invalid("this folder is not in a git checkout".to_owned()))?;
        blocking(move || compared.hunks(&file, around)).await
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
        let compared = compared(session)
            .ok_or_else(|| Error::Invalid("this folder is not in a git checkout".to_owned()))?;
        blocking(move || compared.content(&file, side)).await
    }
}

/// Removes what the comparisons of a session kept when it ends, since nobody has a screen
/// open on them any more, and waits for the files of its last turn.
pub(crate) struct Tidy;

#[async_trait]
impl SessionEndHook for Tidy {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        crate::snapshots::recorded(ctx).await;
        if let Some(dir) = ctx.plugin_dir() {
            let _ = tokio::task::spawn_blocking(move || forget(&dir)).await;
        }
        Ok(SessionEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
