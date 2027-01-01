//! Loading a skill for a session that has it read from the start.

use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::{Command, CommandIo, Invocation};
use tokio::io::AsyncWrite;

use crate::catalog::discover;
use crate::command::{Audience, Form, SkillCommand};
use crate::settings::Dirs;
use crate::slash::wrapped;

/// What `command`, the `skill` command the model has in a session, loads as `name`, in the same
/// `<skill>` block that `/<name>` sends.
///
/// It goes through the command so that a session is given what it could have loaded
/// itself: the skills of its own directories, less the ones a person holds back from
/// the model.
///
/// # Errors
///
/// Why the skill could not be loaded, as a phrase.
pub async fn preload(command: &dyn Command, name: &str) -> Result<String, String> {
    let (out, err) = (Capture::default(), Capture::default());
    let argv = vec![name.to_owned()];
    let code = command
        .invoke(
            Invocation::new(argv, PathBuf::new()),
            CommandIo::new(out.clone(), err.clone()),
        )
        .await
        .map_err(|error| error.to_string())?;
    if code == 0 {
        return Ok(wrapped(name, &out.text()));
    }
    let said = err.text();
    let problem = said.lines().next().unwrap_or_default();
    Err(problem
        .strip_prefix("error: ")
        .unwrap_or(problem)
        .to_owned())
}

/// What the skill `name` in the folder `dir` says, in the same block as [`preload`], or `None`
/// when there is none of that name.
///
/// # Errors
///
/// Why the skill could not be loaded, as a phrase.
pub async fn preload_from(dir: PathBuf, name: &str) -> Option<Result<String, String>> {
    let catalog = discover(&Dirs::only(dir.clone()));
    if catalog.skills.iter().any(|skill| skill.name == name) {
        let command = SkillCommand::new(Arc::new(catalog), Audience::Model, Form::Model);
        return Some(preload(&command, name).await);
    }
    let broken = catalog.skipped.into_iter();
    let mut broken = broken.filter(|skipped| skipped.dir == dir.join(name));
    broken.next().map(|skipped| Err(skipped.problem))
}

/// A sink that can be read back, since `CommandIo` takes its writers by value.
#[derive(Clone, Debug, Default)]
pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    pub(crate) fn text(&self) -> String {
        let bytes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests;
