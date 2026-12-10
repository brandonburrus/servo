//! Sessions a plugin can start, and the turn it can ask one for.
//!
//! A command runs *inside* a session, so the handle it is given can start a child
//! but cannot send to the session it is itself running in: that session is busy
//! running the command. A child the plugin started is a handle of its own, and
//! asking it for a turn is how a plugin reads a result.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_protocol::SessionId;

use crate::Result;

/// How deep children may go by default: a session, its child, and that child's
/// child. The bound exists so a plugin that spawns on every turn cannot fork the
/// process into a tree.
pub const DEFAULT_MAX_DEPTH: u8 = 2;

/// Which of the session's commands a child may see.
///
/// The filter applies to both the index line in the prompt and the `PATH` shim, so
/// a child cannot run a command it was not told about. A name the session does not
/// host is ignored rather than an error: a filter is a wish, and the session it is
/// handed to is the one that knows what it hosts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CommandFilter {
    /// Every command the session hosts.
    #[default]
    All,
    /// Only the named ones.
    Only(Vec<String>),
    /// Every one but the named.
    Except(Vec<String>),
}

impl CommandFilter {
    /// Whether a command by this name is visible to the child.
    #[must_use]
    pub fn allows(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(only) => only.iter().any(|allowed| allowed == name),
            Self::Except(except) => !except.iter().any(|denied| denied == name),
        }
    }
}

/// What a plugin asks for when it starts a session of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildSpec {
    /// The first thing the child is told. It is sent as one turn.
    pub task: String,
    /// The system prompt the child runs on, when it is not the one this session
    /// was built with. It replaces the base block; the command index is still
    /// appended.
    pub system_prompt: Option<String>,
    /// The model the child asks, when it is not the one this session uses. The
    /// name is the `provider/model` form config uses.
    pub model: Option<String>,
    /// Which commands the child may see and run.
    pub commands: CommandFilter,
    /// The directory the child works in, when it is not the parent's.
    pub cwd: Option<PathBuf>,
    /// The deepest child that may be started below the one being spawned, counted
    /// the way [`SessionHandle::depth`] counts. A session already at this depth
    /// cannot spawn.
    pub max_depth: u8,
}

impl ChildSpec {
    /// A child that runs `task` with every command the parent has.
    #[must_use]
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            system_prompt: None,
            model: None,
            commands: CommandFilter::All,
            cwd: None,
            max_depth: DEFAULT_MAX_DEPTH,
        }
    }

    /// Run the child on a system prompt of its own.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Ask the child's turns of another model.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Restrict the commands the child may see.
    #[must_use]
    pub fn with_commands(mut self, commands: CommandFilter) -> Self {
        self.commands = commands;
        self
    }

    /// Run the child somewhere other than the parent's directory.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The depth a spawn may reach, counted the way [`SessionHandle::depth`] counts
    /// rather than as a number of levels below the spawning session: a parent at
    /// depth 0 given `1` may start one child, and that child cannot start another.
    #[must_use]
    pub fn with_max_depth(mut self, max_depth: u8) -> Self {
        self.max_depth = max_depth;
        self
    }
}

/// A session a plugin can ask for a turn.
///
/// The handle a command is invoked with is the session that command is running in,
/// and [`ask`](SessionHandle::ask) on it fails with
/// [`Error::Reentrant`](crate::Error::Reentrant): a session cannot answer while it
/// is waiting for its own command. A handle returned by
/// [`spawn`](SessionHandle::spawn) is the child's, and asking it runs one turn.
/// A handle is a name for a session rather than a way of reaching it, so the
/// refusal follows the session: the same session reached through another handle is
/// refused too.
#[async_trait]
pub trait SessionHandle: Send + Sync {
    /// The id of the session this handle drives. It is also the name of its
    /// directory in the store.
    fn id(&self) -> SessionId;

    /// How far below the session that was started by hand this one sits. The
    /// session the owner started is 0, its child is 1, and so on.
    fn depth(&self) -> u8;

    /// Start a child, run its task, and hand back the handle that drives it.
    ///
    /// The child gets its own log directory, its own command socket, and a prompt
    /// whose index lists only the commands `spec.commands` allows. `spec.task` is
    /// its first turn, and this does not return until that turn is over: what a
    /// plugin asked a child to do is what it usually wants the answer to.
    /// [`ask`](SessionHandle::ask) continues the conversation.
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned>;

    /// Send one turn and return the text of the child's last reply.
    ///
    /// Fails with [`Error::Reentrant`](crate::Error::Reentrant) when this handle
    /// names the session the caller is running inside, which includes a handle on
    /// that session kept from before the command started.
    async fn ask(&self, task: &str) -> Result<String>;
}

/// A child session, and what it answered when it was started.
#[derive(Clone)]
pub struct Spawned {
    /// The handle that drives the child, for follow-up turns.
    pub session: Arc<dyn SessionHandle>,
    /// The child's reply to [`ChildSpec::task`].
    pub reply: String,
}

impl fmt::Debug for Spawned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spawned")
            .field("session", &self.session)
            .field("reply", &self.reply)
            .finish()
    }
}

impl fmt::Debug for dyn SessionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionHandle")
            .field("id", &self.id())
            .field("depth", &self.depth())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lets_every_command_through() {
        assert!(CommandFilter::All.allows("hello"));
    }

    #[test]
    fn only_names_the_commands_it_lets_through() {
        let filter = CommandFilter::Only(vec!["hello".to_owned()]);
        assert!(filter.allows("hello"));
        assert!(!filter.allows("job"));
    }

    #[test]
    fn except_names_the_commands_it_holds_back() {
        let filter = CommandFilter::Except(vec!["job".to_owned()]);
        assert!(!filter.allows("job"));
        assert!(filter.allows("hello"));
    }

    #[test]
    fn a_child_spec_starts_with_every_command_and_the_default_depth() {
        let spec = ChildSpec::new("look at the tests");
        assert_eq!(spec.commands, CommandFilter::All);
        assert_eq!(spec.cwd, None);
        assert_eq!(spec.max_depth, DEFAULT_MAX_DEPTH);
        assert_eq!(spec.system_prompt, None);
        assert_eq!(spec.model, None);
    }
}
