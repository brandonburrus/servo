//! Reading a file for a command as a program of its `bash` call would.
//!
//! A hosted command runs in Servo's own process, outside the sandbox. So the file is not
//! opened here: `cat` is started through the session's executor and its output is taken,
//! and what holds for a program holds for the file, through links and swaps too.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::helpers::program;
use servo_agent_plugin_sdk::{Error, Executor, FileHost, FileRule, Result, SpawnSpec, Stdin};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use crate::permissions::Permissions;
use crate::session::file_access;
use crate::supervisor::Supervisor;

/// How much is kept of what the reader says is wrong.
const MOST_SAID: usize = 4 * 1024;

/// What the programs of a session run in.
#[derive(Clone)]
pub(crate) struct Confinement {
    pub(crate) executor: Arc<dyn Executor>,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) guard_dir: Option<PathBuf>,
}

/// Reads for the commands of one call.
pub(super) struct Reader {
    pub(super) confinement: Confinement,
    pub(super) permissions: Arc<Permissions>,
    /// The guarded files that the call was allowed to touch.
    pub(super) approved: Arc<Vec<FileRule>>,
}

#[async_trait]
impl FileHost for Reader {
    async fn read_file(&self, cwd: &Path, path: &str, most: usize) -> Result<Vec<u8>> {
        // `-` alone would be its input.
        let named = if path.starts_with('-') {
            format!("./{path}")
        } else {
            path.to_owned()
        };
        let unread = |error: &dyn std::fmt::Display| {
            Error::Process(format!("it could not be read: {error}"))
        };
        // The owner is not asked about this, so it is no program that the project or a command
        // put on `PATH`.
        let cat = program::find("cat", cwd).map_err(|error| unread(&error))?;
        let spec = SpawnSpec::new(cat.display().to_string(), cwd)
            .with_args(vec!["--".to_owned(), named.clone()])
            .with_env(self.confinement.env.clone())
            .with_stdin(Stdin::Null)
            .with_files(file_access(&self.permissions.policy(), &self.approved))
            .with_errors_apart(true)
            .with_offline(true);
        self.confinement.executor.prepare().await;
        let child = self
            .confinement
            .executor
            .spawn(spec)
            .map_err(|error| unread(&error))?;
        let mut child = Supervisor::start(child, self.confinement.guard_dir.as_deref())
            .await
            .map_err(|_| unread(&"its process could not be recorded"))?;
        let errors = child.errors();
        let errors = async {
            match errors {
                Some(errors) => up_to(errors, MOST_SAID).await.unwrap_or_default(),
                None => Vec::new(),
            }
        };
        // One more than is allowed tells a file that is too large from one that just fits.
        let output = up_to(child.output(), most + 1);
        tokio::pin!(errors, output);
        let mut said = None;
        // A reader of a file that is too large waits to write the rest, and says nothing.
        let bytes = loop {
            tokio::select! {
                bytes = &mut output => break bytes,
                text = &mut errors, if said.is_none() => said = Some(text),
            }
        };
        let bytes = bytes.map_err(|error| unread(&error))?;
        if bytes.len() > most {
            // Dropping the child stops it.
            return Err(Error::Invalid(format!(
                "it is over {} MiB",
                most / (1024 * 1024)
            )));
        }
        let said = match said {
            Some(said) => said,
            None => errors.await,
        };
        let status = child.wait().await.map_err(|error| unread(&error))?;
        child.disarm();
        if status.success() {
            return Ok(bytes);
        }
        Err(unread(&reason(&String::from_utf8_lossy(&said), &named)))
    }
}

/// Read to the end, or until there are `most` bytes.
async fn up_to(from: Box<dyn AsyncRead + Send + Unpin>, most: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(most as u64).read_to_end(&mut bytes).await?;
    Ok(bytes)
}

/// Why `cat` could not read `path`, without its own name and the path in front.
fn reason(said: &str, path: &str) -> String {
    let line = said.lines().rfind(|line| !line.trim().is_empty());
    let Some(line) = line else {
        return "the reader said nothing about why".to_owned();
    };
    let line = line.trim();
    let after = line.split_once(path).map(|(_, after)| after);
    let after = after.map(|after| after.trim_start_matches(['\'', '"', ':', ' ']));
    after
        .filter(|after| !after.is_empty())
        .unwrap_or(line)
        .to_owned()
}

#[cfg(test)]
mod tests;
