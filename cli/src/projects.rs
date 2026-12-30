//! What was settled about the projects that the sessions of this process work in.
//!
//! It opens no session itself, so whatever opens some can ask here: the terminal, and what
//! serves an app.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_core::{LoadedConfig, ProjectConfigPolicy, Sources};

use crate::app::{self, Given};
use crate::args::Fail;
use crate::trust::{self, Question};

/// How the config of each project is treated. A clone is of the same projects.
#[derive(Clone, Debug)]
pub(crate) struct Projects {
    /// What the command line says of every config read, such as `-c`.
    given: Given,
    settled: Arc<Mutex<Settled>>,
}

#[derive(Debug)]
struct Settled {
    /// For a session of a folder that nothing was settled for.
    policy: ProjectConfigPolicy,
    /// For the sessions of each folder that was settled by itself.
    apart: BTreeMap<PathBuf, ProjectConfigPolicy>,
}

impl Projects {
    pub(crate) fn new(policy: ProjectConfigPolicy, given: Given) -> Self {
        let settled = Settled {
            policy,
            apart: BTreeMap::new(),
        };
        Self {
            given,
            settled: Arc::new(Mutex::new(settled)),
        }
    }

    pub(crate) fn given(&self) -> &Given {
        &self.given
    }

    pub(crate) fn policy(&self) -> ProjectConfigPolicy {
        self.settled().policy
    }

    /// How a session in `dir` treats its project's config.
    pub(crate) fn policy_in(&self, dir: &Path) -> ProjectConfigPolicy {
        let settled = self.settled();
        settled.apart.get(dir).copied().unwrap_or(settled.policy)
    }

    /// Treat every project that was not settled by itself as `policy` says from here on.
    pub(crate) fn treat_all(&self, policy: ProjectConfigPolicy) {
        self.settled().policy = policy;
    }

    /// Treat the project of the sessions in `dir` as `policy` says from here on.
    pub(crate) fn treat(&self, dir: &Path, policy: ProjectConfigPolicy) {
        self.settled().apart.insert(dir.to_path_buf(), policy);
    }

    /// Settle what the project of `dir` may bring to a session there, or give back what its
    /// owner has to be asked first. The whole project is searched for that.
    pub(crate) fn settle(&self, dir: &Path) -> Result<Option<Question>, Fail> {
        let policy = ProjectConfigPolicy::RequireTrust;
        let sources = app::sources_at(Some(dir), policy, &self.given)?;
        Ok(self.settle_of(dir, &sources)?.err())
    }

    /// The same for a session that an app starts, which may look for the project's files where
    /// an earlier start found them. What is read then says what is left to search.
    pub(crate) fn settle_start(&self, dir: &Path) -> Result<Result<LoadedConfig, Question>, Fail> {
        let policy = ProjectConfigPolicy::RequireTrust;
        let sources = app::sources_at(Some(dir), policy, &self.given)?;
        self.settle_of(dir, &sources.of_a_start())
    }

    fn settle_of(
        &self,
        dir: &Path,
        sources: &Sources,
    ) -> Result<Result<LoadedConfig, Question>, Fail> {
        let found = trust::inspect(sources)?;
        Ok(match found.question {
            Some(question) => Err(question.about_a_session()),
            None => {
                self.treat(dir, sources.project_config);
                Ok(found.loaded)
            }
        })
    }

    fn settled(&self) -> MutexGuard<'_, Settled> {
        self.settled.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
