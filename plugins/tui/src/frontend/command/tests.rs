use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_sdk::{NewSession, SlashCommand, SwitchTo, TurnReason};

use super::*;
use crate::app::{Action, Block};
use crate::frontend::tests::{
    Compacts, Dropped, Goes, Quiet, Taking, Unloadable, Where, attended, attended_on, checkout,
    ends, entry, skill, slash, surface, within,
};
use crate::opening::tests::{Desk, settled, unrun};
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
    let shared = Arc::new(surface(&Arc::new(Where::default()), Some(&dir)));
    shared.replace_slash_commands(vec![entry(Switches { dir: dir.clone() })]);
    let mut session: Arc<dyn SessionHandle> = Taking::working_in("s", Some(dir.clone()));

    slash(&shared, &mut session, "/switch").await;

    assert_eq!(shared.app().branch.as_deref(), Some("feature"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A skill command that submits its loaded instructions, as `/okf` does.
struct Loads(&'static str, &'static str);

#[async_trait]
impl SlashCommand for Loads {
    fn name(&self) -> &str {
        self.0
    }

    fn summary(&self) -> &str {
        "loads a skill"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        assert!(
            args.is_empty(),
            "an inline skill is loaded without arguments"
        );
        services.submit(format!("<skill name=\"{}\">\n{}\n</skill>", self.0, self.1))
    }
}

/// Every inline skill is loaded in the order it was typed, each keeping the
/// instructions its command submitted for the turn built around them.
#[tokio::test]
async fn inline_skills_load_every_skill_in_order() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![
        skill(Loads("okf", "follow the format")),
        skill(Loads("review", "check it twice")),
    ]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let turns = skills_loaded(&shared, &session, &["okf".to_owned(), "review".to_owned()])
        .await
        .expect("both skills load");

    assert_eq!(
        turns,
        [
            "<skill name=\"okf\">\nfollow the format\n</skill>",
            "<skill name=\"review\">\ncheck it twice\n</skill>",
        ]
    );
    assert!(shared.take_submitted().is_empty(), "the turns were taken");
}

/// A skill that fails to load sends nothing, and what an earlier skill had
/// submitted is dropped rather than sent as half a prompt.
#[tokio::test]
async fn an_inline_skill_failure_drops_what_earlier_skills_submitted() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![
        skill(Loads("okf", "follow the format")),
        skill(Unloadable("review")),
    ]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let refused = skills_loaded(&shared, &session, &["okf".to_owned(), "review".to_owned()])
        .await
        .expect_err("the prompt sends nothing");

    assert_eq!(refused.problem, "the skill file is missing");
    assert!(
        shared.take_submitted().is_empty(),
        "the first skill's turn is dropped too"
    );
}

/// Naming a skill this build does not have is refused where the line was
/// typed, with no turn sent.
#[tokio::test]
async fn an_inline_unknown_skill_sends_nothing() {
    let shared = surface(&Arc::new(Where::default()), None);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let refused = skills_loaded(&shared, &session, &["missing".to_owned()])
        .await
        .expect_err("the prompt sends nothing");

    assert_eq!(refused.problem, "there is no /missing");
    assert!(shared.take_submitted().is_empty());
}

/// A skill command that submits nothing cannot answer the prompt, so it is
/// reported rather than sending an empty turn.
#[tokio::test]
async fn an_inline_skill_that_submits_nothing_is_refused() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![entry(Quiet("empty"))]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let refused = skills_loaded(&shared, &session, &["empty".to_owned()])
        .await
        .expect_err("the prompt sends nothing");

    assert_eq!(refused.problem, "/empty loaded but sent nothing to answer");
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
    echo(&shared, "/seen");
    echo(&shared, "/nonesuch");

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

/// Leaving cancels it as a key would, and nobody will see the session it opened.
#[tokio::test]
async fn leaving_while_a_command_can_be_cancelled_closes_the_session_it_opened() {
    let manager = Arc::new(Where::default());
    let shared = Arc::new(surface(&manager, None));
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended_on(shared, &manager, &mut session, Signals::raised());
    stalled(&mut attended).await;
    let left = Arc::clone(&attended.shared);

    assert_eq!(within(attended.leave(None)).await, Ok(3));

    assert_eq!(manager.closed().len(), 2, "that one and the one on screen");
    assert!(left.take_switch().is_none());
}

/// A session that is already open may hold a new worktree, which closing it
/// would leave behind with nothing pointing at it. It is shown instead.
#[tokio::test]
async fn a_command_cancelled_after_it_opened_a_session_shows_that_session() {
    let manager = Arc::new(Where::default());
    let shared = Arc::new(surface(&manager, None));
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended_on(shared, &manager, &mut session, Signals::none());
    stalled(&mut attended).await;

    attended.act(Action::Cancel).await.expect("it is told to");
    let over = within(attended.monitor.calls.next()).await.expect("over");
    attended.land(over);
    // The manager of this test opens sessions that have no log to show.
    assert!(attended.finish().await.is_err());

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
    let shared = Arc::new(surface(&Arc::new(Where::default()), None));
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
        assert_eq!(desk.shared.app().running, !cancellable);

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
