//! The hooks: when a checkpoint is taken, what labels it, and how the model is
//! told after an undo.
//!
//! The model has one tool, `bash`, so there is no edit call to watch: what a call
//! changed is found by snapshotting the checkout after it. A session that no
//! frontend drives (a child, which the call that started it already covers) takes
//! none.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    BashArgs, FaultPolicy, RegisteredHook, Result, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, StorageRoom, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput, TurnStartAnswer, TurnStartHook, TurnStartInput,
    UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch, readable_size,
};

use crate::git::Refusal;
use crate::settings::Settings;
use crate::shadow::{Kind, PRUNE_DUE, Shadow, Taken};
use crate::summary::{Notes, list};

/// The label of a row made of changes nobody checkpointed.
pub(crate) const OUTSIDE_LABEL: &str = "Changes since the last checkpoint";

/// The longest a prompt or a call's label is kept: it is one line of a picker.
const LABEL_CHARS: usize = 60;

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
    /// The label each call in flight is to be recorded under, by call id.
    calls: BTreeMap<String, String>,
    /// Whether a failure has been reported: one warning a session is enough.
    reported: bool,
    /// The first restore point made since the last message, which no limit takes.
    turn_from: Option<u64>,
    /// Whether the last call was not recorded, because there was no room.
    stopped: bool,
    /// Whether it was said that there is none.
    said_stopped: bool,
    /// Whether it was said that a file is too large.
    said_too_large: bool,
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

    /// The shadow repository, when this session may store another snapshot in it. The
    /// oldest restore points go when that is what it takes.
    async fn room(&self, ctx: &SessionCtx) -> Option<Arc<Shadow>> {
        ctx.session()?;
        let ask = |ctx: SessionCtx| blocking(move || ctx.storage());
        let mut room = ask(ctx.clone()).await?;
        let shadow = match room {
            StorageRoom::Stop(_) => None,
            _ => Some(self.shadow(ctx).await?),
        };
        let mut dropped = true;
        while let (StorageRoom::Trim(bytes), Some(shadow)) = (&room, &shadow) {
            if !dropped {
                // The host has something else to go once there is nothing here, or says stop.
                room = StorageRoom::Stop("there is no more room for them".to_owned());
                break;
            }
            let (bytes, keep_from) = (*bytes, ctx.with_state(|state: &mut State| state.turn_from));
            let freed = self
                .work(ctx, shadow.clone(), "dropping the oldest", move |shadow| {
                    shadow.drop_oldest(bytes, keep_from)
                })
                .await;
            dropped = freed.is_some_and(|freed| freed > 0);
            room = ask(ctx.clone()).await?;
        }
        let StorageRoom::Stop(why) = room else {
            return shadow;
        };
        let first = ctx.with_state(|state: &mut State| {
            state.stopped = true;
            !std::mem::replace(&mut state.said_stopped, true)
        });
        if first {
            ctx.warn(
                &format!(
                    "checkpoints have stopped, because {why}. /undo does not cover changes \
                     made until there is room again"
                ),
                "run servo storage to see what takes the space",
            );
        }
        None
    }

    /// Take one snapshot, when there is room for it, and remember what it means for the
    /// next.
    async fn snapshot(
        &self,
        ctx: &SessionCtx,
        what: &str,
        take: impl FnOnce(&Shadow, bool) -> std::result::Result<Taken, Refusal> + Send + 'static,
    ) {
        let Some(shadow) = self.room(ctx).await else {
            return;
        };
        let missed = ctx.with_state(|state: &mut State| std::mem::take(&mut state.stopped));
        let taken = self
            .work(ctx, shadow, what, move |shadow| take(shadow, missed))
            .await;
        let Some(Taken { row, too_large }) = taken else {
            return;
        };
        let say = ctx.with_state(|state: &mut State| {
            if let Some(row) = row {
                state.turn_from.get_or_insert(row.seq);
            }
            !too_large.is_empty() && !std::mem::replace(&mut state.said_too_large, true)
        });
        if say {
            let limit = readable_size(self.settings.max_file_size);
            ctx.warn(
                &format!(
                    "checkpoints leave out files larger than {limit}, so /undo does not cover \
                     them: {}",
                    list(&too_large)
                ),
                "raise checkpoints.max_file_size to have them covered",
            );
        }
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

/// The hooks one plugin registers, in the order it registers them.
pub(crate) fn all(shared: &Arc<Shared>) -> Vec<RegisteredHook> {
    vec![
        RegisteredHook::turn_start(crate::ID, Arc::new(Reset)),
        RegisteredHook::user_message(crate::ID, Arc::new(Prompt)),
        RegisteredHook::tool_before(crate::ID, Arc::new(Before(shared.clone()))),
        RegisteredHook::tool_after(crate::ID, Arc::new(After(shared.clone()))),
        RegisteredHook::session_end(crate::ID, Arc::new(End(shared.clone()))),
    ]
}

/// A new turn forgets the last one's prompt and calls.
struct Reset;

#[async_trait]
impl TurnStartHook for Reset {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        ctx.with_state(|state: &mut State| {
            state.prompt = None;
            state.calls.clear();
            state.turn_from = None;
        });
        Ok(TurnStartAnswer::Continue)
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
            // Only the message that opened the turn: a line steered in after it is
            // not what the turn was asked.
            if state.prompt.is_none() {
                state.prompt = match &input.from {
                    Some(from) => first_line(&format!("from {from}: {}", text.trim_start())),
                    None => first_line(&text),
                };
            }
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
        ctx.with_state(|state: &mut State| state.calls.insert(id, label));
        let prompt = ctx.with_state(|state: &mut State| state.prompt.clone());
        // The first snapshot of a session is its baseline, and a later one is a
        // row only when something moved the tree since the last call.
        self.0
            .snapshot(
                ctx,
                "looking for changes since the last call",
                move |shadow, _| shadow.take(Kind::Outside, OUTSIDE_LABEL, None, prompt.as_deref()),
            )
            .await;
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
        self.0
            .snapshot(ctx, "recording a call's changes", move |shadow, missed| {
                // Without the snapshot before the call, not all of it is the call's.
                match missed {
                    true => shadow.take(Kind::Outside, OUTSIDE_LABEL, None, prompt.as_deref()),
                    false => shadow.take(Kind::Call, &label, Some(&id), prompt.as_deref()),
                }
            })
            .await;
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
