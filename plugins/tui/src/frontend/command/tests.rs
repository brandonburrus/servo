use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{
    CommandActivity, Error, NewSession, SlashCommand, SwitchTo, TurnReason,
};

use super::*;
use crate::app::{Action, Block};
use crate::frontend::tests::{
    Compacts, Dropped, Goes, Quiet, Taking, Where, attended, attended_on, checkout, ends, entry,
    leaves, slash, surface, within,
};
use crate::opening::tests::{Desk, settled, stood, unrun};
use crate::surface::Signals;
use tokio::sync::Notify;

/// What the transcript says, row by row.
fn texts(shared: &Shared) -> Vec<String> {
    let app = shared.app();
    let text = |block: &Block| match block {
        Block::User { text, .. } | Block::Output(text) | Block::Note { text, .. } => text.clone(),
        Block::Warning { message, .. } => message.clone(),
        Block::Failure { problem, .. } => problem.clone(),
        _ => "something else".to_owned(),
    };
    app.blocks.iter().map(text).collect()
}

/// Cancel the command that is at work once it has done all it does by itself.
async fn cancelled_once_it_waits(attended: &mut Attended<'_>) {
    let waits = tokio::time::sleep(std::time::Duration::from_millis(50));
    let landed = tokio::select! {
        landed = attended.monitor.calls.next() => landed,
        () = waits => None,
    };
    match landed {
        Some(landed) => attended.land(landed),
        None => attended.cancel(),
    }
    ends(attended).await;
}

/// A command that panics is a line in the transcript, not an unwind through
/// the loop that closes the session: the surface is still there to say so.
#[tokio::test]
async fn a_command_that_panics_is_said_rather_than_unwound() {
    let said = caught("boom", async { panic!("it fell over") }).await;
    let said = said.expect("the panic is reported");
    assert_eq!(
        said.problem, "/boom panicked: it fell over",
        "the surface says what the command did"
    );
    assert!(
        said.hint.contains("disable or update the boom plugin"),
        "the refusal says how to resolve the panic: {}",
        said.hint
    );
    let said = caught("quiet", async { Ok(()) }).await;
    assert!(
        said.is_none(),
        "a command that worked says nothing of its own"
    );
}

/// A cancel drops the command where it waits: nothing after its `await` runs, and
/// whatever it held is released, which is how the summarizer behind it is stopped.
#[tokio::test]
async fn a_cancel_drops_the_command_mid_wait() {
    let dropped = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (held, ran) = (Dropped(Arc::clone(&dropped)), Arc::clone(&finished));
    let command = async move {
        let _held = held;
        std::future::pending::<()>().await;
        ran.store(true, Ordering::SeqCst);
    };

    let outcome = race(command, async {}).await;

    assert!(outcome.is_none(), "a cancel gives no outcome");
    assert!(dropped.load(Ordering::SeqCst));
    assert!(!finished.load(Ordering::SeqCst));
}

/// A command that finishes first returns what it returned, and the cancel that
/// was never heard is simply dropped.
#[tokio::test]
async fn a_command_that_finishes_first_returns_its_outcome() {
    let outcome = race(async { 7 }, std::future::pending::<()>()).await;
    assert_eq!(outcome, Some(7));
}

/// A command that fails is a line in the transcript in its own words, so a
/// `/model` that could not be taken says why rather than being swallowed.
#[tokio::test]
async fn a_command_that_fails_says_what_it_failed_with() {
    let said = caught("model", async {
        Err(Error::Other("no model is named `x/y`".to_owned()))
    })
    .await;
    let said = said.expect("the command failure is reported");
    assert_eq!(
        said.problem, "no model is named `x/y`",
        "the command's own words reach the transcript"
    );
    assert_eq!(
        said.hint, "reload the plugin or try the command again",
        "the refusal says how to resolve the failure"
    );
    let said = caught("model", async {
        Err(Error::Invalid("the name is empty".to_owned()))
    })
    .await
    .expect("the invalid argument is reported");
    assert_eq!(
        said.problem, "Invalid: the name is empty",
        "the kind of failure is part of what it says"
    );
    assert_eq!(
        said.hint, "reload the plugin or try the command again",
        "the refusal names the next step"
    );
}

/// A command that moves the checkout at `dir` to `feature`, as `/branch` does.
struct Switches {
    dir: PathBuf,
}

#[async_trait]
impl SlashCommand for Switches {
    fn name(&self) -> &str {
        "switch"
    }

    fn summary(&self) -> &str {
        "moves the branch"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        std::fs::write(self.dir.join(".git/HEAD"), "ref: refs/heads/feature\n")
            .map_err(|error| Error::Other(error.to_string()))
    }
}

/// A command that switched the branch is on the title as soon as it finishes,
/// not after the next turn.
#[tokio::test]
async fn a_command_that_moved_the_branch_shows_the_new_one() {
    let dir = checkout("slash", "main");
    let shared = surface(&Arc::new(Where::default()), Some(&dir));
    shared.replace_slash_commands(vec![entry(Switches { dir: dir.clone() })]);
    let mut session: Arc<dyn SessionHandle> = Taking::working_in("s", Some(dir.clone()));

    slash(&shared, &mut session, "/switch").await;

    assert_eq!(shared.app().branch.as_deref(), Some("feature"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A command that keeps its line off the screen, as `/btw` does.
struct Unseen;

#[async_trait]
impl SlashCommand for Unseen {
    fn name(&self) -> &str {
        "unseen"
    }

    fn summary(&self) -> &str {
        "keeps its line off the screen"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn echoed(&self) -> bool {
        false
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

/// The line of a command that keeps it off the screen is remembered and not
/// shown; every other line, one that names no command included, is shown as it
/// always was.
#[test]
fn a_command_line_is_echoed_unless_its_command_keeps_it_off_the_screen() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![entry(Unseen), entry(Quiet("seen"))]);

    echo(&shared, "/unseen what was that");
    assert!(shared.app().blocks.is_empty(), "nothing is shown");
    for line in ["/seen", "/nonesuch"] {
        echo(&shared, line);
        assert!(shared.app().blocks.iter().all(|block| match block {
            Block::User { text, .. } => text != line,
            _ => true,
        }));
        // A line stands over what its command says, and one that says nothing has none.
        shared.app().by_command(|_| {});
        shared.app().said("It said this.");
    }

    let shown: Vec<String> = shared
        .app()
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::User { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, ["/seen", "/nonesuch"]);
    assert_eq!(
        shared.app().history.entries(),
        ["/unseen what was that", "/seen", "/nonesuch"]
    );
}

/// A command that asks for a session and then waits to be cancelled.
struct Stalls;

#[async_trait]
impl SlashCommand for Stalls {
    fn name(&self) -> &str {
        "stall"
    }

    fn summary(&self) -> &str {
        "opens a session and never finishes"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn cancellable(&self) -> bool {
        true
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services
            .switch_to(SwitchTo::New(NewSession::default()))
            .await?;
        std::future::pending().await
    }
}

/// Run `/stall` until it has opened a session and waits.
async fn stalled(attended: &mut Attended<'_>) {
    attended.shared.replace_slash_commands(vec![entry(Stalls)]);
    attended.run_slash("/stall".to_owned());
    within(async {
        while !attended.shared.has_switch() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// Leaving cancels it as a key would, and nobody will see the session it opened. That one
/// goes the way of the one on screen: only a person who quits ends either.
#[tokio::test]
async fn leaving_while_a_command_can_be_cancelled_gives_back_the_session_it_opened() {
    for (signals, quit, code, ended, given_back) in [
        (Signals::raised(), false, 3, 0, 2),
        (Signals::none(), true, 0, 2, 0),
    ] {
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = Taking::named("s");
        let mut attended = attended_on(shared, &manager, &mut session, signals);
        stalled(&mut attended).await;
        attended.shared.app().quit = quit;
        let left = Arc::clone(&attended.shared);

        assert_eq!(within(leaves(attended, None)).await, Ok(code));

        assert_eq!(
            manager.closed().len(),
            ended,
            "that one and the one on screen"
        );
        assert_eq!(manager.left().len(), given_back);
        assert!(left.take_switch().is_none());
    }
}

/// A session that is already open may hold a new worktree, which closing it
/// would leave behind with nothing pointing at it. It is shown instead.
#[tokio::test]
async fn a_command_cancelled_after_it_opened_a_session_shows_that_session() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended_on(shared, &manager, &mut session, Signals::none());
    stalled(&mut attended).await;

    attended.act(Action::Cancel).await.expect("it is told to");
    let over = within(attended.monitor.calls.next()).await.expect("over");
    attended.land(over);
    // The manager of this test opens sessions that have no log to show.
    while attended.finish().is_ok() {
        let read = within(attended.monitor.calls.next()).await;
        attended.land(read.expect("the session is read"));
    }
    assert!(attended.shared.has_switch(), "whoever leaves closes it");

    assert_eq!(
        texts(&attended.shared),
        [
            "/stall",
            "/stall was cancelled; the session it had opened is shown"
        ]
    );
    assert!(manager.closed().is_empty());
}

/// Nothing is left on screen but how it went: no line about the command running, and
/// the key that cancels it is taught only while it does.
#[tokio::test]
async fn a_cancellable_command_leaves_only_what_it_came_to() {
    for (goes, said) in [
        (Goes::Through, "Compaction complete"),
        (Goes::Waits, "Compaction cancelled; nothing was changed."),
        (Goes::Silent, "Compaction stopped before it finished."),
    ] {
        let mut session: Arc<dyn SessionHandle> = Taking::named("s");
        let mut attended = attended(&mut session, Signals::none());
        attended
            .shared
            .replace_slash_commands(vec![entry(Compacts(goes))]);

        attended.run_slash("/compact".to_owned());
        assert!(attended.shared.app().cancellable);
        cancelled_once_it_waits(&mut attended).await;

        assert_eq!(texts(&attended.shared), ["/compact", said]);
        assert!(!attended.shared.app().cancellable, "the command is over");
    }
}

/// Once it has said what it did, a cancel cannot claim that nothing was changed.
#[tokio::test]
async fn cancelling_a_command_that_said_what_it_did_does_not_deny_it() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended(&mut session, Signals::none());
    attended
        .shared
        .replace_slash_commands(vec![entry(Compacts(Goes::OnAfterwards))]);

    attended.run_slash("/compact".to_owned());
    cancelled_once_it_waits(&mut attended).await;

    assert_eq!(
        texts(&attended.shared),
        [
            "/compact",
            "Compaction complete",
            "/compact was cancelled; what it had already said stands"
        ]
    );
}

/// A command with nothing of its own to say still says that it was cancelled.
#[tokio::test]
async fn a_cancelled_command_that_showed_no_progress_is_named() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let attended = attended(&mut session, Signals::none());

    attended.cancelled("stall", false);

    assert_eq!(
        texts(&attended.shared),
        ["/stall was cancelled; nothing was changed"]
    );
}

/// A command that records that it ran.
struct Runs(Arc<AtomicBool>);

#[async_trait]
impl SlashCommand for Runs {
    fn name(&self) -> &str {
        "runs"
    }

    fn summary(&self) -> &str {
        "records that it ran"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn echoed(&self) -> bool {
        false
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// `--help` prints the command's page under the line that asked, and the command
/// itself does not run, even one that keeps its line off the screen otherwise.
#[tokio::test]
async fn a_help_flag_prints_the_page_instead_of_running_the_command() {
    let shared = surface(&Arc::new(Where::default()), None);
    let ran = Arc::new(AtomicBool::new(false));
    shared.replace_slash_commands(vec![entry(Runs(Arc::clone(&ran)))]);
    let mut session = Taking::named("s") as Arc<dyn SessionHandle>;

    slash(&shared, &mut session, "/runs -h").await;

    assert!(!ran.load(Ordering::SeqCst));
    let app = shared.app();
    assert!(
        matches!(
            &app.blocks[..],
            [Block::User { text, .. }, Block::Output(page)]
                if text == "/runs -h" && page.starts_with("**`/runs`**")
        ),
        "{:?}",
        app.blocks.len()
    );
}

/// A command that stands until it is let go, and then does as it was told.
struct Stands {
    go: Arc<Notify>,
    comes_to: Outcome,
    cancellable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Works,
    SaysNothing,
    Fails,
}

#[async_trait]
impl SlashCommand for Stands {
    fn name(&self) -> &str {
        "stand"
    }

    fn summary(&self) -> &str {
        "stands"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn cancellable(&self) -> bool {
        self.cancellable
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.go.notified().await;
        match self.comes_to {
            Outcome::Works => services.print("it stood"),
            Outcome::SaysNothing => {}
            Outcome::Fails => return Err(Error::Other("it fell".to_owned())),
        }
        Ok(())
    }
}

/// A surface where `/stand` is at work, `!deploy` was sent after it, and a draft is being
/// written, with what lets the command go.
async fn sent_meanwhile(comes_to: Outcome, cancellable: bool, turn: bool) -> (Desk, Arc<Notify>) {
    let desk = Desk::new();
    desk.host.goes_on();
    desk.ready().await;
    if turn {
        desk.sends("go");
        desk.until("a turn", |desk| desk.shared.app().status.busy())
            .await;
    }
    let go = Arc::new(Notify::new());
    desk.shared.replace_slash_commands(vec![entry(Stands {
        go: Arc::clone(&go),
        comes_to,
        cancellable,
    })]);
    desk.sends("/stand");
    desk.until("at work", |desk| desk.shared.app().running)
        .await;
    desk.sends("!deploy");
    desk.writes("and th");
    desk.draft_is("and th").await;
    assert_eq!(desk.waiting(), 1);
    (desk, go)
}

fn deployed(desk: &Desk) -> bool {
    desk.host.took().contains(&"!deploy".to_owned())
}

/// What is typed at a command that runs waits for it, and goes only once it did its work.
#[tokio::test(start_paused = true)]
async fn a_line_sent_while_a_command_runs_goes_only_when_that_does_its_work() {
    for (comes_to, why) in [
        (Outcome::Works, None),
        (Outcome::SaysNothing, Some("/stand did not report success")),
        (Outcome::Fails, Some("/stand failed")),
    ] {
        let (desk, go) = sent_meanwhile(comes_to, false, false).await;
        settled().await;
        assert!(!deployed(&desk), "{comes_to:?}: it still runs");

        go.notify_one();
        desk.until("over", |desk| desk.waiting() == 0).await;
        settled().await;
        assert_eq!(deployed(&desk), why.is_none(), "{comes_to:?}");
        assert_eq!(desk.shared.app().input.text(), "and th", "{comes_to:?}");
        assert_eq!(
            desk.notices(),
            Vec::from_iter(why.map(unrun)),
            "{comes_to:?}"
        );
        if why.is_some() {
            assert!(desk.recall().contains(&"!deploy".to_owned()));
        }
    }
}

/// `Esc` stops what can be stopped, and what waits comes back either way: a command that
/// goes on to do its work does not bring it with it.
#[tokio::test(start_paused = true)]
async fn escape_while_a_command_runs_gives_back_what_waits_behind_it() {
    for (cancellable, why) in [(true, "/stand was cancelled"), (false, "you asked to stop")] {
        let (desk, go) = sent_meanwhile(Outcome::Works, cancellable, false).await;
        desk.press(KeyCode::Esc, KeyModifiers::NONE);
        desk.until("given back", |desk| desk.waiting() == 0).await;
        match cancellable {
            true => {
                desk.until("stopped", |desk| !desk.shared.app().running)
                    .await
            }
            false => assert!(desk.shared.app().running),
        }

        go.notify_one();
        desk.until("over", |desk| !desk.shared.app().running).await;
        settled().await;
        assert!(!deployed(&desk), "{why}");
        assert_eq!(desk.notices(), [unrun(why)]);
    }
}

/// A command can run beside a turn. A `!` line sent after both comes after both, so it is not
/// enough that the command did its work.
#[tokio::test(start_paused = true)]
async fn a_shell_line_behind_a_command_beside_a_turn_waits_for_the_turn_too() {
    for (reason, runs) in [
        (TurnReason::Completed, true),
        (TurnReason::Interrupted, false),
    ] {
        for turn_first in [true, false] {
            let (desk, go) = sent_meanwhile(Outcome::Works, false, true).await;
            let session = Arc::clone(desk.host.session());
            if turn_first {
                session.finish_turn(reason);
                settled().await;
                go.notify_one();
            } else {
                go.notify_one();
                desk.until("over", |desk| !desk.shared.app().running).await;
                settled().await;
                assert!(!deployed(&desk), "the turn goes on");
                session.finish_turn(reason);
            }
            settled().await;
            assert_eq!(deployed(&desk), runs, "{reason:?} {turn_first}");
            assert_eq!(desk.waiting(), 0, "{reason:?} {turn_first}");
        }
    }
}

/// A command that is to take the session's worktree away closes the session first, and shows
/// the next one after. The surface stays up in between, and does not outlive the command when
/// there is no next one.
#[tokio::test(start_paused = true)]
async fn a_session_that_a_command_closes_does_not_end_the_surface_before_the_command() {
    let (desk, go) = sent_meanwhile(Outcome::Works, false, false).await;
    desk.host.session().falls_silent();
    settled().await;
    desk.writes("is");
    desk.draft_is("and this").await;

    go.notify_one();
    assert_eq!(within(desk.ends()).await, Ok(0));
}

#[derive(Clone, Copy)]
enum Step {
    Pick(&'static str),
    Ask(&'static str),
    Switch,
    Print,
    Fail,
}

/// A command that is let go, and then takes these steps.
struct Does(Arc<Notify>, Vec<Step>);

#[async_trait]
impl SlashCommand for Does {
    fn name(&self) -> &str {
        "does"
    }

    fn summary(&self) -> &str {
        "does it"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.0.notified().await;
        for step in &self.1 {
            match step {
                Step::Pick(title) => {
                    let items = ["one", "two"]
                        .map(servo_agent_plugin_sdk::PickItem::new)
                        .to_vec();
                    let took = services.pick(title, items).await?;
                    services.print(&format!("{title} {took:?}"));
                }
                Step::Ask(question) => {
                    let said = services.ask(question).await?;
                    services.print(&format!("answered {said:?}"));
                }
                Step::Switch => {
                    let to = SwitchTo::New(NewSession::default());
                    services.switch_to(to).await?;
                }
                Step::Print => services.print("did it"),
                Step::Fail => return Err(Error::Other("it fell".to_owned())),
            }
        }
        Ok(())
    }
}

/// A surface on which `/does` was sent and is at work, and what lets it go.
async fn doing(steps: &[Step], turn: bool) -> (Desk, Arc<Notify>) {
    let desk = ready().await;
    *desk.host.other.lock().expect("ok") = Some(crate::agents::fake::FakeTree::of([]));
    desk.host.open.comes_to(Ok(()));
    let go = Arc::new(Notify::new());
    desk.shared
        .replace_slash_commands(vec![entry(Does(Arc::clone(&go), steps.to_vec()))]);
    if turn {
        desk.sends("go");
        desk.until("a turn", |desk| desk.shared.app().status.busy())
            .await;
    }
    desk.sends("/does");
    desk.until("at work", |desk| desk.shared.app().running)
        .await;
    (desk, go)
}

async fn ready() -> Desk {
    let desk = Desk::new();
    desk.host.goes_on();
    desk.ready().await;
    desk
}

async fn milliseconds(count: usize) {
    for _ in 0..count {
        crate::opening::tests::a_millisecond().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_takes_no_row_for_the_rest_of_a_line_being_written() {
    let (desk, go) = doing(&[Step::Pick("Which?")], false).await;
    desk.writes("fix");
    desk.draft_is("fix").await;
    go.notify_one();
    desk.shows("Which?").await;
    milliseconds(100).await;
    desk.writes(" it");
    settled().await;
    assert!(texts(&desk.shared).is_empty(), "nothing was chosen");
    // The command waits for an answer, and the runtime for the command.
    desk.signals.raise();
    let _ = within(desk.ends()).await;
}

#[tokio::test(start_paused = true)]
async fn a_double_enter_on_a_list_does_not_answer_the_next() {
    let (desk, go) = doing(&[Step::Pick("First?"), Step::Pick("Second?")], false).await;
    go.notify_one();
    desk.shows("First?").await;
    std::thread::sleep(std::time::Duration::from_millis(600));
    milliseconds(100).await;
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("Second?").await;
    milliseconds(100).await;
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    settled().await;
    assert_eq!(texts(&desk.shared), ["/does", "First? Some(0)"]);
    // The command waits for an answer, and the runtime for the command.
    desk.signals.raise();
    let _ = within(desk.ends()).await;
}

#[tokio::test(start_paused = true)]
async fn a_question_takes_no_enter_before_it_has_stood() {
    let (desk, go) = doing(&[Step::Ask("Name?")], false).await;
    go.notify_one();
    desk.shows("Name?").await;
    milliseconds(100).await;
    desk.sends("x");
    milliseconds(300).await;
    assert_eq!(texts(&desk.shared), ["/does", "Name?"]);
    // The command waits for an answer, and the runtime for the command.
    desk.signals.raise();
    let _ = within(desk.ends()).await;
}

/// Nobody asked to leave, so what failed is said once the terminal is back, the surface
/// exits as one that failed, and what was written is there to recall.
#[tokio::test(start_paused = true)]
async fn a_command_that_closed_the_session_and_failed_ends_the_surface_as_a_failure() {
    let (desk, go) = sent_meanwhile(Outcome::Fails, false, false).await;
    desk.host.session().falls_silent();
    settled().await;
    let shared = Arc::clone(&desk.shared);
    go.notify_one();
    assert_eq!(within(desk.ends()).await, Ok(1));
    let recall = shared.app().history.entries().to_vec();
    assert_eq!(recall, ["/stand", "!deploy", "and th"]);
}

/// `/worktree rm` of the session's own worktree opens the next session and can fail after.
#[tokio::test(start_paused = true)]
async fn lines_given_back_across_a_switch_say_why() {
    let (desk, go) = doing(&[Step::Switch, Step::Fail], false).await;
    desk.sends("fix it");
    desk.until("queued", |desk| desk.waiting() == 1).await;
    go.notify_one();
    desk.until("over", |desk| !desk.shared.app().running).await;
    settled().await;
    assert_eq!(desk.shared.app().input.text(), "fix it");
    assert!(
        texts(&desk.shared).contains(&"it fell".to_owned()),
        "{:?}",
        texts(&desk.shared)
    );
    assert_eq!(desk.notices().len(), 1, "{:?}", texts(&desk.shared));
}

#[tokio::test(start_paused = true)]
async fn asking_to_leave_outlives_a_switch() {
    let (desk, go) = doing(&[Step::Switch], true).await;
    desk.sends("/quit");
    desk.shows("Still running").await;
    go.notify_one();
    desk.until("over", |desk| !desk.shared.app().running).await;
    settled().await;
    let asked = desk.shared.app().leaving.is_some();
    assert!(
        asked || desk.running.is_finished(),
        "the person asked to leave and is in a new session:\n{}",
        desk.screen()
    );
}

/// The loop's own order: the command lands while the turn settles, which is after `finish`
/// looked and before a key is read.
#[tokio::test]
async fn a_command_that_lands_as_a_turn_settles_is_not_run_over() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended(&mut session, Signals::none());
    let go = Arc::new(Notify::new());
    attended.shared.replace_slash_commands(vec![
        entry(Quiet("next")),
        entry(Does(Arc::clone(&go), vec![Step::Fail])),
    ]);
    attended.run_slash("/does".to_owned());
    // One pass of the loop, up to where it waits.
    attended.finish().expect("goes on");
    // Not before, or it can be over by the time that `finish` looks. It is on a thread of
    // its own, which a busy machine can be slow to run.
    go.notify_one();
    let patience = Instant::now() + std::time::Duration::from_secs(20);
    loop {
        attended.monitor.settling = Some(crate::frontend::Settling {
            outcome: None,
            patience: crate::frontend::Patience {
                quiet: Instant::now(),
                until: Instant::now(),
            },
        });
        if attended.catch_up().await.expect("goes on") {
            break;
        }
        assert!(
            Instant::now() < patience,
            "what the command came to goes before a key"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        tokio::task::yield_now().await;
    }
    attended.finish().expect("goes on");
    // The key that is there by now.
    for c in "/next".chars() {
        attended.shared.app().input.insert(&c.to_string());
    }
    let action = pressed_enter(&attended);
    attended.act(action).await.expect("goes on");
    ends(&mut attended).await;
    assert!(
        texts(&attended.shared).contains(&"it fell".to_owned()),
        "{:?}",
        texts(&attended.shared)
    );
}

fn pressed_enter(attended: &Attended<'_>) -> Action {
    crate::frontend::pressed(
        &attended.shared,
        crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    )
}

/// The same in the loop itself, which finds the end of the turn, the end of the command and
/// `Enter` all there after one long frame. Which it takes first is chance.
#[tokio::test(start_paused = true)]
async fn a_command_that_ends_with_the_turn_is_not_run_over() {
    for round in 0..60 {
        let (desk, go) = doing(&[Step::Print, Step::Fail], true).await;
        desk.writes("/help");
        desk.draft_is("/help").await;
        // The end of the turn is read before the session counts itself idle, as it is.
        let session = Arc::clone(desk.host.session());
        let turn_id = servo_agent_plugin_sdk::TurnId::new("turn");
        session.commit(servo_agent_plugin_sdk::CommittedPayload::TurnStarted {
            turn_id: turn_id.clone(),
        });
        session.commit(servo_agent_plugin_sdk::CommittedPayload::TurnFinished {
            turn_id,
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        desk.until("read", |desk| !desk.shared.app().status.busy())
            .await;
        // One long frame, in which all of this happens.
        go.notify_one();
        std::thread::sleep(std::time::Duration::from_millis(20));
        session.turn.send_replace(false);
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        milliseconds(400).await;
        let said = texts(&desk.shared);
        assert!(
            said.contains(&"it fell".to_owned()),
            "round {round}: {said:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn keybinds_opened_by_a_queued_line_does_not_take_the_enter_of_the_next() {
    let (desk, go) = doing(&[Step::Print], false).await;
    desk.sends("/keybinds");
    desk.until("queued", |desk| desk.waiting() == 1).await;
    go.notify_one();
    desk.until("the screen", |desk| {
        matches!(
            desk.shared.app().shown(),
            Some(crate::app::modal::Shown::Keybinds { .. })
        )
    })
    .await;
    // What is written goes to the prompt for as long as nobody has turned to the screen.
    stood().await;
    desk.sends("page");
    desk.draft_is("page").await;
    desk.shared.app().paste("d in");
    milliseconds(100).await;
    let screen = desk.screen();
    assert!(!screen.contains("Press the new key"), "{screen}");
    assert_eq!(desk.shared.app().input.text(), "paged in");
    // An arrow turns to it.
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("Press the new key").await;
    assert_eq!(desk.shared.app().input.text(), "paged in");
}

fn helping(desk: &Desk) -> bool {
    let app = desk.shared.app();
    matches!(app.shown(), Some(crate::app::modal::Shown::Help { .. }))
}

#[tokio::test(start_paused = true)]
async fn help_writes_the_chosen_command_in_the_prompt_and_runs_nothing() {
    let desk = ready().await;
    desk.shared
        .replace_slash_commands(vec![entry(Quiet("help"))]);
    desk.sends("/help");
    desk.until("the screen", helping).await;
    stood().await;
    for ch in "/help".chars() {
        desk.press(KeyCode::Char(ch), KeyModifiers::NONE);
    }
    desk.shows("Help › Other › /help").await;
    // Its help first, where there is no room for that beside the list.
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("closed", |desk| !helping(desk)).await;
    desk.draft_is("/help").await;
    desk.until("over", |desk| !desk.shared.app().running).await;
    // Nothing has opened it again.
    milliseconds(100).await;
    assert!(!helping(&desk));
}

#[tokio::test(start_paused = true)]
async fn help_opened_by_a_queued_line_leaves_what_is_written_alone() {
    let (desk, go) = doing(&[Step::Print], false).await;
    desk.sends("/help");
    desk.until("queued", |desk| desk.waiting() == 1).await;
    go.notify_one();
    desk.until("the screen", helping).await;
    stood().await;
    desk.sends("page");
    desk.draft_is("page").await;
    desk.shared.app().paste("d in");
    milliseconds(100).await;
    assert!(helping(&desk), "{}", desk.screen());
    assert_eq!(desk.shared.app().input.text(), "paged in");
    // An arrow turns to it, and the sign it writes joins the line.
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Char('/'), KeyModifiers::NONE);
    desk.press(KeyCode::Char('!'), KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("closed", |desk| !helping(desk)).await;
    assert_eq!(desk.shared.app().input.text(), "!paged in");
}

/// Enter goes by its name there, whatever is held beside it, and Ctrl+R writes a file.
#[tokio::test(start_paused = true)]
async fn keybinds_changes_no_row_before_it_has_stood() {
    let keys = [
        (KeyCode::Enter, KeyModifiers::NONE, "Press the new key"),
        (KeyCode::Enter, KeyModifiers::ALT, "Press the new key"),
        (KeyCode::Enter, KeyModifiers::CONTROL, "Press the new key"),
        (KeyCode::Enter, KeyModifiers::SHIFT, "Press the new key"),
        (
            KeyCode::Char('r'),
            KeyModifiers::CONTROL,
            "is already on its own keys",
        ),
    ];
    for (key, held, taken) in keys {
        let desk = ready().await;
        desk.shared
            .replace_slash_commands(vec![entry(Quiet("next"))]);
        desk.sends("/keybinds");
        desk.until("the screen", |desk| {
            matches!(
                desk.shared.app().shown(),
                Some(crate::app::modal::Shown::Keybinds { .. })
            )
        })
        .await;
        milliseconds(100).await;
        desk.press(key, held);
        milliseconds(100).await;
        let screen = desk.screen();
        assert!(!screen.contains(taken), "{held:?} {key:?}: {screen}");
        stood().await;
        desk.press(key, held);
        desk.shows(taken).await;
        desk.signals.raise();
        let _ = within(desk.ends()).await;
    }
}

/// A session that ends long after a command failed did not go with that command.
#[tokio::test(start_paused = true)]
async fn an_old_failure_is_not_why_the_session_ended() {
    let (desk, go) = doing(&[Step::Fail], true).await;
    go.notify_one();
    desk.until("over", |desk| !desk.shared.app().running).await;
    desk.host.session().finish_turn(TurnReason::Completed);
    desk.until("over", |desk| !desk.shared.app().status.busy())
        .await;
    desk.sends("go on");
    desk.until("a turn", |desk| desk.shared.app().status.busy())
        .await;
    desk.host.session().finish_turn(TurnReason::Completed);
    desk.until("over", |desk| !desk.shared.app().status.busy())
        .await;
    settled().await;
    desk.host.session().falls_silent();
    assert_eq!(within(desk.ends()).await, Ok(0));
}

/// Whoever leaves takes in what is left on the way out, and that starts nothing.
#[tokio::test]
async fn what_ends_as_the_person_leaves_is_left_for_the_way_out() {
    for signalled in [false, true] {
        let mut session: Arc<dyn SessionHandle> = Taking::named("s");
        let mut attended = attended(&mut session, Signals::none());
        attended
            .shared
            .replace_slash_commands(vec![entry(Quiet("next"))]);
        attended.run_slash("/next".to_owned());
        if attended.running.as_ref().is_some_and(|it| !it.is_over()) {
            let landed = within(attended.monitor.calls.next()).await;
            attended.land(landed.expect("the command is out"));
        }
        match signalled {
            true => attended.signals.raise(),
            false => attended.shared.app().quit = true,
        }
        attended.finish().expect("goes on");
        assert!(attended.running.is_some(), "signalled: {signalled}");
    }
}

/// The turns after one that was refused were written to follow it.
#[tokio::test]
async fn a_commands_turns_stop_at_the_one_that_is_refused() {
    let tree = crate::agents::fake::FakeTree::of([]);
    *tree.refuses.lock().expect("ok") = Some("no".to_owned());
    let mut session: Arc<dyn SessionHandle> = tree;
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().placed = true;
    attended.send_placed(Outgoing::Turns {
        turns: vec!["one".to_owned(), "two".to_owned()],
        line: "/both".to_owned(),
    });
    let said = texts(&attended.shared);
    let refused = said.iter().filter(|text| *text == "Invalid: no").count();
    assert_eq!(refused, 1, "{said:?}");
    assert_eq!(attended.shared.app().input.text(), "/both");
}

/// Nobody answers, so the command hears so and the surface ends.
#[tokio::test(start_paused = true)]
async fn leaving_ends_a_command_that_waits_for_an_answer() {
    for step in [Step::Pick("Which?"), Step::Ask("Which?")] {
        let (desk, go) = doing(&[step, Step::Pick("Again?"), Step::Ask("More?")], false).await;
        go.notify_one();
        desk.shows("Which?").await;
        desk.signals.raise();
        assert_eq!(within(desk.ends()).await, Ok(3));
    }
}

/// `/diff` shows the command that changed a file in `/inspect`: the person typed no line for
/// that, so there is none in the conversation or to recall, and what went wrong is said on
/// the screen that has the keys.
#[tokio::test]
async fn a_command_shown_from_the_diff_screen_leaves_no_line() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended(&mut session, Signals::none());
    {
        let app = &mut *attended.shared.app();
        app.diff = Some(crate::diff::Screen::new(app, None));
    }
    attended
        .act(Action::Inspect("call_1".to_owned()))
        .await
        .expect("asked");
    assert_eq!(
        texts(&attended.shared),
        ["there is no /inspect"],
        "this build has no such command"
    );
    let app = &mut *attended.shared.app();
    assert!(app.history.entries().is_empty(), "nothing to recall");
    let screen = app.diff.as_ref().expect("the screen is still up");
    assert!(screen.said().contains("there is no /inspect"));
}

/// While the machine cannot be reached a command still goes, and the next one waits for it as
/// it does at any other time. What the first comes to is its own.
#[tokio::test]
async fn a_second_command_waits_for_the_first_also_while_the_session_is_cut_off() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended(&mut session, Signals::none());
    let (go, ran) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)));
    attended.shared.replace_slash_commands(vec![
        entry(Stands {
            go: Arc::clone(&go),
            comes_to: Outcome::Fails,
            cancellable: false,
        }),
        entry(Runs(Arc::clone(&ran))),
    ]);
    let now = std::time::Instant::now();
    attended.shared.app().cut_off = Some(crate::cut_off::CutOff::new("box".to_owned(), now));
    attended.run_slash("/stand".to_owned());
    assert!(!attended.release().await.expect("goes on"));
    assert!(attended.shared.app().waiting.takes());
    attended.run_slash("/runs".to_owned());
    go.notify_one();
    ends(&mut attended).await;
    let said = texts(&attended.shared);
    let back = "1 command was not run because the command above failed; it is back in the prompt";
    assert_eq!(said, ["/stand", "it fell", back]);
    assert!(!ran.load(Ordering::SeqCst), "it was to follow the first");
}

/// What a job came to is not taken for what the one after it did.
#[test]
fn a_result_goes_to_its_own_job() {
    let mut running = Running {
        id: JobId(2),
        job: Job::Place(None),
        since: Instant::now(),
        stop: None,
        ran: None,
    };
    running.came_to(JobId(1), Ran::Stopped);
    assert!(!running.is_over());
    running.came_to(JobId(2), Ran::Stopped);
    assert!(running.is_over());
}

/// Nothing more need be sent for that: a while is enough.
#[tokio::test(start_paused = true)]
async fn a_session_that_ends_much_later_did_not_go_with_the_command() {
    for (later, code) in [(false, 1), (true, 0)] {
        let (desk, go) = doing(&[Step::Fail], false).await;
        go.notify_one();
        desk.until("over", |desk| !desk.shared.app().running).await;
        if later {
            tokio::time::sleep(SETTLE * 2).await;
        }
        desk.host.session().falls_silent();
        assert_eq!(within(desk.ends()).await, Ok(code), "later: {later}");
    }
}

/// The page is for every command, also for one that the surface answers by itself.
#[tokio::test]
async fn a_help_flag_after_a_subcommand_does_not_run_it() {
    let app = App::new("a/model".to_owned(), crate::history::History::at(None));
    let sessions = Arc::new(Where::default()) as Arc<dyn servo_agent_plugin_sdk::Sessions>;
    let library = crate::sessions::fake::FakeLibrary::of([], []);
    let host = servo_agent_plugin_sdk::FrontendHost::new(sessions).with_library(library as _);
    let shared = Arc::new(Shared::detached_with(app, host));
    let mut session = Taking::named("s") as Arc<dyn SessionHandle>;
    shared.replace_slash_commands(crate::commands::builtins());
    for line in ["/sessions search --help", "/resume search -h"] {
        slash(&shared, &mut session, line).await;
        let said = texts(&shared);
        let page = said.last().expect("a page");
        assert!(page.starts_with("**`/sessions search"), "{line}: {page}");
        assert!(shared.app().sessions.is_none());
    }
}
