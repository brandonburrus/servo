//! What changed in the session's files, for a screen that shows it.
//!
//! A plugin that can compare two states of the files contributes a [`ChangeSource`], and
//! a surface reads it through the session
//! ([`SessionDriver::changes`](crate::SessionDriver::changes)). Nothing here changes a
//! file. [`git`] has the comparison itself, for a source that keeps its states in a git
//! repository.

pub mod git;

pub use crate::protocol::changes::*;
use async_trait::async_trait;

use crate::Result;
use crate::session::SessionOps;

/// The longest file whose lines are shown, in bytes.
pub const MOST_BYTES: u64 = 1024 * 1024;

/// The most changed lines of one file that are shown.
pub const MOST_LINES: u64 = 20_000;

/// The largest file that is given whole as it was before or after a change, in bytes.
pub const MOST_CONTENT: u64 = 32 * 1024 * 1024;

/// How many unchanged lines come before and after each change when nobody asks for another
/// number.
pub const AROUND: u32 = 3;

/// Something that can compare states of a session's files.
///
/// Every method is asked for one session, which can be in another checkout than the one
/// the plugin was registered in.
#[async_trait]
pub trait ChangeSource: Send + Sync {
    /// The source's name inside its plugin, such as `turns`.
    fn id(&self) -> &str;

    /// The views it can give of this session now, without [`ChangeView::Agent`]. Empty
    /// outside what it knows how to compare.
    async fn views(&self, session: &dyn SessionOps) -> Vec<ChangeView>;

    /// Whether it answers for `view`. An agent's is asked for by its id and is in no list.
    async fn has(&self, session: &dyn SessionOps, view: &ChangeView) -> bool {
        self.views(session).await.contains(view)
    }

    /// The files that differ in `view` now.
    ///
    /// # Errors
    ///
    /// The view cannot be given. The error says why, for the person to read.
    async fn files(&self, session: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet>;

    /// How the file at index `file` of `set` differs, as it was when the set was made, with
    /// up to `around` unchanged lines before and after each change.
    ///
    /// The set may come back from another process with [that file alone](ChangeSet::only)
    /// in it, so what it says is checked before it is used.
    ///
    /// # Errors
    ///
    /// The file's content cannot be read any more.
    async fn hunks(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        around: u32,
    ) -> Result<FileDiff>;

    /// What the file at index `file` of `set` held on `side`, for a surface that shows something
    /// else than its lines. Nothing where there was no such file. As with
    /// [`hunks`](Self::hunks), what the set says is checked.
    ///
    /// # Errors
    ///
    /// The source cannot give it, or the file has more than [`MOST_CONTENT`].
    async fn content(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        side: ChangeSide,
    ) -> Result<Vec<u8>> {
        let _ = (session, set, file, side);
        Err(crate::Error::Invalid(
            "only the lines of this comparison can be read".to_owned(),
        ))
    }

    /// What changed each of `paths` during the session, for a source that records it.
    ///
    /// `None` when it does not. Otherwise one entry for each path, empty for one that
    /// nothing changed, and `None` for one that it cannot tell about.
    async fn causes(
        &self,
        session: &dyn SessionOps,
        paths: &[String],
    ) -> Option<Vec<Option<Vec<ChangeCause>>>> {
        let _ = (session, paths);
        None
    }

    /// What the commands of `calls` changed, for a source that records it: a set with the view
    /// [`ChangeView::Command`] for each one that changed a file and is still kept.
    ///
    /// # Errors
    ///
    /// The files cannot be compared.
    async fn commands(&self, session: &dyn SessionOps, calls: &[String]) -> Result<Vec<ChangeSet>> {
        let _ = (session, calls);
        Ok(Vec::new())
    }
}
