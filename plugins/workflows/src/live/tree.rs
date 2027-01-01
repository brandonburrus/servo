//! The worktrees that steps work in.

use std::path::Path;
use std::sync::Arc;

use futures::future::join_all;
use servo_agent_plugin_sdk::SessionOps;

use super::{Live, Worker, standing};
use crate::files;
use crate::store::{self, Stored, Tree};
use crate::value::Value;

impl Live {
    /// The worktree that `work` is done in, which is made when this is the first step in it.
    ///
    /// # Errors
    ///
    /// Why there is none, or which file of `named` it does not have.
    pub(super) async fn tree(
        self: &Arc<Self>,
        work: usize,
        named: &[Value],
        session: &Arc<dyn SessionOps>,
    ) -> Result<Option<Tree>, String> {
        let (root, label) = {
            let run = &self.held().run;
            let Some(root) = run.tree_of(work) else {
                return Ok(None);
            };
            (root, format!("{} {}", self.name, run.name(root)))
        };
        // One at a time, so that steps that start together share theirs.
        let _one = self.making.lock().await;
        let there = self.held().stored.trees.get(&root).cloned();
        let tree = match there {
            Some(tree) => tree,
            None => {
                let made = session.start_worktree(&label).await;
                let made = made.map_err(|error| {
                    format!("its worktree could not be made: {}", error.message())
                })?;
                for note in &made.notes {
                    self.note(&format!("The worktree of {label}: {note}"));
                }
                let tree = Tree::from(made);
                self.held().stored.trees.insert(root, tree.clone());
                self.save();
                // The run may have ended in the meantime.
                self.sweep(Some(Arc::clone(session)));
                tree
            }
        };
        // One that was removed when the session ended is made again by what works in it.
        let is_there = tree.dir.is_dir();
        let missing = named.iter().map(Value::text).find(|path| {
            let is_own = !files::is_copy(&self.dir, Path::new(path));
            is_there && is_own && !tree.dir.join(path).is_file()
        });
        match missing {
            Some(path) => Err(format!(
                "its worktree has no file {path}; one that git ignores is not in it"
            )),
            None => Ok(Some(tree)),
        }
    }

    /// End every worktree that no step can work in any more.
    pub(super) fn sweep(self: &Arc<Self>, session: Option<Arc<dyn SessionOps>>) {
        let Some(session) = session else {
            return;
        };
        let over: Vec<usize> = {
            let held = self.held();
            let trees = held.stored.trees.keys().copied();
            trees.filter(|tree| !held.run.needs_tree(*tree)).collect()
        };
        for tree in over {
            self.close(tree, Arc::clone(&session));
        }
    }

    /// End the worktree `root`, and tell the run once it is done.
    pub(super) fn close(self: &Arc<Self>, root: usize, session: Arc<dyn SessionOps>) {
        if self.held().closing.insert(root) {
            tokio::spawn(closed(Arc::clone(self), root, session));
        }
    }
}

async fn closed(live: Arc<Live>, root: usize, session: Arc<dyn SessionOps>) {
    let (tree, workers) = {
        let held = live.held();
        let workers = held.workers.iter();
        let workers = workers.filter(|(work, _)| held.run.tree_of(**work) == Some(root));
        let workers: Vec<Worker> = workers.map(|(_, worker)| worker.clone()).collect();
        (held.stored.trees.get(&root).cloned(), workers)
    };
    // One that was stopped may still write to it.
    join_all(workers.iter().map(|worker| worker.gone.cancelled())).await;
    let mut branch = None;
    let mut says = None;
    if let Some(tree) = &tree {
        let left = session.end_worktree(&tree.worktree).await;
        branch = left.committed.then(|| tree.worktree.branch.clone());
        let name = live.held().run.name(root);
        says = told(&live.name, &name, &left);
    }
    let is_over = {
        let mut held = live.held();
        held.stored.trees.remove(&root);
        held.closing.remove(&root);
        held.stored.left.extend(says.clone());
        standing(held.run.state()).is_over()
    };
    live.save();
    if let (true, Some(says)) = (is_over, says) {
        // The news of its end was without this.
        live.note(&says);
    }
    if !is_over {
        live.change(|run| Ok::<_, String>(run.closed(root, branch)))
            .ok();
    }
}

/// What the session is told of a worktree that stays after it is over.
fn told(workflow: &str, step: &str, left: &servo_agent_plugin_sdk::WorktreeLeft) -> Option<String> {
    if left.uncommitted.is_empty() {
        return None;
    }
    let files = match left.uncommitted.len() {
        1 => "1 file".to_owned(),
        many => format!("{many} files"),
    };
    Some(format!(
        "{step} of the workflow {workflow} left {files} uncommitted in its worktree. {}",
        left.facts.join(" ")
    ))
}

/// End the worktrees of a run that nothing works on any more, which is in `dir`.
pub(crate) async fn end_all(dir: &Path, stored: &mut Stored, session: &dyn SessionOps) {
    if stored.trees.is_empty() {
        return;
    }
    for tree in std::mem::take(&mut stored.trees).into_values() {
        let left = session.end_worktree(&tree.worktree).await;
        if !left.uncommitted.is_empty() {
            let _ = session.leave_note(&left.facts.join(" "));
        }
    }
    let _ = store::save(dir, stored);
}
