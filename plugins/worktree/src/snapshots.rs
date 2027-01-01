//! Recording the files each turn of a session leaves, so that a fork can start there.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    FaultPolicy, FileAccess, FileRule, PathGlob, PermissionAccess, PermissionVerdict, Result,
    RunLimits, SessionCtx, SpawnSpec, StorageRoom, ToolAfterAnswer, ToolAfterHook, ToolAfterInput,
    ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput, TurnEndAnswer, TurnEndHook, TurnEndInput,
    TurnStartAnswer, TurnStartHook, TurnStartInput,
};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::git::{Refusal, turns};

/// How long recording one turn may take. Its files are not known after that.
const LONGEST: Duration = Duration::from_secs(10);

/// The most that is read of what git prints.
const PRINTED: usize = 1024 * 1024;

/// Where git finds the owner's own configuration. What they ignore and filter everywhere is
/// said there, and the environment of a command may lack it.
const GIT_CONFIG: [&str; 4] = [
    "XDG_CONFIG_HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

/// The turn of a session that is being recorded.
#[derive(Default)]
struct Recording(Option<watch::Receiver<()>>);

/// Wait until the files of the last turn are recorded.
pub(crate) async fn recorded(ctx: &SessionCtx) {
    // Each waiter has its own end of the channel, so one that is cancelled takes
    // nothing from the next.
    let recording = ctx.with_state(|recording: &mut Recording| recording.0.clone());
    if let Some(mut recording) = recording {
        // Nothing is sent: it closes when the recording has ended, however it ended.
        while recording.changed().await.is_ok() {}
    }
}

/// Records the files as a turn leaves them.
pub(crate) struct TurnEnd {
    /// How many turns it keeps the files of.
    pub(crate) most: usize,
}

#[async_trait]
impl TurnEndHook for TurnEnd {
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        // Only a session that a person started can be forked.
        if ctx.info().depth > 0 {
            return Ok(TurnEndAnswer::Continue);
        }
        let Some(dir) = ctx.plugin_dir() else {
            return Ok(TurnEndAnswer::Continue);
        };
        recorded(ctx).await;
        let (own, most) = (ctx.clone(), self.most);
        let turn = input.turn.to_string();
        // The session is not idle before this returns.
        let (done, recording) = watch::channel(());
        tokio::spawn(async move {
            let _done = done;
            let ctx = own.clone();
            let runtime = Handle::current();
            let work = tokio::task::spawn_blocking(move || {
                if !turns::is_recorded(own.cwd()) {
                    return Ok(());
                }
                in_store(&own, &dir, &runtime, |session| {
                    turns::record(&dir, own.cwd(), &turn, most, session)?;
                    // With these files the session may be over its limit.
                    match own.storage() {
                        StorageRoom::Trim(bytes) => {
                            turns::make_room(&dir, own.cwd(), bytes, session)
                        }
                        _ => Ok(()),
                    }
                })
            });
            if let Ok(Err(refusal)) = work.await {
                let told = ctx.with_state(|told: &mut Told| std::mem::replace(&mut told.0, true));
                if !told {
                    ctx.warn(
                        &format!("the files of this turn were not recorded for a fork: {refusal}"),
                        "check the disk space and the permissions of the session's folder",
                    );
                }
            }
        });
        ctx.with_state(|state: &mut Recording| state.0 = Some(recording));
        Ok(TurnEndAnswer::Continue)
    }
}

/// Do `work` for the session of `ctx`, whose folder of this plugin is `dir`. It blocks.
fn in_store(
    ctx: &SessionCtx,
    dir: &Path,
    runtime: &Handle,
    work: impl FnOnce(turns::Session<'_>) -> std::result::Result<(), Refusal>,
) -> std::result::Result<(), Refusal> {
    let store = turns::store(dir)?;
    // Counted from the first command, so that waiting for another session's turn
    // to be recorded uses up none of it.
    let ends = OnceCell::new();
    let run = |line: &str| {
        let ends = *ends.get_or_init(|| Instant::now() + LONGEST);
        runtime.block_on(run(ctx, &store, line, ends))
    };
    work(turns::Session {
        sandbox: &run,
        confined: ctx.is_sandboxed(),
        room: &|| ctx.storage(),
    })
}

/// Let the files of the oldest turns go when the session is over its limit.
///
/// It runs right before the checkpoints plugin asks what it may store, since a session can
/// do without these files more easily than without what `/undo` goes back to.
async fn make_room(ctx: &SessionCtx) {
    let Some(dir) = ctx.plugin_dir() else {
        return;
    };
    let own = ctx.clone();
    let asked = dir.clone();
    let answer =
        tokio::task::spawn_blocking(move || turns::is_stored(&asked).then(|| own.storage()));
    let Ok(Some(StorageRoom::Trim(bytes))) = answer.await else {
        return;
    };
    recorded(ctx).await;
    let (own, runtime) = (ctx.clone(), Handle::current());
    // What could not go now is tried again at the next turn.
    let _ = tokio::task::spawn_blocking(move || {
        in_store(&own, &dir, &runtime, |session| {
            turns::make_room(&dir, own.cwd(), bytes, session)
        })
    })
    .await;
}

/// Whether the person was told that recording fails.
#[derive(Default)]
struct Told(bool);

/// Run `line` where the session's commands run, able to write to `store` besides, and give
/// what it printed, whether it worked or not.
async fn run(
    ctx: &SessionCtx,
    store: &Path,
    line: &str,
    ends: Instant,
) -> std::result::Result<String, String> {
    let mut env = vec![
        ("LC_ALL".to_owned(), "C".to_owned()),
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        // What a filter writes besides is not to fill the session's own.
        ("TMPDIR".to_owned(), store.to_string_lossy().into_owned()),
    ];
    env.extend(
        GIT_CONFIG
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?))),
    );
    let own = FileRule::new(
        PathGlob::literal(store),
        PermissionAccess::Write,
        PermissionVerdict::Allow,
    );
    let spec = SpawnSpec::new("bash", ctx.cwd())
        .with_args(vec!["-c".to_owned(), line.to_owned()])
        .with_env(env)
        .with_files(FileAccess::enforced(vec![own]))
        .with_own_state(Some(PathBuf::from(store)));
    let limits = RunLimits::new(ends.saturating_duration_since(Instant::now()), PRINTED);
    let ended = ctx.run_to_end(spec, limits).await;
    let ended = ended.map_err(|error| error.to_string())?;
    let printed = String::from_utf8_lossy(&ended.output).into_owned();
    match ended.status {
        None => Err(format!(
            "it took longer than {} seconds to record them",
            LONGEST.as_secs()
        )),
        Some(status) if status.success() && ended.cut => {
            Err("git printed more than is read".to_owned())
        }
        Some(status) if status.success() => Ok(printed),
        Some(_) => Err(printed),
    }
}

/// Keeps a command from changing the files while the last turn is being recorded.
pub(crate) struct Before;

#[async_trait]
impl ToolBeforeHook for Before {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        recorded(ctx).await;
        make_room(ctx).await;
        Ok(ToolBeforeAnswer::unchanged())
    }
}

/// Makes room for what is stored at the start of a turn.
pub(crate) struct TurnStart;

#[async_trait]
impl TurnStartHook for TurnStart {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        make_room(ctx).await;
        Ok(TurnStartAnswer::Continue)
    }
}

/// Makes room for what is stored after a command.
pub(crate) struct After;

#[async_trait]
impl ToolAfterHook for After {
    async fn call(&self, _input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        make_room(ctx).await;
        Ok(ToolAfterAnswer::unchanged())
    }
}

#[cfg(test)]
mod tests;
