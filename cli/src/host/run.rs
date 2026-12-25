//! A run that goes on in a host once whoever started it has left.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{ChildSpec, Input, OpenOptions, RunTerms, SessionHandle};

use crate::args::Fail;
use crate::manager::Manager;
use crate::run::read_attachments;

/// What a run is to do, and what its session is held to until that is done.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Run {
    pub(crate) task: String,
    /// `--attach`, which the host reads. It starts in the folder these are relative to.
    pub(crate) attach: Vec<PathBuf>,
    pub(crate) terms: RunTerms,
    /// `--agent`. Its limits are among the terms.
    pub(crate) run_as: Option<ChildSpec>,
    /// `--name`.
    pub(crate) name: Option<String>,
    /// `--no-stream`.
    pub(crate) no_stream: bool,
}

impl Run {
    /// `manager`, opening the session for this run.
    pub(super) fn opened_by(&self, manager: Manager) -> Manager {
        manager
            // There is a task already, so what it changes can go to a worktree at once.
            .placing_at_once()
            .running_as(self.run_as.clone())
            .naming(self.name.clone())
            .beginning(Some(self.terms.clone()))
    }

    /// What the session is asked for, besides `open`.
    pub(super) fn options(&self, open: OpenOptions) -> Result<OpenOptions, Fail> {
        let mut open = open
            .with_limits(self.terms.limits)
            .with_attachments(read_attachments(&self.attach)?);
        open.output_schema.clone_from(&self.terms.output_schema);
        open.approval = self.terms.approve;
        if self.no_stream {
            open.params.insert("stream".to_owned(), false.into());
        }
        Ok(open)
    }

    /// The task, for a session that was asked for with `open`.
    pub(super) fn input(&self, open: &OpenOptions) -> Input {
        Input::new(&self.task)
            .with_attachments(open.attachments.clone())
            .with_from(self.terms.from.clone())
    }
}

/// Give `session` its `task`, which is in the log once this is done.
pub(super) async fn begin(session: &dyn SessionHandle, task: Input) -> Result<(), Fail> {
    let sent = session.send(task).await;
    sent.map(drop)
        .map_err(|error| Fail::read(error.message(), super::start::HINT))
}
