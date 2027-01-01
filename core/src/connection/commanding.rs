//! The commands of a session that run in the program at the other end.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::{
    CancelCommand, CommandDone, HookAnswer, RunCommand, RunHook,
};
use servo_agent_plugin_sdk::{
    CommandProgram, EmptyResult, Error, FrontendHost, ProgramAttached, Result,
};

use super::link::{Link, Unanswered};

fn why(unanswered: Unanswered) -> Error {
    match unanswered {
        Unanswered::Left => Error::Other("the program of this agent ended".to_owned()),
        Unanswered::Refused(error) => error,
    }
}

#[async_trait]
impl CommandProgram for Link {
    async fn run(&self, run: RunCommand) -> Result<CommandDone> {
        self.ask(&run).await.map_err(why)
    }

    async fn hook(&self, run: RunHook) -> Result<HookAnswer> {
        self.ask(&run).await.map_err(why)
    }

    fn cancel(&self, call: u64) {
        self.tell(&CancelCommand::new(call));
    }
}

/// What one client runs, which goes with the client.
#[derive(Default)]
pub(super) struct Running(Mutex<Option<ProgramAttached>>);

impl Running {
    /// Have the session's own commands run in the program of the client behind `link`.
    pub(super) fn offer(&self, frontend: &FrontendHost, link: Arc<Link>) -> Result<EmptyResult> {
        let program = frontend.program().ok_or_else(|| {
            Error::Invalid("this session was not opened with a description".to_owned())
        })?;
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.get_or_insert_with(|| program.attach(link));
        Ok(EmptyResult::default())
    }
}
