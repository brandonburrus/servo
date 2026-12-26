//! The hooks: when a checkpoint is taken, what labels it, and how the model is
//! told after an undo.
//!
//! The model has one tool, `bash`, so there is no edit call to watch: what a call
//! changed is found by snapshotting the checkout after it. A session that no
//! frontend drives (a child, which the call that started it already covers) takes
//! none.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use servo_agent_sdk::{
    BashArgs, FaultPolicy, RegisteredHook, Result, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput, TurnEndAnswer, TurnEndHook, TurnEndInput, TurnStartAnswer,
    TurnStartHook, TurnStartInput, UndoCheck, UserMessageAnswer, UserMessageHook, UserMessageInput,
    UserMessagePatch,
};
use tokio::sync::watch;

use crate::git::Refusal;
use crate::settings::Settings;
use crate::shadow::{Kind, PRUNE_DUE, Shadow};
use crate::summary::Notes;

/// The label of a row made of changes nobody checkpointed.
pub(crate) const OUTSIDE_LABEL: &str = "Changes since the last checkpoint";

/// The longest a prompt or a call's label is kept: it is one line of a picker.
pub(crate) const LABEL_CHARS: usize = 60;

/// The checkout a session's snapshots are of: the nearest ancestor of its working
/// directory that holds a `.git` entry, or the directory itself when none does.
///
/// That is the host's own rule for a project root, applied to the session's own
/// directory and not read from the build's registration. The frontend's `/undo`
/// is registered by a build made for the directory the process started in, which
/// is not the session's after a `/worktree new` or a `/resume` of a session from
/// another project: its root would restore files into the wrong checkout.
pub(crate) fn checkout_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

/// What the hooks need from registration.
#[derive(Debug)]
pub(crate) struct Shared {
    settings: Settings,
}

impl Shared {
    pub(crate) fn new(settings: Settings) -> Self {
        Self { settings }
    }
}

/// Whether this session's shadow repository is open, and if not, why not.
#[derive(Clone, Default)]
enum Slot {
    #[default]
    Unopened,
    /// Not a checkout, or git would not run: said once, then left alone.
    Off,
    /// Open, with the settings it was opened by: a reload that changes them
    /// reopens it, because the old ones are what it would keep using.
    On(Arc<Shadow>, Settings),
}

/// What the hooks of one session keep between calls.
#[derive(Default)]
struct State {
    shadow: Slot,
    /// The first line of the message that opened this turn.
    prompt: Option<String>,
    /// The owner has spoken since the last call ran.
    spoke: bool,
    /// Whether that message came from somewhere else, and not from the person.
    outside: bool,
    /// Whether a turn runs. The message that opens one comes before its start, and a
    /// message steered into it comes after.
    running: bool,
    /// The label each call in flight is to be recorded under, by call id.
    calls: BTreeMap<String, String>,
    /// The snapshot before the latest call was taken, so the shadow holds how things
    /// stood then.
    current: bool,
    /// Keeping the files as they are at an end of the turn. Its first command waits for
    /// the start to be kept, and its first request does not.
    keeping: Option<tokio::task::JoinHandle<()>>,
    /// Whether a failure has been reported: one warning a session is enough.
    reported: bool,
}

/// Run blocking work off the turn's thread. `None` when the work panicked, which a
/// hook treats as the work not having happened.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// Make the directory a plugin keeps a session's state in, readable by its owner
/// alone, with the parents it needs.
pub(crate) fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// `text`'s first line with anything on it, cut to one picker row.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(LABEL_CHARS).collect())
}

/// What a call is called in the picker: what the model said it was for.
///
/// Never the command. A hook sees the arguments as they will run, with any
/// credential in them, and only the host's own copy is scrubbed afterwards; a
/// label is kept in the restore point for as long as the session is. The
/// description is scrubbed the way the host scrubs it before it is kept, and
/// before it is cut to a row, so a secret split by the cut is not left half
/// showing.
fn label_of(args: &BashArgs, ctx: &SessionCtx) -> String {
    first_line(&ctx.redact(&args.description)).unwrap_or_else(|| "bash call".to_owned())
}

impl Shared {
    /// This session's shadow repository, opened on first use.
    ///
    /// `None` when there is nothing to snapshot into: a session no frontend
    /// drives, a directory that is not a git checkout (one warning, once), or
    /// a git that would not run (the same).
    async fn shadow(&self, ctx: &SessionCtx) -> Option<Arc<Shadow>> {
        self.open(ctx, true).await
    }

    /// [`shadow`](Self::shadow), which says why there is none only when it is `asked` for.
    /// A turn that runs no command has nothing to undo, so it leaves saying that to the
    /// first one that does.
    async fn open(&self, ctx: &SessionCtx, asked: bool) -> Option<Arc<Shadow>> {
        // A child session has no handle on itself. The call that started it is a
        // call of its parent's, and the snapshot after that call holds whatever
        // the child changed.
        ctx.session()?;
        match ctx.with_state(|state: &mut State| state.shadow.clone()) {
            Slot::On(shadow, opened) if opened == self.settings => return Some(shadow),
            Slot::Off => return None,
            // Not open yet, or open by settings a reload has since changed.
            Slot::On(..) | Slot::Unopened => {}
        }
        let dir = ctx.plugin_dir()?;
        let root = checkout_root(ctx.cwd());
        let settings = self.settings.clone();
        let opened = {
            let (dir, root) = (dir.clone(), root.clone());
            blocking(move || -> std::result::Result<Option<Shadow>, Refusal> {
                make_private_dir(&dir).map_err(|error| {
                    Refusal::new(format!("could not make {}: {error}", dir.display()))
                })?;
                Shadow::open(&dir, &root, Some(&settings))
            })
            .await
        };
        let (slot, found) = match opened {
            Some(Ok(Some(shadow))) => {
                let shadow = Arc::new(shadow);
                (
                    Slot::On(shadow.clone(), self.settings.clone()),
                    Some(shadow),
                )
            }
            _ if !asked => return None,
            Some(Ok(None)) => {
                ctx.warn(
                    &format!(
                        "checkpoints are off: {} is not a git checkout",
                        root.display()
                    ),
                    "open the session inside a git checkout, or disable the checkpoints plugin",
                );
                (Slot::Off, None)
            }
            Some(Err(refusal)) => {
                ctx.warn(
                    &format!("checkpoints are off: {refusal}"),
                    "fix the shadow repository problem named above, then reload the session",
                );
                (Slot::Off, None)
            }
            None => (Slot::Off, None),
        };
        ctx.with_state(|state: &mut State| state.shadow = slot);
        found
    }

    /// Run one piece of git work on the shadow and say, once, if it failed.
    async fn work<T: Send + 'static>(
        &self,
        ctx: &SessionCtx,
        shadow: Arc<Shadow>,
        what: &str,
        job: impl FnOnce(&Shadow) -> std::result::Result<T, Refusal> + Send + 'static,
    ) -> Option<T> {
        match blocking(move || job(&shadow)).await? {
            Ok(done) => Some(done),
            Err(refusal) => {
                let first = ctx
                    .with_state(|state: &mut State| !std::mem::replace(&mut state.reported, true));
                if first {
                    ctx.warn(
                        &format!(
                            "checkpoints: {what} failed: {refusal}. Later failures are not reported."
                        ),
                        "check the shadow repository state, then retry the action; run /undo \
                         to list what was kept",
                    );
                }
                None
            }
        }
    }
}

/// Whether what a call is about to change could be taken back with `/undo`.
pub(crate) struct Undoable;

#[async_trait]
impl UndoCheck for Undoable {
    async fn can_undo(&self, paths: &[PathBuf], ctx: &SessionCtx) -> bool {
        let shadow = ctx.with_state(|state: &mut State| match &state.shadow {
            Slot::On(shadow, _) if state.current => Some(Arc::clone(shadow)),
            _ => None,
        });
        let Some(shadow) = shadow else {
            return false;
        };
        let paths = paths.to_vec();
        matches!(blocking(move || shadow.holds(&paths)).await, Some(Ok(true)))
    }
}

/// The hooks one plugin registers, in the order it registers them.
pub(crate) fn all(shared: &Arc<Shared>) -> Vec<RegisteredHook> {
    vec![
        RegisteredHook::turn_start(crate::ID, Arc::new(Reset(shared.clone()))),
        RegisteredHook::turn_end(crate::ID, Arc::new(TurnEnd(shared.clone()))),
        RegisteredHook::user_message(crate::ID, Arc::new(Prompt)),
        RegisteredHook::tool_before(crate::ID, Arc::new(Before(shared.clone()))),
        RegisteredHook::tool_after(crate::ID, Arc::new(After(shared.clone()))),
        RegisteredHook::session_end(crate::ID, Arc::new(End(shared.clone()))),
    ]
}

/// The sessions, by the plugin's directory in each, whose last turn is over and its end
/// not kept yet. Whoever reads or moves the files of that turn waits for it.
static ENDING: LazyLock<watch::Sender<HashSet<PathBuf>>> = LazyLock::new(watch::Sender::default);

/// One entry of [`ENDING`], which goes however the work ends.
struct Ending(PathBuf);

impl Ending {
    fn of(dir: PathBuf) -> Self {
        ENDING.send_modify(|ending| {
            ending.insert(dir.clone());
        });
        Self(dir)
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        ENDING.send_modify(|ending| {
            ending.remove(&self.0);
        });
    }
}

/// Wait until the end of the last turn is kept, for the session whose plugin directory is
/// `dir`.
pub(crate) async fn ended(dir: &Path) {
    let _ = ENDING
        .subscribe()
        .wait_for(|ending| !ending.contains(dir))
        .await;
}

/// Wait until the files are kept as they were when the turn started. A command would
/// change them under it.
pub(crate) async fn started(ctx: &SessionCtx) {
    let keeping = ctx.with_state(|state: &mut State| state.keeping.take());
    if let Some(keeping) = keeping {
        let _ = keeping.await;
    }
}

/// Do `work` once what is being kept already is, without holding up the turn.
fn keep(ctx: &SessionCtx, work: impl Future<Output = ()> + Send + 'static) {
    ctx.with_state(|state: &mut State| {
        let before = state.keeping.take();
        state.keeping = Some(tokio::spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            work.await;
        }));
    });
}

/// A new turn forgets the last one's calls, and keeps the files as they are.
struct Reset(Arc<Shared>);

#[async_trait]
impl TurnStartHook for Reset {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        let prompt = ctx.with_state(|state: &mut State| {
            state.running = true;
            state.calls.clear();
            state.prompt.clone().filter(|_| !state.outside)
        });
        if !checkout_root(ctx.cwd()).join(".git").exists() {
            return Ok(TurnStartAnswer::Continue);
        }
        // The first one reads every file of the checkout, so the model is asked meanwhile.
        if let Some(shadow) = self.0.open(ctx, false).await {
            let (shared, own) = (Arc::clone(&self.0), ctx.clone());
            keep(ctx, async move {
                shared
                    .work(
                        &own,
                        shadow,
                        "recording the start of a turn",
                        move |shadow| shadow.turn_started(prompt.as_deref()),
                    )
                    .await;
            });
        }
        Ok(TurnStartAnswer::Continue)
    }
}

/// Keep the files as the turn left them.
struct TurnEnd(Arc<Shared>);

#[async_trait]
impl TurnEndHook for TurnEnd {
    async fn call(&self, _input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        // One that was stopped before it started has no start to compare its end with.
        let shadow = ctx.with_state(|state: &mut State| {
            state.prompt = None;
            match (std::mem::take(&mut state.running), &state.shadow) {
                (true, Slot::On(shadow, _)) => Some(Arc::clone(shadow)),
                _ => None,
            }
        });
        // The session is not idle before this returns, and a person who undoes the turn
        // the moment it ends would be told that it still runs.
        if let (Some(shadow), Some(dir)) = (shadow, ctx.plugin_dir()) {
            let ending = Ending::of(dir);
            let (shared, own) = (Arc::clone(&self.0), ctx.clone());
            keep(ctx, async move {
                shared
                    .work(&own, shadow, "recording the end of a turn", |shadow| {
                        shadow.turn_ended()
                    })
                    .await;
                drop(ending);
            });
        }
        Ok(TurnEndAnswer::Continue)
    }
}

/// Remember what the turn was asked, and deliver what an undo left for the model.
///
/// It runs after the secrets plugin's redaction, so the line a row keeps is the
/// redacted one.
struct Prompt;

#[async_trait]
impl UserMessageHook for Prompt {
    fn phase(&self) -> servo_agent_sdk::HookPhase {
        servo_agent_sdk::HookPhase::Last
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        let mut text = input.input;
        ctx.with_state(|state: &mut State| {
            state.spoke = true;
            // Only the message that opened the turn: a line steered in after it is
            // not what the turn was asked.
            if state.running {
                return;
            }
            state.outside = input.from.is_some();
            state.prompt = match &input.from {
                Some(from) => first_line(&format!("from {from}: {}", text.trim_start())),
                None => first_line(&text),
            };
        });
        // Text from somewhere else is shown to the model as nobody's here, so a note in it
        // would not be believed: it waits for the owner's next message.
        if input.from.is_none()
            && ctx.session().is_some()
            && let Some(dir) = ctx.plugin_dir()
            && let Some(note) = Notes::shared().take(&dir)
        {
            // Appended, never prepended: a surface that recognises a message by how
            // it begins, as the terminal does a skill's, still does. One that
            // recognises it by how it ends shows the note too, which is what the
            // model was told.
            text.push_str("\n\n");
            text.push_str(&note);
            return Ok(UserMessageAnswer::Continue {
                patch: Some(UserMessagePatch::new(text)),
            });
        }
        Ok(UserMessageAnswer::unchanged())
    }
}

/// Look for changes made since the last call, before each call runs: a person's
/// edit, a background job, or a call that was interrupted before it could be
/// recorded. They get a restore point of their own, so undoing the call after
/// them does not take them with it.
struct Before(Arc<Shared>);

#[async_trait]
impl ToolBeforeHook for Before {
    // After every plugin that may rewrite the call, so the label is the command
    // that runs.
    fn phase(&self) -> servo_agent_sdk::HookPhase {
        servo_agent_sdk::HookPhase::Last
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        let call = input.call;
        let label = label_of(&call.args, ctx);
        let id = call.call_id.as_str().to_owned();
        ctx.with_state(|state: &mut State| {
            state.current = false;
            state.calls.insert(id, label);
        });
        started(ctx).await;
        if let Some(shadow) = self.0.shadow(ctx).await {
            let (prompt, spoke) = ctx.with_state(|state: &mut State| {
                (state.prompt.clone(), std::mem::take(&mut state.spoke))
            });
            // The first snapshot of a session is its baseline, and a later one is a
            // row only when something moved the tree since the last call.
            let done = self
                .0
                .work(
                    ctx,
                    shadow,
                    "looking for changes since the last call",
                    move |shadow| {
                        shadow.snapshot(Kind::Outside, OUTSIDE_LABEL, None, prompt.as_deref())?;
                        // After it, so what the owner had changed themselves is not
                        // part of what taking the run back would undo.
                        if spoke {
                            shadow.mark_message()?;
                        }
                        Ok(())
                    },
                )
                .await;
            ctx.with_state(|state: &mut State| {
                state.current = done.is_some();
                state.spoke |= done.is_none() && spoke;
            });
        }
        Ok(ToolBeforeAnswer::unchanged())
    }
}

/// Record what the call changed.
struct After(Arc<Shared>);

#[async_trait]
impl ToolAfterHook for After {
    fn phase(&self) -> servo_agent_sdk::HookPhase {
        servo_agent_sdk::HookPhase::Last
    }

    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let output = input.output;
        let id = output.call_id.as_str().to_owned();
        let (label, prompt) =
            ctx.with_state(|state: &mut State| (state.calls.remove(&id), state.prompt.clone()));
        let label = label.unwrap_or_else(|| "bash call".to_owned());
        if let Some(shadow) = self.0.shadow(ctx).await {
            self.0
                .work(ctx, shadow, "recording a call's changes", move |shadow| {
                    shadow.snapshot(Kind::Call, &label, Some(&id), prompt.as_deref())
                })
                .await;
        }
        Ok(ToolAfterAnswer::unchanged())
    }
}

/// Reclaim what dropped rows alone held, once the session is over.
///
/// Pruning is a walk of the shadow's objects, so it waits for the end of the session
/// rather than slowing a turn. A session that was killed leaves its marker, and the
/// next end of that session finishes the job.
struct End(Arc<Shared>);

#[async_trait]
impl SessionEndHook for End {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        if ctx.session().is_none() {
            return Ok(SessionEndAnswer::Continue);
        }
        started(ctx).await;
        let Some(dir) = ctx.plugin_dir() else {
            return Ok(SessionEndAnswer::Continue);
        };
        if !dir.join(PRUNE_DUE).is_file() {
            return Ok(SessionEndAnswer::Continue);
        }
        if let Some(shadow) = self.0.shadow(ctx).await {
            self.0
                .work(ctx, shadow, "pruning dropped checkpoints", |shadow| {
                    shadow.prune_if_due()
                })
                .await;
        }
        Ok(SessionEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
