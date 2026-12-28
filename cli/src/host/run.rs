//! A run that goes on in a host once whoever started it has left.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    AutomationRun, ChildSpec, Input, Notifications, OpenOptions, RunTells, RunTerms, SessionHandle,
};

use crate::args::Fail;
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
    /// `--no-stream`.
    pub(crate) no_stream: bool,
    /// Whether a screen started it, which what it says while it starts would be drawn over.
    /// Only for whoever starts the host.
    #[serde(skip)]
    pub(crate) from_screen: bool,
    pub(crate) started_by: Option<StartedBy>,
}

/// What an automation says of a session that it starts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StartedBy {
    pub(crate) automation: AutomationRun,
    /// What its last run answered.
    pub(crate) last_answer: Option<String>,
    /// What it is for, as the model reads it.
    pub(crate) item: Option<String>,
    /// Which ends the owner is told of.
    pub(crate) tells: RunTells,
}

impl StartedBy {
    /// What of `all` the owner is told while nobody shows the session.
    pub(super) fn tells_of(&self, all: Notifications) -> Notifications {
        let (error, finished) = match self.tells {
            RunTells::Problems => (true, false),
            RunTells::Never => (false, false),
            _ => (true, true),
        };
        let mut told = all;
        told.error &= error;
        told.finished &= finished;
        // The owner waits for a turn of their own, and here they asked to be told of each.
        told.min_work_s = 0;
        told
    }
}

impl Run {
    /// The run that a person starts beside what is on their screen.
    pub(super) fn aside(task: &str) -> Self {
        Self {
            task: task.to_owned(),
            attach: Vec::new(),
            terms: RunTerms::default(),
            run_as: None,
            no_stream: false,
            from_screen: true,
            started_by: None,
        }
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
