//! Running a command of a plugin to its end, where the session's commands run.
//!
//! A plugin that starts a process with [`SessionCtx::spawn`] has to read what it prints, end
//! it after a while, and stop what it left running. This does all three.

use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::{Either, FusedFuture as _};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use crate::{ExecChild, ExitStatus, ProcessSignal, Result, SessionCtx, Signal, SpawnSpec};

/// How long what a command printed is still read once it ended. A process that it left
/// running can hold the pipe open for good.
const DRAIN: Duration = Duration::from_secs(1);

/// Which part is kept of what a command prints, when that is more than is asked for. The
/// rest is read and dropped, so that the command never waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Keep {
    Start,
    End,
}

/// What a command may take, and what is kept of what it prints.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct RunLimits {
    pub time: Duration,
    /// In bytes.
    pub output: usize,
    pub keep: Keep,
}

impl RunLimits {
    /// `time`, and the first `output` bytes.
    #[must_use]
    pub fn new(time: Duration, output: usize) -> Self {
        Self {
            time,
            output,
            keep: Keep::Start,
        }
    }

    #[must_use]
    pub fn with_keep(mut self, keep: Keep) -> Self {
        self.keep = keep;
        self
    }
}

/// What a command that was run to its end left.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Finished {
    /// How it ended, or `None` when its time was up and it was stopped.
    pub status: Option<ExitStatus>,
    /// Its standard output, with its standard error unless the
    /// [spec](SpawnSpec::with_errors_apart) keeps them apart. Those are dropped then.
    pub output: Vec<u8>,
    /// Whether it printed more than was kept.
    pub cut: bool,
}

impl Finished {
    /// Whether it ended by itself and well.
    #[must_use]
    pub fn success(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }
}

impl SessionCtx {
    /// Start a process as [`spawn`](Self::spawn) does, and wait for its end or that of its
    /// time.
    ///
    /// Everything it started is stopped with it, also when the returned future is dropped.
    ///
    /// # Errors
    ///
    /// Those of [`spawn`](Self::spawn), and a process that could not be read or waited for.
    pub async fn run_to_end(&self, spec: SpawnSpec, limits: RunLimits) -> Result<Finished> {
        finish(self.spawn(spec).await?, limits).await
    }
}

/// Stops a command with everything it left running.
struct Group(Option<Arc<dyn ProcessSignal>>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = &self.0 {
            let _ = group.signal_group(Signal::Kill);
        }
    }
}

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    cut: bool,
}

impl Kept {
    fn add(&mut self, piece: &[u8], limits: RunLimits) {
        match limits.keep {
            Keep::Start => {
                let room = limits.output.saturating_sub(self.bytes.len());
                self.bytes
                    .extend_from_slice(&piece[..piece.len().min(room)]);
                self.cut |= piece.len() > room;
            }
            Keep::End => {
                self.bytes.extend_from_slice(piece);
                if self.bytes.len() > limits.output.saturating_mul(4).max(64 * 1024) {
                    self.shorten(limits.output);
                }
            }
        }
    }

    fn shorten(&mut self, output: usize) {
        let over = self.bytes.len().saturating_sub(output);
        self.bytes.drain(..over);
        self.cut |= over > 0;
    }
}

async fn finish(mut child: Box<dyn ExecChild>, limits: RunLimits) -> Result<Finished> {
    let group = Group(child.signal_handle());
    let mut kept = Kept::default();
    let mut output = child.output();
    let mut errors = child.errors();
    let status = {
        let read = async {
            let output = async {
                let mut piece = [0; 8 * 1024];
                // A pipe that cannot be read has no more to give.
                while let Ok(read @ 1..) = output.read(&mut piece).await {
                    kept.add(&piece[..read], limits);
                }
            };
            futures::future::join(output, drop_all(errors.as_mut())).await
        };
        let mut read = std::pin::pin!(read.fuse());
        let ended = tokio::time::timeout(limits.time, async {
            let first = futures::future::select(child.wait(), &mut read).await;
            match first {
                Either::Left((status, _)) => status,
                Either::Right((_, waiting)) => waiting.await,
            }
        })
        .await;
        drop(group);
        if ended.is_err() {
            let _ = child.signal_group(Signal::Kill);
            let _ = child.wait().await;
        }
        if !read.is_terminated() {
            let _ = tokio::time::timeout(DRAIN, read).await;
        }
        ended.ok().transpose()?
    };
    if limits.keep == Keep::End {
        kept.shorten(limits.output);
    }
    Ok(Finished {
        status,
        output: kept.bytes,
        cut: kept.cut,
    })
}

async fn drop_all(from: Option<&mut Box<dyn AsyncRead + Send + Unpin>>) {
    if let Some(from) = from {
        let _ = tokio::io::copy(from, &mut tokio::io::sink()).await;
    }
}

#[cfg(all(test, feature = "process"))]
mod tests;
