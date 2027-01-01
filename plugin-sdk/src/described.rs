//! The agent that the program at the other end of `servo rpc` described, and the way to the
//! commands that run in that program.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::protocol::connection::{CommandDone, HookAnswer, HookAt, RunCommand, RunHook};
use crate::protocol::rpc::DescribedAgent;
use crate::{Error, Result};

/// The agent that the sessions of this process are, shared by whatever builds them and whatever
/// reaches its program. Clones are the same one.
///
/// It is serialized as the description, for the process that starts a host.
#[derive(Clone, Serialize, Deserialize)]
#[serde(from = "DescribedAgent", into = "DescribedAgent")]
pub struct GivenAgent {
    described: Arc<DescribedAgent>,
    program: ProgramLink,
}

impl GivenAgent {
    #[must_use]
    pub fn new(described: DescribedAgent) -> Self {
        Self {
            described: Arc::new(described),
            program: ProgramLink::default(),
        }
    }

    #[must_use]
    pub fn described(&self) -> &DescribedAgent {
        &self.described
    }

    /// The way to the program that has its tools.
    #[must_use]
    pub fn program(&self) -> &ProgramLink {
        &self.program
    }
}

impl From<DescribedAgent> for GivenAgent {
    fn from(described: DescribedAgent) -> Self {
        Self::new(described)
    }
}

impl From<GivenAgent> for DescribedAgent {
    fn from(given: GivenAgent) -> Self {
        (*given.described).clone()
    }
}

impl PartialEq for GivenAgent {
    fn eq(&self, other: &Self) -> bool {
        self.described == other.described
    }
}

impl fmt::Debug for GivenAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GivenAgent").field(&self.described).finish()
    }
}

/// A program that runs commands, and that is asked at its hooks.
#[async_trait]
pub trait CommandProgram: Send + Sync {
    /// Run one command, for as long as it takes.
    async fn run(&self, run: RunCommand) -> Result<CommandDone>;

    /// Ask it at one of its hooks.
    async fn hook(&self, run: RunHook) -> Result<HookAnswer>;

    /// Nobody waits for this call any more.
    fn cancel(&self, call: u64);
}

/// The programs that offered to run the commands of the sessions of this process.
#[derive(Clone)]
pub struct ProgramLink {
    linked: Arc<Mutex<Linked>>,
    /// What an error calls the program.
    whose: Arc<str>,
}

impl Default for ProgramLink {
    fn default() -> Self {
        Self::named("the program of this agent")
    }
}

#[derive(Default)]
struct Linked {
    /// Those that are there, by number. The last to come is used.
    programs: Vec<(u64, Arc<dyn CommandProgram>)>,
    /// The last number given out, to a program or a call.
    last: u64,
}

impl Linked {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
}

/// Keeps a program there until it is dropped.
#[must_use = "the program is gone as soon as this is dropped"]
pub struct ProgramAttached {
    link: ProgramLink,
    id: u64,
}

/// One call, until it is over or given up.
struct Run {
    program: Arc<dyn CommandProgram>,
    call: u64,
    is_over: bool,
}

impl ProgramLink {
    /// The way to a program that an error calls `whose`, as in `the plugin deploys`.
    #[must_use]
    pub fn named(whose: impl Into<Arc<str>>) -> Self {
        Self {
            linked: Arc::default(),
            whose: whose.into(),
        }
    }

    /// Have commands run in `program`.
    pub fn attach(&self, program: Arc<dyn CommandProgram>) -> ProgramAttached {
        let mut linked = self.lock();
        let id = linked.number();
        linked.programs.push((id, program));
        ProgramAttached {
            link: self.clone(),
            id,
        }
    }

    /// Run a command with `arguments`, until it is over or `cancel` says so.
    ///
    /// # Errors
    ///
    /// When no program is there, it left, or the call was stopped. What the command itself
    /// complains of is no error here.
    pub async fn run(
        &self,
        command: &str,
        subcommand: Option<&str>,
        arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<CommandDone> {
        let mut run = self.begin()?;
        let subcommand = subcommand.map(str::to_owned);
        let asked = RunCommand::new(run.call, command, subcommand, arguments);
        let Some(done) = cancel.run_until_cancelled(run.program.run(asked)).await else {
            return Err(Error::Other("the command was stopped".to_owned()));
        };
        run.is_over = true;
        done
    }

    /// Ask the program at one of its hooks, about the session or, with `subagent`, one below it.
    ///
    /// # Errors
    ///
    /// When no program is there, it left, or it could not say.
    pub async fn hook(&self, subagent: bool, at: HookAt) -> Result<HookAnswer> {
        let mut run = self.begin()?;
        let asked = RunHook::new(run.call, subagent, at);
        let answer = run.program.hook(asked).await;
        run.is_over = true;
        answer
    }

    /// A number for a call that goes to the program another way, which no other call has.
    #[must_use]
    pub fn number(&self) -> u64 {
        self.lock().number()
    }

    /// A call to the program that came last.
    fn begin(&self) -> Result<Run> {
        let mut linked = self.lock();
        let Some((_, program)) = linked.programs.last().cloned() else {
            return Err(Error::Other(format!("{} is not there", self.whose)));
        };
        Ok(Run {
            program,
            call: linked.number(),
            is_over: false,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Linked> {
        self.linked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for ProgramLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramLink")
            .field("programs", &self.lock().programs.len())
            .finish()
    }
}

impl fmt::Debug for ProgramAttached {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramAttached")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for ProgramAttached {
    fn drop(&mut self) {
        self.link.lock().programs.retain(|(id, _)| *id != self.id);
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if !self.is_over {
            self.program.cancel(self.call);
        }
    }
}

#[cfg(test)]
mod tests;
