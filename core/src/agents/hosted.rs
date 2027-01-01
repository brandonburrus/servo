//! Work of a plugin that the session holds as a job, beside its agents.
//!
//! A hosted job has a number among the session's jobs, keeps the session from being
//! idle while it goes on, ends with it, and puts its news in the session's mail. What it
//! does is the plugin's business.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use servo_agent_plugin_sdk::{
    BackgroundEntry, CommittedPayload, Error, HostedJob, HostedWork, JobNews, JobPost, JobSpent,
    JobStop, ReportedAgent, Result, SessionId, SpendLimits, WorkflowState,
};

use super::{AgentTable, Report, Stop, Table};
use crate::child::Lineage;
use crate::clock::now_ms;
use crate::events::Emitter;
use crate::tree::Tree;

/// One hosted job.
pub(super) struct Hosted {
    number: u64,
    job: HostedJob,
    started_at_ms: u64,
    stands: Mutex<Stands>,
}

struct Stands {
    state: WorkflowState,
    note: Option<String>,
    ended_at_ms: Option<u64>,
}

impl Hosted {
    fn stands(&self) -> MutexGuard<'_, Stands> {
        self.stands.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn is_live(&self) -> bool {
        self.stands().state.is_live()
    }

    /// Its work, when it is a job of `plugin`.
    pub(super) fn work_of(&self, plugin: &str) -> Option<Arc<dyn HostedWork>> {
        (self.job.plugin == plugin).then(|| Arc::clone(&self.job.work))
    }

    /// What it has to say beside a message of the owner, until it is over.
    pub(super) fn beside_message(&self) -> Option<String> {
        let is_over = self.stands().state.is_over();
        (!is_over).then(|| self.job.work.beside_message()).flatten()
    }

    pub(super) async fn stop(&self, why: Stop) {
        let why = match why {
            Stop::ParentEnded => JobStop::SessionEnded,
            Stop::Exiting => JobStop::Exiting,
            Stop::Owner => JobStop::ByOwner,
            _ => JobStop::Asked,
        };
        self.job.work.stop(why).await;
    }

    pub(super) fn entry(&self) -> BackgroundEntry {
        // Asked first: the work may be telling how it stands at this moment.
        let at = self.job.work.at();
        let stands = self.stands();
        BackgroundEntry::workflow(
            self.number.to_string(),
            self.job.name.clone(),
            stands.state,
            self.started_at_ms,
            stands.ended_at_ms,
        )
        .with_note(stands.note.clone())
        .with_at(at)
    }
}

/// Hold `job` among the jobs of `lineage`'s session.
pub(crate) async fn host(lineage: &Lineage, job: HostedJob) -> Result<Arc<dyn JobPost>> {
    // Held until it is a job, so a shutdown that begins now finds it.
    let _building = lineage.children.begin_build()?;
    let hosting = &lineage.hosting;
    if !hosting.identity().ensure_created(&lineage.emitter) {
        return Err(Error::Invalid(format!(
            "session {} is still opening and cannot be named yet: nothing was started",
            hosting.id()
        )));
    }
    let table = &hosting.place().agents;
    let hosted = Arc::new(Hosted {
        number: super::number_for(lineage).await?,
        job,
        started_at_ms: now_ms(),
        stands: Mutex::new(Stands {
            state: WorkflowState::Preparing,
            note: None,
            ended_at_ms: None,
        }),
    });
    table.saw(hosted.number);
    let account = account(hosting.id(), &hosted.number.to_string());
    let tree = hosting.place().tree.clone();
    tree.join(&account, Some(hosting.id()), hosted.job.limits.into());
    let before = &hosted.job.before;
    tree.carry(&account, before.requests, before.tokens, before.cost_micros);
    table.hosted().insert(hosted.number, Arc::clone(&hosted));
    Ok(Arc::new(Post {
        table: Arc::downgrade(&table.0),
        hosted: Arc::downgrade(&hosted),
        id: hosted.number.to_string(),
        emitter: lineage.emitter.clone(),
        account,
        tree,
    }))
}

/// Where what the agents of job `number` spend is counted, in the terms of the tree: a
/// session between them and `parent`. No session has such an id, since no folder can.
pub(super) fn account(parent: &SessionId, number: &str) -> SessionId {
    SessionId::from(format!("{parent}/{number}"))
}

/// What the plugin holds. It keeps neither the session nor the job.
struct Post {
    table: Weak<Table>,
    hosted: Weak<Hosted>,
    id: String,
    emitter: Emitter,
    account: SessionId,
    tree: Tree,
}

impl fmt::Debug for Post {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Post").field("id", &self.id).finish()
    }
}

impl Post {
    fn stand(&self, state: WorkflowState, note: Option<String>) {
        let Some(hosted) = self.hosted.upgrade() else {
            return;
        };
        let mut stands = hosted.stands();
        stands.state = state;
        stands.note = note;
        stands.ended_at_ms = state.is_over().then(now_ms);
    }

    fn table(&self) -> Option<AgentTable> {
        self.table.upgrade().map(AgentTable)
    }
}

impl JobPost for Post {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn spent(&self) -> JobSpent {
        let used = self.tree.used(&self.account);
        JobSpent::new(used.requests, used.tokens, used.cost_micros)
            .with_reached(self.tree.limit_reached(&self.account))
    }

    fn limit(&self, limits: SpendLimits) {
        self.tree.join(&self.account, None, limits.into());
    }

    fn stands(&self, state: WorkflowState, note: Option<String>) {
        self.stand(state, note);
        // Whether the session is idle can depend on it.
        if let Some(table) = self.table() {
            table.mail().stir();
        }
    }

    fn tell(&self, news: JobNews, state: WorkflowState, note: Option<String>) {
        let posted = self
            .table()
            .zip(self.hosted.upgrade())
            .map(|(table, hosted)| {
                table.mail().post(Report {
                    agent: ReportedAgent::run(self.id.clone(), hosted.job.name.clone()),
                    facts: news.facts,
                    words: news.words.unwrap_or_default(),
                    wakes: news.wakes,
                    is_look: news.is_look,
                })
            });
        self.stand(state, note);
        // Rung once the job stands as the news says, as an agent's ending is.
        drop(posted);
        if let Some(table) = self.table() {
            table.mail().stir();
        }
    }

    fn note(&self, line: &str) {
        if let Some(table) = self.table() {
            table.mail().note(line);
        }
    }

    fn log(&self, kind: &str, data: serde_json::Value) {
        let Some(hosted) = self.hosted.upgrade() else {
            return;
        };
        self.emitter.commit(CommittedPayload::PluginEvent {
            plugin: hosted.job.plugin.clone(),
            kind: kind.to_owned(),
            data,
        });
    }
}

#[cfg(test)]
mod tests;
