//! The session's background jobs for a surface that is not a terminal. `/jobs` shows the same
//! ones there.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Error, JobInfo, JobList, JobLog, JobState, ReadJobLog, RpcError, SessionHandle, SessionJobs,
    StopJob,
};

use crate::agents;
use crate::manager::{self, Host, JobStatus, Record};
use crate::page::{OPEN_LINES, Redact, command, in_order};
use crate::render::cell;

/// The most of a log that is sent, however long its lines are. An open one is read again and
/// again.
const OPEN_BYTES: u64 = 256 * 1024;

pub(crate) struct App;

fn state(record: &Record) -> JobState {
    if record.unverified.is_some() {
        return JobState::Unknown;
    }
    match (record.status, record.exit_code) {
        (JobStatus::Running, _) => JobState::Running,
        (JobStatus::Killed, _) => JobState::Stopped,
        (JobStatus::Exited, Some(0)) => JobState::Finished,
        (JobStatus::Exited, _) => JobState::Failed,
    }
}

fn info(record: &Record, redact: &Redact) -> JobInfo {
    let said = |text: Option<&String>| {
        text.map(|text| cell(text, redact))
            .filter(|text| !text.trim().is_empty())
    };
    JobInfo::new(
        record.id.clone(),
        command(record, redact),
        state(record),
        record.started_at_ms,
    )
    .with_name(said(record.name.as_ref()))
    .with_exit_code(record.exit_code)
    .with_signal(record.signal)
    .with_reason(said(record.unverified.as_ref().or(record.reason.as_ref())))
    .with_ended_at_ms(record.ended_at_ms)
}

fn redactor(session: &Arc<dyn SessionHandle>) -> Arc<Redact> {
    let session = Arc::clone(session);
    Arc::new(move |text: &str| session.redact_text(text))
}

#[async_trait]
impl SessionJobs for App {
    async fn list(&self, session: Arc<dyn SessionHandle>) -> Result<JobList, RpcError> {
        let redact = redactor(&session);
        let jobs = manager::list(&Host::for_session(session.as_ref())).await;
        let jobs = in_order(jobs.map_err(|error| RpcError::failed(&error))?);
        let jobs = jobs.iter().map(|job| info(&job.record, &*redact));
        Ok(JobList::new(jobs.collect()))
    }

    async fn log(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: ReadJobLog,
    ) -> Result<JobLog, RpcError> {
        let redact = redactor(&session);
        let jobs = manager::list(&Host::for_session(session.as_ref())).await;
        let mut jobs = jobs.map_err(|error| RpcError::failed(&error))?.into_iter();
        let Some(job) = jobs.find(|job| job.record.id == asked.id) else {
            return Err(RpcError::failed(&manager::unknown(&asked.id)));
        };
        let most = asked.lines.and_then(|lines| usize::try_from(lines).ok());
        let lines = most.unwrap_or(OPEN_LINES).min(OPEN_LINES);
        let read = tokio::task::spawn_blocking(move || {
            let path = job.log.as_deref().unwrap_or(Path::new(""));
            manager::read_end(path, lines, OPEN_BYTES, &*redact)
        });
        let read = read.await.map_err(std::io::Error::other).flatten();
        let (text, more) = read.map_err(|error| {
            RpcError::failed(&Error::Other(format!("the log could not be read: {error}")))
        })?;
        Ok(JobLog::new(text)
            .with_more(more)
            .with_truncated(job.record.truncated))
    }

    async fn stop(&self, session: Arc<dyn SessionHandle>, asked: StopJob) -> Result<(), RpcError> {
        // The number of an agent is not one of the jobs that are listed.
        let stopped = async {
            agents::refuse_log(
                session.as_ref(),
                &asked.id,
                "stop it as an agent",
                "stop it with /workflows",
            )
            .await?;
            manager::kill(&Host::for_session(session.as_ref()), &asked.id, None).await
        };
        stopped
            .await
            .map(|_| ())
            .map_err(|error| RpcError::failed(&error))
    }
}

#[cfg(test)]
mod tests;
