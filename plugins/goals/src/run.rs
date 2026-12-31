//! Commands that Servo itself runs, where the session's commands run.

use std::time::Duration;

use servo_agent_sdk::{Error, ExitStatus, SessionCtx, Signal, SpawnSpec};
use tokio::io::AsyncReadExt as _;

use crate::words::tail;

/// How long the owner's check may take.
const CHECK: Duration = Duration::from_secs(20 * 60);
/// How long git may take to say what changed.
const GIT: Duration = Duration::from_secs(20);
/// The most bytes that are read of the end of what one prints.
const OUTPUT: usize = 4_000;

pub(crate) struct Ended {
    pub(crate) how: ExitStatus,
    /// The end of what it printed.
    pub(crate) output: String,
}

/// What of a command's printing is kept.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// Standard output and standard error, in the order they were written.
    All,
    /// Standard output alone, for an answer that is read.
    Answer,
}

/// Run `line` in the shell, in the session's folder and its sandbox.
async fn run(ctx: &SessionCtx, line: &str, within: Duration, keep: Keep) -> Result<Ended, String> {
    let spec = SpawnSpec::new("bash", ctx.cwd())
        .with_args(vec!["-c".to_owned(), line.to_owned()])
        .with_errors_apart(keep == Keep::Answer);
    let mut child = ctx.spawn(spec).await.map_err(|error| error.to_string())?;
    // It also ends when nobody waits for it any more.
    let group = Group(child.signal_handle());
    let mut printed = Vec::new();
    let mut output = child.output();
    let errors = child.errors();
    let ended = tokio::time::timeout(within, async {
        // Read along with the output, so that the command never waits for room to write them.
        let dropped = async {
            if let Some(mut errors) = errors {
                // They are not part of the answer, and neither is a failure to read them.
                let _ = tokio::io::copy(&mut errors, &mut tokio::io::sink()).await;
            }
        };
        let kept = async {
            let mut piece = [0; 8 * 1024];
            loop {
                let read = output
                    .read(&mut piece)
                    .await
                    .map_err(|error| Error::Other(error.to_string()))?;
                if read == 0 {
                    return Ok::<_, Error>(());
                }
                printed.extend_from_slice(&piece[..read]);
                if printed.len() > 4 * OUTPUT {
                    printed.drain(..printed.len() - OUTPUT);
                }
            }
        };
        let (read, ()) = tokio::join!(kept, dropped);
        read?;
        child.wait().await
    })
    .await;
    drop(group);
    let printed = servo_agent_sdk::without_escapes(&String::from_utf8_lossy(&printed)).to_string();
    let output = ctx.redact(tail(printed.trim_end(), OUTPUT));
    match ended {
        Ok(Ok(how)) => Ok(Ended { how, output }),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!(
            "it was still running after {} minutes",
            within.as_secs() / 60
        )),
    }
}

/// Stops a command with everything it left running.
struct Group(Option<std::sync::Arc<dyn servo_agent_sdk::ProcessSignal>>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = &self.0 {
            let _ = group.signal_group(Signal::Kill);
        }
    }
}

/// Run the owner's check.
pub(crate) async fn check(ctx: &SessionCtx, line: &str) -> Result<Ended, String> {
    run(ctx, line, CHECK, Keep::All).await
}

/// The commit that is checked out, if this is a repository of git.
pub(crate) async fn head(ctx: &SessionCtx) -> Option<String> {
    let said = run(
        ctx,
        "git rev-parse --verify --quiet HEAD",
        GIT,
        Keep::Answer,
    )
    .await;
    let said = said.ok().filter(|ended| ended.how.success())?;
    let id = said.output.trim();
    let is_id = id.len() >= 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_id.then(|| id.to_owned())
}

/// The files that differ from `since`, as git lists them.
pub(crate) async fn changed(ctx: &SessionCtx, since: Option<&str>) -> Option<String> {
    let line = format!(
        "git diff --stat=160 {} -- && git status --short",
        since.unwrap_or("HEAD")
    );
    let said = run(ctx, &line, GIT, Keep::Answer).await.ok()?;
    said.how.success().then_some(said.output)
}

#[cfg(test)]
mod tests;
