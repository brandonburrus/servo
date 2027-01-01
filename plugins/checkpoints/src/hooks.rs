//! The hooks: when a checkpoint is taken, what labels it, and how the model is
//! told after an undo.
//!
//! The model has one tool, `bash`, so there is no edit call to watch: what a call
//! changed is found by snapshotting the checkout after it. A session that no
//! frontend drives (a child, which the call that started it already covers) takes
//! none.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    BashArgs, FaultPolicy, RegisteredHook, Result, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, StorageRoom, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput, TurnEndAnswer, TurnEndHook, TurnEndInput, TurnStartAnswer,
    TurnStartHook, TurnStartInput, UndoCheck, UserMessageAnswer, UserMessageHook, UserMessageInput,
    UserMessagePatch, readable_size,
};
use tokio::sync::watch;

use crate::git::Refusal;
use crate::settings::Settings;
use crate::shadow::{Kind, Shadow, Taken, compacting_is_due};
use crate::summary::{Notes, list};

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

/// What the shadow's newest state holds, seen from the calls.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Held {
    /// What the last call left. A difference since then is not a call's.
    #[default]
    LastCall,
    /// How things stood before the latest call, so what differs after it is that call's.
    BeforeCall,
    /// Less than that: a snapshot could not be taken, so what differs has more than one
    /// source.
    Missed,
}

/// What the hooks of one session keep between calls.
#[derive(Default)]
struct State {
    shadow: Slot,
    /// The first line of the message that opened this turn.
    prompt: Option<String>,
    /// Whether that message came from somewhere else, and not from the person.
    outside: bool,
    /// Whether a turn runs. The message that opens one comes before its start, and a
    /// message steered into it comes after.
    running: bool,
    /// How many messages the owner has sent, and how many of them the snapshot before a
    /// call has taken note of.
    messages: u64,
    noted: u64,
    /// The label each call in flight is to be recorded under, by call id.
    calls: BTreeMap<String, String>,
    /// Keeping the files as they are at an end of the turn, or after a call. The next
    /// command waits for it, and the next request does not.
    /// The sender goes when that is done, so whoever waits may stop waiting.
    keeping: Option<watch::Receiver<()>>,
    /// What the shadow's newest state holds.
    held: Held,
    /// Whether a failure has been reported: one warning a session is enough.
    reported: bool,
    /// Whether it was said that there is none.
    said_stopped: bool,
    /// Whether it was said that a file is too large.
    said_too_large: bool,
}

impl State {
    /// Whether the owner has spoken since the last call ran.
    fn spoke(&self) -> bool {
        self.messages > self.noted
    }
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

    /// Why nothing more may be stored in `shadow`, if that is so. The oldest restore points
    /// go when that is what it takes, but none made since the owner's latest message. When
    /// they `spoke` after the newest one, that is all of them.
    ///
    /// The host takes an answer to trim that is not followed for one that did not help, so
    /// whoever asks has to trim.
    async fn no_room(&self, ctx: &SessionCtx, shadow: &Arc<Shadow>, spoke: bool) -> Option<String> {
        let mut helped = true;
        loop {
            let asked = ctx.clone();
            let bytes = match blocking(move || asked.storage()).await {
                Some(StorageRoom::Trim(bytes)) if helped => bytes,
                // The host has something else to go once there is nothing here, or says stop.
                Some(StorageRoom::Trim(_)) => {
                    return Some("there is no more room for them".to_owned());
                }
                Some(StorageRoom::Stop(why)) => return Some(why),
                Some(_) => return None,
                None => return Some("the space that is left could not be measured".to_owned()),
            };
            let freed = self
                .work(ctx, shadow.clone(), "dropping the oldest", move |shadow| {
                    shadow.drop_oldest(bytes, spoke)
                })
                .await;
            helped = freed.is_some_and(|freed| freed > 0);
        }
    }

    /// Take one snapshot, when there is room for it, which then holds `held`. Whether it was
    /// taken. `take` is told whether an earlier one was missed.
    async fn snapshot(
        &self,
        ctx: &SessionCtx,
        what: &str,
        spoke: bool,
        held: Held,
        take: impl FnOnce(&Shadow, bool) -> std::result::Result<Taken, Refusal> + Send + 'static,
    ) -> bool {
        let Some(shadow) = self.shadow(ctx).await else {
            return false;
        };
        if let Some(why) = self.no_room(ctx, &shadow, spoke).await {
            self.say_stopped(ctx, &why);
            ctx.with_state(|state: &mut State| state.held = Held::Missed);
            return false;
        }
        let missed = ctx.with_state(|state: &mut State| state.held == Held::Missed);
        let taken = self
            .work(ctx, shadow, what, move |shadow| take(shadow, missed))
            .await;
        ctx.with_state(|state: &mut State| {
            state.held = if taken.is_some() { held } else { Held::Missed };
        });
        let Some(Taken { too_large, .. }) = taken else {
            return false;
        };
        self.say_too_large(ctx, &too_large);
        true
    }

    /// Keep the files as they are at one end of a turn, when the disk has room for it.
    /// `job` is told whether it has.
    async fn keep_turn(
        &self,
        ctx: &SessionCtx,
        shadow: Arc<Shadow>,
        what: &str,
        job: impl FnOnce(&Shadow, bool) -> std::result::Result<Vec<String>, Refusal> + Send + 'static,
    ) {
        let spoke = ctx.with_state(|state: &mut State| state.spoke());
        // A turn may run no command, so the first one that does says that there is none.
        let room = self.no_room(ctx, &shadow, spoke).await.is_none();
        let too_large = self
            .work(ctx, shadow, what, move |shadow| job(shadow, room))
            .await;
        self.say_too_large(ctx, &too_large.unwrap_or_default());
    }

    /// Say, once, that nothing is recorded.
    fn say_stopped(&self, ctx: &SessionCtx, why: &str) {
        let first =
            ctx.with_state(|state: &mut State| !std::mem::replace(&mut state.said_stopped, true));
        if first {
            ctx.warn(
                &format!(
                    "checkpoints have stopped, because {why}. /undo does not cover changes \
                     made until there is room again"
                ),
                "run servo storage to see what takes the space",
            );
        }
    }

    /// Say, once, that `files` are left out because of their size.
    fn say_too_large(&self, ctx: &SessionCtx, files: &[String]) {
        let said = |state: &mut State| std::mem::replace(&mut state.said_too_large, true);
        if files.is_empty() || ctx.with_state(said) {
            return;
        }
        let limit = readable_size(self.settings.max_file_size);
        ctx.warn(
            &format!(
                "checkpoints leave out files larger than {limit}, so /undo does not cover \
                 them: {}",
                list(files)
            ),
            "raise checkpoints.max_file_size to have them covered",
        );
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
            Slot::On(shadow, _) if state.held == Held::BeforeCall => Some(Arc::clone(shadow)),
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

/// The sessions, by the plugin's directory in each, where a call or the last turn is over and
/// how it left the files is not kept yet, with how many such ends there are. Whoever reads or
/// moves the files waits for it.
static ENDING: LazyLock<watch::Sender<HashMap<PathBuf, usize>>> =
    LazyLock::new(watch::Sender::default);

/// One entry of [`ENDING`], which goes however the work ends.
struct Ending(PathBuf);

impl Ending {
    fn of(dir: PathBuf) -> Self {
        ENDING.send_modify(|ending| {
            *ending.entry(dir.clone()).or_default() += 1;
        });
        Self(dir)
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        ENDING.send_modify(|ending| {
            if let Some(left) = ending.get_mut(&self.0) {
                *left -= 1;
                if *left == 0 {
                    ending.remove(&self.0);
                }
            }
        });
    }
}

/// Wait until the ends of the last call and the last turn are kept, for the session whose plugin directory is
/// `dir`.
pub(crate) async fn ended(dir: &Path) {
    let _ = ENDING
        .subscribe()
        .wait_for(|ending| !ending.contains_key(dir))
        .await;
}

/// Wait until the files are kept as they were when the turn started, or the last call ended.
/// A command would change them under it.
pub(crate) async fn started(ctx: &SessionCtx) {
    done(ctx.with_state(|state: &mut State| state.keeping.clone())).await;
}

/// Wait until the work that `keeping` stands for is done.
async fn done(keeping: Option<watch::Receiver<()>>) {
    if let Some(mut keeping) = keeping {
        while keeping.changed().await.is_ok() {}
    }
}

/// Do `work` once what is being kept already is, without holding up the turn. It is
/// finished also when the hook that began it is not.
fn keep(ctx: &SessionCtx, work: impl Future<Output = ()> + Send + 'static) {
    ctx.with_state(|state: &mut State| {
        let (doing, keeping) = watch::channel(());
        let before = state.keeping.replace(keeping);
        tokio::spawn(async move {
            done(before).await;
            work.await;
            drop(doing);
        });
    });
}

/// A new turn forgets the last one's calls, and keeps the files as they are.
struct Reset(Arc<Shared>);

#[async_trait]
impl TurnStartHook for Reset {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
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
                    .keep_turn(
                        &own,
                        shadow,
                        "recording the start of a turn",
                        move |shadow, room| match room {
                            true => shadow.turn_started(&input.turn, prompt.as_deref()),
                            false => shadow.turn_not_kept().map(|()| Vec::new()),
                        },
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
                    .keep_turn(
                        &own,
                        shadow,
                        "recording the end of a turn",
                        |shadow, room| match room {
                            true => shadow.turn_ended(),
                            false => Ok(Vec::new()),
                        },
                    )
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
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Last
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        let text = input.input;
        ctx.with_state(|state: &mut State| {
            state.messages += 1;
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
        // It waits for the owner's own next message: what the files are matters for what they
        // ask, and not for text from somewhere else.
        if input.from.is_none()
            && ctx.session().is_some()
            && let Some(dir) = ctx.plugin_dir()
            && let Some((note, count)) = Notes::shared().left(&dir)
        {
            let patch = UserMessagePatch::new(text)
                .with_note(Some(note))
                .when_told(move || Notes::shared().forget(&dir, count));
            return Ok(UserMessageAnswer::Continue { patch: Some(patch) });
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
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Last
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        let call = input.call;
        let label = label_of(&call.args, ctx);
        let id = call.call_id.as_str().to_owned();
        ctx.with_state(|state: &mut State| {
            if state.held == Held::BeforeCall {
                state.held = Held::LastCall;
            }
            state.calls.insert(id, label);
        });
        let (shared, own) = (Arc::clone(&self.0), ctx.clone());
        // The call waits for it. One that is stopped meanwhile leaves the snapshot to be
        // finished, and the next one waits for that.
        keep(ctx, async move {
            let (prompt, messages, spoke) = own.with_state(|state: &mut State| {
                (state.prompt.clone(), state.messages, state.spoke())
            });
            // The first snapshot of a session is its baseline, and a later one is a
            // row only when something moved the tree since the last call.
            let taken = shared
                .snapshot(
                    &own,
                    "looking for changes since the last call",
                    spoke,
                    Held::BeforeCall,
                    move |shadow, missed| {
                        // What was missed may be the run's own, so it is kept with the run.
                        if spoke && missed {
                            shadow.mark_message()?;
                        }
                        let taken =
                            shadow.take(Kind::Outside, OUTSIDE_LABEL, None, prompt.as_deref())?;
                        // After it, so what the owner had changed themselves is not
                        // part of what taking the run back would undo.
                        if spoke && !missed {
                            shadow.mark_message()?;
                        }
                        Ok(taken)
                    },
                )
                .await;
            if taken {
                own.with_state(|state: &mut State| state.noted = messages);
            }
        });
        started(ctx).await;
        Ok(ToolBeforeAnswer::unchanged())
    }
}

/// Record what the call changed.
struct After(Arc<Shared>);

#[async_trait]
impl ToolAfterHook for After {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Last
    }

    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let output = input.output;
        let id = output.call_id.as_str().to_owned();
        let (label, prompt, spoke, held) = ctx.with_state(|state: &mut State| {
            let label = state.calls.remove(&id);
            (label, state.prompt.clone(), state.spoke(), state.held)
        });
        let label = label.unwrap_or_else(|| "bash call".to_owned());
        let (shared, own) = (Arc::clone(&self.0), ctx.clone());
        // Who is told that the call is over can ask at once what it changed.
        let ending = ctx.plugin_dir().map(Ending::of);
        // The model reads the output meanwhile. The next call, the end of the turn, and the
        // end of the session wait for it.
        keep(ctx, async move {
            let _ending = ending;
            shared
                .snapshot(
                    &own,
                    "recording a call's changes",
                    spoke,
                    Held::LastCall,
                    // Without the snapshot before the call, not all of it is the call's.
                    move |shadow, _| match held {
                        Held::BeforeCall => {
                            shadow.take(Kind::Call, &label, Some(&id), prompt.as_deref())
                        }
                        Held::LastCall | Held::Missed => {
                            shadow.take(Kind::Outside, OUTSIDE_LABEL, None, prompt.as_deref())
                        }
                    },
                )
                .await;
        });
        Ok(ToolAfterAnswer::unchanged())
    }
}

/// Reclaim what dropped rows alone held, and pack the rest, once the session is over.
///
/// It walks the shadow's objects, so it waits for the end of the session rather than
/// slowing a turn. The next end of a session that was killed finishes the job.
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
        let due = blocking(move || compacting_is_due(&dir)).await;
        if due != Some(true) {
            return Ok(SessionEndAnswer::Continue);
        }
        if let Some(shadow) = self.0.shadow(ctx).await {
            self.0
                .work(ctx, shadow, "compacting the checkpoints", |shadow| {
                    shadow.compact_if_due()
                })
                .await;
        }
        Ok(SessionEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
