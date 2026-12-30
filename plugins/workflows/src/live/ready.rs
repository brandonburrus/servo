//! Preparing the folders of a run before its first step.

use std::sync::Arc;

use super::{Live, Worker, kept};
use crate::prepare::Preparing;

impl Live {
    pub(super) async fn prepare(self: Arc<Self>, worker: Worker) {
        let workflow = self.held().run.workflow().clone();
        let done = match self.session() {
            Some(session) => {
                let on = Preparing {
                    session: session.as_ref(),
                    home: self.home.as_deref(),
                    cancel: &worker.cancel,
                };
                Some(on.all(&workflow, &self.folder()).await)
            }
            None => None,
        };
        worker.gone.cancel();
        let Some(done) = done.filter(|_| !worker.cancel.is_cancelled()) else {
            return;
        };
        let done = match done {
            Ok(prepared) => {
                self.held().stored.prepared.extend(prepared);
                self.change(|run| Ok::<_, String>(run.prepared()))
            }
            Err(failed) => {
                self.held().stored.setup_said = failed.said.as_deref().map(kept);
                self.change(|run| Ok::<_, String>(run.not_prepared(&failed.why)))
            }
        };
        done.ok();
    }
}
