//! What changed in the files, asked of the plugins that can compare them.
//!
//! The session's owner asks while a turn runs, so this is a cell that the session, its
//! handle, and a reload share, as [`SharedContext`](crate::SharedContext) is.

use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, PoisonError, RwLock};

use futures::FutureExt as _;
use servo_agent_plugin_sdk::{
    ChangeSet, ChangeSide, ChangeSource, ChangeView, Error, FileDiff, RegisteredChangeSource,
    Result, SessionOps,
};

/// The order a surface offers the views in, whichever source gives them.
const ORDER: [ChangeView; 4] = [
    ChangeView::Turn,
    ChangeView::Uncommitted,
    ChangeView::Session,
    ChangeView::Branch,
];

/// The sources of the enabled plugins, which a reload replaces.
#[derive(Clone, Default)]
pub struct ChangeSources(Arc<RwLock<Vec<Arc<dyn ChangeSource>>>>);

impl fmt::Debug for ChangeSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<String> = self.all().iter().map(|one| one.id().to_owned()).collect();
        f.debug_tuple("ChangeSources").field(&ids).finish()
    }
}

impl ChangeSources {
    #[must_use]
    pub fn new(sources: &[RegisteredChangeSource]) -> Self {
        let cell = Self::default();
        cell.set(sources);
        cell
    }

    /// Ask these from now on.
    pub fn set(&self, sources: &[RegisteredChangeSource]) {
        let sources = sources.iter().map(RegisteredChangeSource::item_arc);
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = sources.collect();
    }

    fn all(&self) -> Vec<Arc<dyn ChangeSource>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) async fn views(&self, session: &dyn SessionOps) -> Vec<ChangeView> {
        let mut had = Vec::new();
        for source in self.all() {
            had.extend(guarded(source.views(session)).await.unwrap_or_default());
        }
        ORDER
            .into_iter()
            .filter(|view| had.contains(view))
            .collect()
    }

    pub(crate) async fn files(
        &self,
        session: &dyn SessionOps,
        view: &ChangeView,
    ) -> Result<ChangeSet> {
        let source = self.of(session, view).await?;
        let mut set = guarded(source.files(session, view)).await??;
        // An agent's own worktree is not what the session's commands changed, neither is a
        // commit, which can be an old one, and one command is its own cause.
        let is_own = !matches!(
            view,
            ChangeView::Agent { .. } | ChangeView::Command { .. } | ChangeView::Commit { .. }
        );
        if is_own && !set.files.is_empty() {
            let paths: Vec<String> = set.files.iter().map(|file| file.path.clone()).collect();
            for source in self.all() {
                let Ok(Some(causes)) = guarded(source.causes(session, &paths)).await else {
                    continue;
                };
                for (file, causes) in set.files.iter_mut().zip(causes) {
                    file.causes = causes;
                }
                break;
            }
        }
        Ok(set)
    }

    /// What the commands of `calls` changed, as the sources record it.
    pub(crate) async fn commands(
        &self,
        session: &dyn SessionOps,
        calls: &[String],
    ) -> Result<Vec<ChangeSet>> {
        let mut sets = Vec::new();
        for source in self.all() {
            sets.extend(guarded(source.commands(session, calls)).await??);
        }
        Ok(sets)
    }

    pub(crate) async fn hunks(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        around: u32,
    ) -> Result<FileDiff> {
        if file >= set.files.len() {
            return Err(Error::Invalid(
                "there is no such file in the set".to_owned(),
            ));
        }
        let source = self.of(session, &set.view).await?;
        guarded(source.hunks(session, set, file, around)).await?
    }

    pub(crate) async fn content(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        side: ChangeSide,
    ) -> Result<Vec<u8>> {
        if file >= set.files.len() {
            return Err(Error::Invalid(
                "there is no such file in the set".to_owned(),
            ));
        }
        let source = self.of(session, &set.view).await?;
        guarded(source.content(session, set, file, side)).await?
    }

    async fn of(
        &self,
        session: &dyn SessionOps,
        view: &ChangeView,
    ) -> Result<Arc<dyn ChangeSource>> {
        for source in self.all() {
            if guarded(source.has(session, view)).await.unwrap_or(false) {
                return Ok(source);
            }
        }
        Err(Error::Invalid(
            "that comparison is not available in this session".to_owned(),
        ))
    }
}

/// `asked`, with a panic of the plugin's as an error: it costs its answer and not the
/// session.
async fn guarded<T>(asked: impl Future<Output = T>) -> Result<T> {
    AssertUnwindSafe(asked)
        .catch_unwind()
        .await
        .map_err(|_| Error::Other("the plugin that compares the files failed".to_owned()))
}

#[cfg(test)]
mod tests;
