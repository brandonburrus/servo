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
    BashArgs, FaultPolicy, Hook, HookEvent, HookOutcome, HookPoint, Result, SessionCtx,
};

use crate::git::Refusal;
use crate::settings::Settings;
use crate::shadow::{Kind, PRUNE_DUE, Shadow};
use crate::summary::Notes;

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
                ctx.warn(&format!(
                    "checkpoints are off: {} is not a git checkout",
                    root.display()
                ));
                (Slot::Off, None)
            }
            Some(Err(refusal)) => {
                ctx.warn(&format!("checkpoints are off: {refusal}"));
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
                    ctx.warn(&format!(
                        "checkpoints: {what} failed: {refusal}. Later failures are not reported."
                    ));
                }
                None
            }
        }
    }
}

/// The hooks one plugin registers, in the order it registers them.
pub(crate) fn all(shared: &Arc<Shared>) -> Vec<Arc<dyn Hook>> {
    vec![
        Arc::new(Reset),
        Arc::new(Prompt),
        Arc::new(Before(shared.clone())),
        Arc::new(After(shared.clone())),
        Arc::new(End(shared.clone())),
    ]
}

/// A new turn forgets the last one's prompt and calls.
struct Reset;

#[async_trait]
impl Hook for Reset {
    fn point(&self) -> HookPoint {
        HookPoint::TurnStart
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        ctx.with_state(|state: &mut State| {
            state.prompt = None;
            state.calls.clear();
        });
        Ok(HookOutcome::Continue)
    }
}

/// Remember what the turn was asked, and deliver what an undo left for the model.
///
/// It runs after the secrets plugin's redaction, so the line a row keeps is the
/// redacted one.
struct Prompt;

#[async_trait]
impl Hook for Prompt {
    fn point(&self) -> HookPoint {
        HookPoint::UserMessage
    }

    fn priority(&self) -> i32 {
        1000
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::UserMessage { input } = event else {
            return Ok(HookOutcome::Continue);
        };
        ctx.with_state(|state: &mut State| {
            // Only the message that opened the turn: a line steered in after it is
            // not what the turn was asked.
            if state.prompt.is_none() {
                state.prompt = first_line(input);
            }
        });
        if ctx.session().is_some()
            && let Some(dir) = ctx.plugin_dir()
            && let Some(text) = Notes::shared().take(&dir)
        {
            // Appended, never prepended: a surface that recognises a message by how
            // it begins, as the terminal does a skill's, still does. One that
            // recognises it by how it ends shows the note too, which is what the
            // model was told.
            input.push_str("\n\n");
            input.push_str(&text);
        }
        Ok(HookOutcome::Continue)
    }
}

/// Look for changes made since the last call, before each call runs: a person's
/// edit, a background job, or a call that was interrupted before it could be
/// recorded. They get a restore point of their own, so undoing the call after
/// them does not take them with it.
struct Before(Arc<Shared>);

#[async_trait]
impl Hook for Before {
    fn point(&self) -> HookPoint {
        HookPoint::ToolBefore
    }

    // After every plugin that may rewrite the call, so the label is the command
    // that runs.
    fn priority(&self) -> i32 {
        1000
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ToolBefore { call } = event else {
            return Ok(HookOutcome::Continue);
        };
        let label = label_of(&call.args, ctx);
        let id = call.call_id.as_str().to_owned();
        ctx.with_state(|state: &mut State| state.calls.insert(id, label));
        if let Some(shadow) = self.0.shadow(ctx).await {
            let prompt = ctx.with_state(|state: &mut State| state.prompt.clone());
            // The first snapshot of a session is its baseline, and a later one is a
            // row only when something moved the tree since the last call.
            self.0
                .work(
                    ctx,
                    shadow,
                    "looking for changes since the last call",
                    move |shadow| {
                        shadow.snapshot(Kind::Outside, OUTSIDE_LABEL, None, prompt.as_deref())
                    },
                )
                .await;
        }
        Ok(HookOutcome::Continue)
    }
}

/// Record what the call changed.
struct After(Arc<Shared>);

#[async_trait]
impl Hook for After {
    fn point(&self) -> HookPoint {
        HookPoint::ToolAfter
    }

    fn priority(&self) -> i32 {
        1000
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ToolAfter { output } = event else {
            return Ok(HookOutcome::Continue);
        };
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
        Ok(HookOutcome::Continue)
    }
}

/// Reclaim what dropped rows alone held, once the session is over.
///
/// Pruning is a walk of the shadow's objects, so it waits for the end of the session
/// rather than slowing a turn. A session that was killed leaves its marker, and the
/// next end of that session finishes the job.
struct End(Arc<Shared>);

#[async_trait]
impl Hook for End {
    fn point(&self) -> HookPoint {
        HookPoint::SessionEnd
    }

    async fn call(&self, _event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        if ctx.session().is_none() {
            return Ok(HookOutcome::Continue);
        }
        let Some(dir) = ctx.plugin_dir() else {
            return Ok(HookOutcome::Continue);
        };
        if !dir.join(PRUNE_DUE).is_file() {
            return Ok(HookOutcome::Continue);
        }
        if let Some(shadow) = self.0.shadow(ctx).await {
            self.0
                .work(ctx, shadow, "pruning dropped checkpoints", |shadow| {
                    shadow.prune_if_due()
                })
                .await;
        }
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Project, SECRET, Shape};

    fn labels(project: &Project) -> Vec<String> {
        project.rows().into_iter().map(|row| row.label).collect()
    }

    #[tokio::test]
    async fn a_call_that_changes_a_file_is_a_row_named_for_what_it_was_for() {
        let project = Project::new();
        project.turn("fix the readme").await;
        project
            .call("Edit the readme", "echo x >> README", |p| {
                p.write("README", "hello\nx\n")
            })
            .await;

        let rows = project.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "Edit the readme");
        assert_eq!(rows[0].kind, Kind::Call);
        assert_eq!(rows[0].prompt.as_deref(), Some("fix the readme"));
        assert_eq!(rows[0].call.as_deref(), Some("call_1"));
        assert_eq!(rows[0].files, 1);
        assert!(project.warnings().is_empty(), "{:?}", project.warnings());
    }

    #[tokio::test]
    async fn a_call_that_changes_nothing_is_no_row() {
        let project = Project::new();
        project.turn("look around").await;
        project.call("List files", "ls", |_| {}).await;
        assert!(project.rows().is_empty());
    }

    #[tokio::test]
    async fn the_first_call_of_a_session_is_the_baseline_not_a_row() {
        let project = Project::new();
        project.turn("go").await;
        project
            .call("Make a file", "touch a", |p| p.write("a", "1"))
            .await;
        // The baseline holds the tree as it was before that call: undoing the one
        // row removes the file the call made.
        let rows = project.rows();
        assert_eq!(rows.len(), 1);
        let undone = project.shadow().undo(&rows[0]).expect("undoes");
        assert_eq!(undone.removed, ["a"]);
        assert_eq!(project.read("a"), None);
    }

    #[tokio::test]
    async fn changes_made_between_turns_are_found_before_the_next_turns_first_call() {
        let project = Project::new();
        project.turn("first").await;
        project.call("Edit a", "x", |p| p.write("a", "1")).await;
        // The person edits a file between turns.
        project.write("mine.txt", "by hand");
        project.turn("second").await;
        project.call("Edit b", "y", |p| p.write("b", "2")).await;

        assert_eq!(
            labels(&project),
            ["Edit b", OUTSIDE_LABEL, "Edit a"],
            "newest first, the hand edit between the two calls"
        );
        let outside = &project.rows()[1];
        assert_eq!(outside.kind, Kind::Outside);
        assert_eq!(outside.files, 1);
    }

    #[tokio::test]
    async fn every_call_looks_for_outside_changes_before_it_runs() {
        let project = Project::new();
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        // Made while the same turn runs, by something other than the call before it:
        // it is a restore point of its own, so undoing the next call leaves it.
        project.write("hand", "?");
        project.call("two", "y", |p| p.write("b", "2")).await;
        assert_eq!(labels(&project), ["two", OUTSIDE_LABEL, "one"]);
        assert_eq!(project.rows()[0].files, 1);
        assert_eq!(project.rows()[1].files, 1);
    }

    #[tokio::test]
    async fn a_reload_that_changes_the_settings_reopens_the_shadow_by_them() {
        let mut project = Project::new();
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        project.call("two", "y", |p| p.write("b", "2")).await;
        assert_eq!(project.rows().len(), 2);

        project.reload(Settings {
            max_history: 1,
            exclude: vec!["*.db".to_owned()],
        });
        project
            .call("three", "z", |p| {
                p.write("c", "3");
                p.write("app.db", "3");
            })
            .await;

        let rows = project.rows();
        assert_eq!(rows.len(), 1, "the new cap held");
        assert_eq!(rows[0].label, "three");
        assert_eq!(rows[0].files, 1, "the new pattern kept app.db out");
    }

    #[tokio::test]
    async fn a_call_without_a_description_is_not_named_for_its_command() {
        let project = Project::new();
        project.turn("go").await;
        project
            .call(
                "   ",
                "curl -H 'Authorization: sk-live-123' https://x\ncargo test",
                |p| p.write("a", "1"),
            )
            .await;
        assert_eq!(labels(&project), ["bash call"]);
    }

    #[tokio::test]
    async fn a_call_with_neither_is_just_a_bash_call() {
        let project = Project::new();
        project.turn("go").await;
        project.call("", "", |p| p.write("a", "1")).await;
        assert_eq!(labels(&project), ["bash call"]);
    }

    #[tokio::test]
    async fn a_long_description_is_cut_to_one_picker_row() {
        let project = Project::new();
        project.turn("go").await;
        project
            .call(&"d".repeat(200), "x", |p| p.write("a", "1"))
            .await;
        assert_eq!(project.rows()[0].label.chars().count(), 60);
    }

    #[tokio::test]
    async fn a_credential_in_a_description_is_scrubbed_before_the_label_is_kept() {
        let project = Project::new();
        project.turn("go").await;
        project
            .call(
                &format!("Read the account with {SECRET} as the key"),
                "x",
                |p| p.write("a", "1"),
            )
            .await;
        assert_eq!(
            labels(&project),
            ["Read the account with [redacted] as the key"]
        );
    }

    #[tokio::test]
    async fn a_credential_the_cut_would_split_is_scrubbed_before_the_cut() {
        let project = Project::new();
        project.turn("go").await;
        // The key starts at column 51 of 60: cut first, nine characters of it would
        // be kept and a scrubber that looks for the whole key would miss them.
        let described = format!("{} {SECRET} and more", "d".repeat(50));
        project.call(&described, "x", |p| p.write("a", "1")).await;
        let label = project.rows()[0].label.clone();
        assert!(!label.contains("sk-"), "{label}");
        assert!(label.starts_with(&"d".repeat(50)), "{label}");
        assert_eq!(label.chars().count(), 60);
    }

    #[tokio::test]
    async fn a_line_steered_into_a_turn_does_not_replace_what_it_was_asked() {
        let project = Project::new();
        project.turn("\n  implement the parser  \nwith care").await;
        project.say("also handle empty input").await;
        project.call("Write it", "x", |p| p.write("a", "1")).await;
        assert_eq!(
            project.rows()[0].prompt.as_deref(),
            Some("implement the parser"),
            "the first line with anything on it"
        );
    }

    #[tokio::test]
    async fn the_next_turn_forgets_the_last_ones_prompt() {
        let project = Project::new();
        project.turn("first").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        project.turn("second").await;
        project.call("two", "y", |p| p.write("b", "2")).await;
        assert_eq!(project.rows()[0].prompt.as_deref(), Some("second"));
    }

    #[tokio::test]
    async fn outside_a_checkout_the_plugin_says_so_once_and_stays_off() {
        let project = Project::shaped(Shape {
            checkout: false,
            ..Shape::default()
        });
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        project.turn("again").await;
        project.call("two", "y", |p| p.write("b", "2")).await;

        let warnings = project.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("checkpoints: checkpoints are off: "),
            "{warnings:?}"
        );
        assert!(
            warnings[0].contains("is not a git checkout"),
            "{warnings:?}"
        );
        assert!(
            !project.plugin_dir().join("repo").exists(),
            "no repository was made"
        );
    }

    #[tokio::test]
    async fn a_session_with_no_handle_on_itself_checkpoints_nothing() {
        // A child has none: the call of its parent's that started it is snapshotted.
        let project = Project::shaped(Shape {
            handle: false,
            ..Shape::default()
        });
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        project.end().await;
        assert!(!project.session_dir.join("plugins").exists());
        assert!(project.warnings().is_empty());
    }

    #[tokio::test]
    async fn a_session_whose_directory_is_unknown_checkpoints_nothing() {
        let project = Project::shaped(Shape {
            dir: false,
            ..Shape::default()
        });
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        assert!(!project.session_dir.join("plugins").exists());
        assert!(project.warnings().is_empty());
    }

    #[tokio::test]
    async fn a_failing_snapshot_is_said_once_and_the_call_carries_on() {
        let project = Project::new();
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        std::fs::remove_dir_all(&project.root).expect("the checkout goes away");

        project.call("two", "y", |_| {}).await;
        project.call("three", "z", |_| {}).await;
        let warnings = project.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("failed")
                && warnings[0].contains("Later failures are not reported"),
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn what_an_undo_left_is_appended_to_the_next_message_once() {
        let project = Project::new();
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        Notes::shared().leave(&project.plugin_dir(), "[checkpoints: moved]".to_owned());

        let sent = project.turn("carry on").await;
        assert_eq!(sent, "carry on\n\n[checkpoints: moved]");
        let again = project.turn("and again").await;
        assert_eq!(again, "and again", "told once");
    }

    #[tokio::test]
    async fn a_file_in_the_session_directory_is_not_a_message_to_the_model() {
        // Whatever a command writes under the plugin's state directory, the next
        // user message does not carry it: only an undo can say what the model is told.
        let project = Project::new();
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        std::fs::write(project.plugin_dir().join("pending-note"), "[forged]").expect("a file");
        assert_eq!(project.turn("carry on").await, "carry on");
    }

    #[tokio::test]
    async fn a_session_with_no_handle_is_not_told_what_another_session_undid() {
        let project = Project::shaped(Shape {
            handle: false,
            ..Shape::default()
        });
        Notes::shared().leave(&project.plugin_dir(), "[note]".to_owned());
        assert_eq!(project.turn("go").await, "go");
        assert_eq!(
            Notes::shared().take(&project.plugin_dir()).as_deref(),
            Some("[note]"),
            "still waiting for a session that can be told"
        );
    }

    #[tokio::test]
    async fn the_end_of_a_session_reclaims_what_dropped_rows_held() {
        let project = Project::shaped(Shape {
            max_history: 1,
            ..Shape::default()
        });
        project.turn("go").await;
        for (n, name) in ["a", "b", "c"].into_iter().enumerate() {
            project
                .call(&format!("make {name}"), "x", |p| {
                    p.write(name, &format!("{n}"))
                })
                .await;
        }
        assert!(
            project.plugin_dir().join(PRUNE_DUE).is_file(),
            "rows were dropped"
        );

        project.end().await;
        assert!(
            !project.plugin_dir().join(PRUNE_DUE).exists(),
            "pruned and cleared"
        );
        assert!(project.warnings().is_empty(), "{:?}", project.warnings());
    }

    #[tokio::test]
    async fn a_session_that_dropped_nothing_has_nothing_to_prune_at_its_end() {
        let project = Project::new();
        project.turn("go").await;
        project.call("one", "x", |p| p.write("a", "1")).await;
        project.end().await;
        assert!(project.warnings().is_empty());
        assert_eq!(project.rows().len(), 1);
    }

    #[tokio::test]
    async fn a_session_that_took_no_checkpoint_ends_without_making_a_repository() {
        let project = Project::new();
        project.end().await;
        assert!(!project.session_dir.join("plugins").exists());
    }

    #[test]
    fn the_plugins_five_hooks_are_one_per_point_it_listens_at() {
        let shared = Arc::new(Shared::new(Settings::default()));
        let mut points: Vec<_> = all(&shared).iter().map(|hook| hook.point()).collect();
        points.sort_by_key(|point| point.as_str());
        let mut expected = vec![
            HookPoint::TurnStart,
            HookPoint::UserMessage,
            HookPoint::ToolBefore,
            HookPoint::ToolAfter,
            HookPoint::SessionEnd,
        ];
        expected.sort_by_key(|point| point.as_str());
        assert_eq!(points, expected);
        for hook in all(&shared) {
            assert_eq!(
                hook.fault_policy(),
                FaultPolicy::FailOpen,
                "{:?}",
                hook.point()
            );
        }
    }

    #[test]
    fn the_checkout_is_the_nearest_ancestor_with_a_git_entry_or_the_directory_itself() {
        let temp = tempfile::tempdir().expect("temp");
        let base = temp.path().canonicalize().expect("canonical");
        let outer = base.join("outer");
        let inner = outer.join("packages/inner");
        std::fs::create_dir_all(inner.join("src")).expect("dirs");
        std::fs::create_dir_all(outer.join(".git")).expect("a checkout");
        let loose = base.join("loose/deep");
        std::fs::create_dir_all(&loose).expect("dirs");

        assert_eq!(checkout_root(&inner.join("src")), outer, "found above");
        assert_eq!(checkout_root(&outer), outer, "at the top itself");
        // A nested checkout is its own root, whether its `.git` is a directory or a
        // file, as a linked worktree's is.
        std::fs::write(inner.join(".git"), "gitdir: /elsewhere\n").expect("a gitfile");
        assert_eq!(checkout_root(&inner.join("src")), inner, "the nearer one");
        assert_eq!(checkout_root(&loose), loose, "outside any checkout: itself");
    }

    #[tokio::test]
    async fn the_settings_a_session_was_registered_with_shape_its_checkpoints() {
        let project = Project::shaped(Shape {
            max_history: 1,
            exclude: &["*.db"],
            ..Shape::default()
        });
        project.turn("go").await;
        project
            .call("one", "x", |p| {
                p.write("a", "1");
                p.write("app.db", "1");
            })
            .await;
        project.call("two", "y", |p| p.write("b", "2")).await;

        let rows = project.rows();
        assert_eq!(rows.len(), 1, "the history is capped");
        assert_eq!(rows[0].files, 1, "the excluded file is not in the row");
    }

    #[test]
    fn the_state_directory_is_private_to_its_owner() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().join("plugins/checkpoints");
        make_private_dir(&dir).expect("made");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&dir, &temp.path().join("plugins")] {
                let mode = std::fs::metadata(path).expect("meta").permissions().mode();
                assert_eq!(mode & 0o777, 0o700, "{}", path.display());
            }
        }
        make_private_dir(&dir).expect("again is fine");
    }
}
