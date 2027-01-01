//! The shell that an agent can have.

use std::path::PathBuf;

use super::error::{Error, Result};
use servo_agent_protocol::rpc::DescribedShell;

/// A real shell for the model, with the programs of the system.
///
/// Servo's sandbox holds it to the folder that you name here and one for temporary files. A
/// session cannot be opened on a system where that sandbox does not run.
///
/// Everything runs in a [`scratch`](Self::scratch) shell. In any other the model needs a yes for a
/// program that does more than read: give the agent an
/// [`on_permission`](super::Agent::on_permission) handler, or let everything run with
/// [`permissions`](super::Agent::permissions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    /// The folder as it was named, which has to be there once a session is opened.
    workspace: Option<PathBuf>,
    pub(super) read_only: bool,
    allow_hosts: Vec<String>,
    pub(super) unsandboxed: bool,
}

impl Shell {
    fn new(workspace: Option<PathBuf>) -> Self {
        Self {
            workspace,
            read_only: false,
            allow_hosts: Vec::new(),
            unsandboxed: false,
        }
    }

    /// A shell in an empty folder of the session, which is deleted with it. It reaches no other
    /// file of anybody's, and no network.
    #[must_use]
    pub fn scratch() -> Self {
        Self::new(None)
    }

    /// A shell that reads and writes the folder `path`, which all sessions of the agent share.
    /// It reaches no file beside that one, and no network.
    ///
    /// What is in the folder is data: an `AGENTS.md`, a skill, or a hook in it is not read by
    /// Servo.
    #[must_use]
    pub fn workspace(path: impl Into<PathBuf>) -> Self {
        Self::new(Some(path.into()))
    }

    /// Keep it from writing in the workspace. It still has a folder for temporary files.
    #[must_use]
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Let it reach `hosts`, each as `example.com`, `example.com:443`, or `*.example.com`.
    #[must_use]
    pub fn allow_hosts<H: Into<String>>(mut self, hosts: impl IntoIterator<Item = H>) -> Self {
        self.allow_hosts.extend(hosts.into_iter().map(Into::into));
        self
    }

    /// Run it without a sandbox.
    ///
    /// The model can then do all that the user of your program can. That includes reading the
    /// memory and the environment of your program, with every key in them. Use it only where
    /// something else holds the program, such as a container that has nothing to lose.
    #[must_use]
    pub fn unsandboxed(mut self) -> Self {
        self.unsandboxed = true;
        self
    }

    /// Whether it is `above`, or that one without writing.
    pub(super) fn is_within(&self, above: &Self) -> bool {
        let same = Self {
            read_only: self.read_only,
            ..above.clone()
        };
        *self == same && (self.read_only || !above.read_only)
    }

    /// What Servo is told of it.
    pub(super) fn described(&self) -> Result<DescribedShell> {
        let workspace = match &self.workspace {
            Some(path) => Some(
                path.canonicalize()
                    .map_err(|error| Error::Invalid(format!("{}: {error}", path.display())))?,
            ),
            None if self.read_only => {
                return Err(Error::Invalid(
                    "a scratch shell has only its own folder, so it cannot be read-only".to_owned(),
                ));
            }
            None => None,
        };
        Ok(DescribedShell::new()
            .with_workspace(workspace)
            .with_read_only(self.read_only)
            .with_allow_hosts(self.allow_hosts.clone())
            .with_unsandboxed(self.unsandboxed)
            .with_home(user_home()))
    }
}

/// The home folder of whoever runs this program.
pub(super) fn user_home() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.filter(|home| home.is_absolute())
}
