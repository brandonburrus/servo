use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use servo_agent_plugin_sdk::protocol::{RunOfWorkflow, WorkflowState};
use servo_agent_plugin_sdk::{
    AssistantBlock, CommittedPayload, FinishReason, MsgId, ReqId, RunStep, SessionHandle, TurnId,
    TurnReason, Usage, WorkflowEntries, WorkflowLimits, WorkflowStepKind, WorkflowStepState,
};

use super::fake::{FakeTree, agent, event, frame, said};
use super::*;
use crate::app::{Action, Block};
use crate::keymap::Key;

/// A surface with the screen up over a session's agents, driven as the loop drives
/// it, with the clock stopped at an hour, two minutes, and three seconds.
struct Surface {
    app: App,
    watch: Watch,
    session: Arc<dyn SessionHandle>,
}

const NOW: u64 = 3_723_000;

/// What has the keyboard.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    List,
    Asks,
    Open,
}

impl Surface {
    /// The screen once the first list has arrived.
    async fn over(tree: &Arc<FakeTree>) -> Self {
        let mut app = App::new("a/model".to_owned(), History::at(None));
        let mut screen = Screen::new(&app, Vec::new());
        screen.now_ms = NOW;
        app.agents = Some(screen);
        app.cwd = "~/src/servo".to_owned();
        app.branch = Some("main".to_owned());
        let mut surface = Self {
            app,
            watch: Watch::default(),
            session: Arc::clone(tree) as Arc<dyn SessionHandle>,
        };
        surface.turn().await;
        surface
    }

    /// One pass of the loop: wait for whatever is next, and put it on the screen.
    async fn turn(&mut self) -> bool {
        self.watch.follow(&self.app, &self.session, None);
        let news = tokio::time::timeout(std::time::Duration::from_secs(5), self.watch.next())
            .await
            .expect("something is waited for");
        let changed = self.watch.heard(&mut self.app, news);
        if let Some(screen) = &mut self.app.agents {
            screen.now_ms = NOW;
        }
        changed
    }

    /// Passes of the loop until the frame shows `text`.
    async fn until(&mut self, text: &str) -> String {
        for _ in 0..32 {
            let frame = self.frame(80, 24);
            if frame.contains(text) {
                return frame;
            }
            self.turn().await;
        }
        panic!("never drew {text:?}:\n{}", self.frame(80, 24));
    }

    fn press(&mut self, code: KeyCode) {
        self.chord(code, KeyModifiers::NONE);
    }

    /// Press a key at what a terminal with room for both sides shows.
    fn chord(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.frame(120, 24);
        self.app.caught_up();
        if let Action::Agents(ask) = self.app.key(KeyEvent::new(code, modifiers)) {
            self.watch.ask(ask, &self.session, None);
        }
    }

    /// Go down to agent `id`.
    fn go_to(&mut self, id: &str) {
        for _ in 0..8 {
            if self.at() == id {
                return;
            }
            self.press(KeyCode::Down);
        }
        panic!("agent {id} is not listed");
    }

    fn type_line(&mut self, text: &str) {
        for ch in text.chars() {
            self.press(KeyCode::Char(ch));
        }
        self.press(KeyCode::Enter);
    }

    fn screen(&self) -> &Screen {
        self.app.agents.as_ref().expect("the screen is up")
    }

    fn mode(&self) -> Mode {
        match self.screen().list() {
            None => Mode::Open,
            Some(list) if list.question().is_some() => Mode::Asks,
            Some(_) => Mode::List,
        }
    }

    /// The agent the cursor is on.
    fn at(&self) -> &str {
        &self.screen().selected().expect("on an agent").id
    }

    /// The whole surface as it is drawn.
    fn frame(&mut self, width: u16, height: u16) -> String {
        frame(&mut self.app, width, height)
    }
}

/// A tree three deep, with one of every mark.
fn tree() -> Arc<FakeTree> {
    FakeTree::of([
        agent("1", "reviewer", AgentState::Running)
            .with_requests(12)
            .with_started_at_ms(NOW - 80_000)
            .with_activity(Some("Reading the parser".to_owned()))
            .with_read_only(true)
            .with_enforced(false),
        agent("1.1", "lexer", AgentState::Finished)
            .with_requests(3)
            .with_started_at_ms(NOW - 60_000)
            .with_ended_at_ms(Some(NOW - 20_000)),
        agent("1.1.1", "tokens", AgentState::Queued).with_started_at_ms(NOW - 1_000),
        agent("2", "docs", AgentState::Failed)
            .with_requests(1)
            .with_ended_at_ms(Some(3_723_000))
            .with_reason(Some("the provider refused the request".to_owned()))
            .with_branch(Some("agents/docs".to_owned())),
    ])
}

fn replied(seq: u64, text: &str) -> Event {
    event(
        seq,
        CommittedPayload::ModelResponse {
            req_id: ReqId::from(format!("r{seq}")),
            msg_id: MsgId::from(format!("a{seq}")),
            blocks: vec![AssistantBlock::text(text.to_owned())],
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(1, 1, None, None),
            latency_ms: 1,
            thought_ms: None,
            reply_blob: None,
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        },
    )
}

fn started(seq: u64) -> Event {
    event(
        seq,
        CommittedPayload::TurnStarted {
            turn_id: TurnId::new("t"),
        },
    )
}

fn finished(seq: u64) -> Event {
    event(
        seq,
        CommittedPayload::TurnFinished {
            turn_id: TurnId::new("t"),
            reason: TurnReason::Completed,
            stopped_by: None,
        },
    )
}

/// A tree whose first agent has said something and is still in its turn.
fn talking() -> Arc<FakeTree> {
    let tree = tree();
    let agent = tree.get("1");
    agent.commit(started(1));
    agent.commit(said(2, "review the parser"));
    agent.commit(replied(3, "I am reading it now."));
    tree
}

#[tokio::test(start_paused = true)]
async fn the_list_shows_every_agent_under_the_one_that_started_it() {
    let mut surface = Surface::over(&tree()).await;
    insta::assert_snapshot!(surface.frame(80, 24));
}

#[tokio::test(start_paused = true)]
async fn the_list_stays_in_its_box_at_any_size() {
    let mut surface = Surface::over(&tree()).await;
    insta::assert_snapshot!(surface.frame(48, 14));
    for (width, height) in [(130, 30), (30, 10), (14, 8), (12, 5), (1, 1)] {
        let frame = surface.frame(width, height);
        for row in frame.lines() {
            assert!(
                list::cells(row) <= usize::from(width),
                "{width}x{height}: {row:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_session_with_no_agents_says_how_one_starts() {
    let mut surface = Surface::over(&FakeTree::of([])).await;
    let frame = surface.frame(80, 24);
    assert!(frame.contains("No agents yet."), "{frame}");
    assert!(frame.contains("/agents start"), "{frame}");
    // Nothing is there to open or stop, and Esc still leaves.
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Char('x'));
    assert_eq!(surface.mode(), Mode::List);
    surface.press(KeyCode::Esc);
    assert!(surface.app.agents.is_none());
}

#[tokio::test(start_paused = true)]
async fn agents_that_cannot_be_listed_say_why() {
    let tree = FakeTree::of([]);
    *tree.unlisted.lock().unwrap() = Some("the log is gone".to_owned());
    let mut surface = Surface::over(&tree).await;
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("The agents could not be read: the log is gone"),
        "{frame}"
    );
    *tree.unlisted.lock().unwrap() = None;
    tree.add(agent("1", "late", AgentState::Running));
    surface.until("late").await;
}

/// The list is read again while it is up, and asks for a frame only when a row says
/// something else than it did.
#[tokio::test(start_paused = true)]
async fn the_list_keeps_itself_current_and_draws_only_what_changed() {
    let tree = tree();
    let mut surface = Surface::over(&tree).await;
    assert!(!surface.turn().await, "nothing happened");

    tree.get("1").info.lock().unwrap().activity = Some("Running the tests".to_owned());
    assert!(surface.turn().await);
    assert!(surface.frame(120, 24).contains("Running the tests"));

    // An age is drawn again only once it says something else: 80 seconds are a minute.
    let screen = surface.app.agents.as_mut().unwrap();
    assert!(!screen.spin(NOW + 400));
    tree.get("1.1.1").end(AgentState::Finished);
    surface.turn().await;
    let screen = surface.app.agents.as_mut().unwrap();
    screen.spin(NOW + 60_000);
    assert!(!screen.spin(NOW + 61_000), "every age is in minutes");
    assert!(screen.spin(NOW + 120_000));
}

/// The cursor is on an agent and not on a row: one started above it does not move
/// what the next key acts on.
#[tokio::test(start_paused = true)]
async fn the_cursor_stays_on_its_agent_when_the_list_grows() {
    let tree = FakeTree::of([
        agent("1", "first", AgentState::Finished),
        agent("2", "second", AgentState::Running),
    ]);
    let mut surface = Surface::over(&tree).await;
    assert_eq!(surface.at(), "2", "the ones at work are first");
    surface.press(KeyCode::Down);
    assert_eq!(surface.at(), "1");

    tree.add(agent("3", "third", AgentState::Running));
    surface.until("third").await;
    assert_eq!(surface.at(), "1");
    surface.press(KeyCode::Char('j'));
    assert_eq!(surface.at(), "3", "the list wraps");
}

/// A session in a process of its own can answer the first two times from before the newest
/// agent. The list still opens on its first row, and stays put from the next list on.
#[tokio::test(start_paused = true)]
async fn the_list_opens_on_its_first_row_when_the_first_answers_were_old() {
    let tree = FakeTree::of([agent("1", "first", AgentState::Running)]);
    let mut surface = Surface::over(&tree).await;
    surface.turn().await;
    tree.add(agent("2", "second", AgentState::Running));
    surface.until("second").await;
    assert_eq!(surface.at(), "2");

    tree.add(agent("3", "third", AgentState::Running));
    surface.until("third").await;
    assert_eq!(surface.at(), "2");
}

#[tokio::test(start_paused = true)]
async fn a_list_longer_than_the_box_scrolls_with_the_cursor() {
    let many = (1..=30).map(|n| {
        let id = n.to_string();
        agent(&id, &format!("worker {n}."), AgentState::Running)
    });
    let mut surface = Surface::over(&FakeTree::of(many)).await;
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("worker 30.") && frame.contains("1 of 30"),
        "{frame}"
    );
    surface.press(KeyCode::Up);
    let frame = surface.frame(80, 24);
    assert!(frame.contains("worker 1."), "{frame}");
    assert!(!frame.contains("worker 30."), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn enter_opens_the_live_conversation_of_an_agent() {
    let tree = talking();
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    assert_eq!(surface.mode(), Mode::Open);
    surface.until("I am reading it now.").await;
    // The rest arrives as it happens, once each.
    tree.get("1").commit(replied(4, "It has two bugs."));
    let frame = surface.until("It has two bugs.").await;
    assert_eq!(frame.matches("I am reading it now.").count(), 1, "{frame}");
    let opened = surface
        .app
        .agents
        .as_mut()
        .unwrap()
        .opened
        .as_mut()
        .unwrap();
    opened.app.turn_since = None;
    opened.app.turn_ms = None;
    insta::assert_snapshot!(surface.frame(80, 24));
}

/// The box is the session's own surface in miniature, so it holds at any size.
#[tokio::test(start_paused = true)]
async fn a_conversation_fits_a_narrow_terminal() {
    let mut surface = Surface::over(&talking()).await;
    surface.press(KeyCode::Enter);
    surface.until("I am reading it now.").await;
    for (width, height) in [(48, 14), (24, 12), (12, 9), (80, 5)] {
        let frame = surface.frame(width, height);
        for row in frame.lines() {
            assert!(
                list::cells(row) <= usize::from(width),
                "{width}x{height}: {row:?}"
            );
        }
    }
    let frame = surface.frame(48, 14);
    assert!(frame.contains("Agents \u{203a} reviewer"), "{frame}");
    assert!(frame.contains("I am reading it now."), "{frame}");
}

/// An agent that ends while its conversation is open keeps it, with the words it
/// ended on, and says what a message would do now.
#[tokio::test(start_paused = true)]
async fn an_agent_that_ends_while_it_is_read_keeps_its_conversation() {
    let tree = talking();
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    surface.until("I am reading it now.").await;

    let agent = tree.get("1");
    agent.commit(replied(4, "Done: two bugs."));
    agent.commit(finished(5));
    agent.end(AgentState::Finished);
    let frame = surface.until("A message puts it back to work").await;
    assert!(frame.contains("Done: two bugs."), "{frame}");
    assert_eq!(frame.matches("Done: two bugs.").count(), 1, "{frame}");

    // The message starts it again, and what it says next is followed.
    surface.type_line("fix them");
    surface.until("reviewer works again, on your message").await;
    assert_eq!(*agent.sent.lock().unwrap(), ["fix them"]);
    for _ in 0..4 {
        surface.turn().await;
    }
    agent.commit(started(6));
    agent.commit(replied(7, "Fixed."));
    surface.until("Fixed.").await;
}

/// One cut off in the middle of a turn has nothing running any more.
#[tokio::test(start_paused = true)]
async fn an_interrupted_agent_is_not_drawn_as_working() {
    let tree = talking();
    tree.get("1").end(AgentState::Interrupted);
    let mut surface = Surface::over(&tree).await;
    surface.go_to("1");
    surface.press(KeyCode::Enter);
    let frame = surface.until("I am reading it now.").await;
    assert!(frame.contains("A message puts it back to work"), "{frame}");
    assert!(!frame.contains("Working"), "{frame}");
}

/// Nobody would read what it answers, so core refuses the message.
#[tokio::test(start_paused = true)]
async fn an_agent_whose_own_starter_has_ended_says_which_one_goes_first() {
    let tree = FakeTree::of([
        agent("3", "lead", AgentState::Finished),
        agent("3.1", "helper", AgentState::Finished),
    ]);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface
        .until("A message is refused until lead goes on")
        .await;
}

/// A log that is gone is said once, and is asked for again when the agent changes.
#[tokio::test(start_paused = true)]
async fn a_conversation_that_cannot_be_read_says_why() {
    let tree = FakeTree::of([agent("1", "lost", AgentState::Failed)]);
    let agent = tree.get("1");
    agent.commit(said(1, "find it"));
    *agent.unread.lock().unwrap() = Some("the log is gone".to_owned());
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    surface
        .until("The conversation could not be read: the log is gone")
        .await;
    assert!(!surface.turn().await, "and not again while nothing changed");

    *agent.unread.lock().unwrap() = None;
    agent.info.lock().unwrap().state = AgentState::Running;
    surface.until("find it").await;
}

/// An agent waiting for a slot has no session, and is watched once it has one.
#[tokio::test(start_paused = true)]
async fn a_queued_agent_is_watched_once_it_starts() {
    let tree = FakeTree::of([agent("1", "late", AgentState::Queued)]);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    surface
        .until("A message is added to its task, which waits for a slot: the task of late")
        .await;
    surface.type_line("and the tests");
    surface.until("Added to the task late waits to start").await;

    let agent = tree.get("1");
    agent.info.lock().unwrap().state = AgentState::Running;
    agent.commit(started(1));
    agent.commit(replied(2, "On it."));
    surface.until("On it.").await;
}

#[tokio::test(start_paused = true)]
async fn a_message_to_a_working_agent_says_it_was_delivered() {
    let tree = talking();
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    surface.until("I am reading it now.").await;
    // Nothing typed is nothing to send.
    surface.press(KeyCode::Enter);
    surface.type_line("/look at @src too");
    let frame = surface
        .until("Delivered: reviewer reads it before its next request")
        .await;
    assert!(frame.contains("│ "), "{frame}");
    assert_eq!(
        *tree.get("1").sent.lock().unwrap(),
        ["/look at @src too"],
        "what the session would read as its own is text to an agent"
    );
    assert!(
        surface.app.blocks.is_empty(),
        "nothing was sent to the session itself"
    );

    // Once the agent has read it, it is in the conversation and no longer on its way.
    tree.get("1").commit(said(4, "/look at @src too"));
    let frame = surface.until("◆ /look at @src too").await;
    assert!(!frame.contains("Delivered"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_refused_message_says_why_and_comes_back_to_the_field() {
    let tree = talking();
    tree.get("1").end(AgentState::Limited);
    tree.get("1").info.lock().unwrap().reason = Some("5 of 5 requests used".to_owned());
    *tree.get("1").refuses.lock().unwrap() = Some("its limit of 5 requests still holds".to_owned());
    let mut surface = Surface::over(&tree).await;
    surface.go_to("1");
    surface.press(KeyCode::Enter);
    surface
        .until("A message is refused while its limit holds: 5 of 5 requests used")
        .await;
    surface.type_line("go on");
    let frame = surface
        .until("Not sent: its limit of 5 requests still holds")
        .await;
    assert!(frame.contains("│ go on"), "the line is back: {frame}");

    // It goes ahead of a line written meanwhile, which goes on where it was.
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Char('?'));
    surface.until("Not sent").await;
    surface.press(KeyCode::Char('!'));
    let opened = surface.screen().opened.as_ref().unwrap();
    assert_eq!(opened.app.input.text(), "go on\n?!");
}

#[tokio::test(start_paused = true)]
async fn a_message_refused_after_its_conversation_was_left_is_quoted() {
    let tree = talking();
    *tree.get("1").refuses.lock().unwrap() = Some("it is open somewhere else".to_owned());
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    surface.type_line("hello");
    surface.press(KeyCode::Esc);
    surface
        .until("Not sent to reviewer: it is open somewhere else. You wrote: hello")
        .await;
}

/// What was asked goes on when the screen closes, and only a refusal is worth a
/// line in the transcript then.
#[tokio::test(start_paused = true)]
async fn a_refusal_after_the_screen_closed_is_said_in_the_transcript() {
    let tree = talking();
    *tree.get("1").refuses.lock().unwrap() = Some("it is open somewhere else".to_owned());
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Enter);
    surface.type_line("hello");
    surface.chord(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(surface.app.agents.is_none(), "Ctrl+C closes both levels");
    assert!(surface.turn().await);
    let Some(Block::Failure { problem, hint }) = surface.app.blocks.last() else {
        panic!("the refusal is said");
    };
    assert_eq!(
        problem,
        "the message to agent 1 was not sent (\"hello\"): it is open somewhere else"
    );
    assert!(!hint.is_empty());

    let accepted = FakeTree::of([agent("1", "a", AgentState::Running)]);
    let mut surface = Surface::over(&accepted).await;
    surface.press(KeyCode::Char('x'));
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Esc);
    assert!(!surface.turn().await, "a stop that worked needs no line");
    assert!(surface.app.blocks.is_empty());
}

#[tokio::test(start_paused = true)]
async fn stopping_asks_first_and_does_not_hold_the_screen() {
    let tree = tree();
    let agent = tree.get("1");
    agent.stops.send_replace(false);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Char('x'));
    assert_eq!(surface.mode(), Mode::Asks);
    insta::assert_snapshot!(surface.frame(120, 24));

    // It starts on keeping the agent.
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    assert!(surface.frame(120, 24).contains("Stopping reviewer"));
    // It takes its time, and the list goes on meanwhile.
    tree.get("1.1.1").info.lock().unwrap().state = AgentState::Running;
    assert!(surface.turn().await);
    surface.press(KeyCode::Down);
    assert_ne!(surface.at(), "1");

    agent.stops.send_replace(true);
    surface.until("Stopped reviewer").await;
    assert!(!tree.get("1").info.lock().unwrap().state.is_live());
}

#[tokio::test(start_paused = true)]
async fn the_wheel_moves_the_cursor_between_the_ends_and_not_during_a_question() {
    let mut surface = Surface::over(&FakeTree::of([
        agent("2", "one", AgentState::Running),
        agent("1", "two", AgentState::Running),
    ]))
    .await;
    let notch = |surface: &mut Surface, kind| {
        let moved = surface.app.wheel(&MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert!(moved);
        surface.at().to_owned()
    };
    let (up, down) = (MouseEventKind::ScrollUp, MouseEventKind::ScrollDown);
    surface.frame(120, 24);
    assert_eq!(notch(&mut surface, up), "2");
    assert_eq!(notch(&mut surface, down), "1");
    assert_eq!(notch(&mut surface, down), "1");

    surface.press(KeyCode::Char('x'));
    assert_eq!(notch(&mut surface, up), "1");
}

/// The last word went to the agent, so nothing claims to have stopped it.
#[tokio::test(start_paused = true)]
async fn an_agent_that_finished_before_the_stop_reached_it_was_not_stopped() {
    let tree = FakeTree::of([agent("1", "quick", AgentState::Running)]);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Char('x'));
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    tree.get("1").end(AgentState::Finished);
    surface.until("quick ended by itself").await;
}

#[tokio::test(start_paused = true)]
async fn a_stop_that_is_not_meant_stops_nothing() {
    let tree = FakeTree::of([agent("1", "one", AgentState::Running)]);
    let mut surface = Surface::over(&tree).await;
    // The first answer keeps it, so a second press of a key says nothing.
    for leave in [KeyCode::Esc, KeyCode::Enter] {
        surface.press(KeyCode::Char('x'));
        assert_eq!(surface.mode(), Mode::Asks);
        surface.press(leave);
        assert_eq!(surface.mode(), Mode::List);
    }
    // Keys that came before the question was on screen were not typed at it.
    surface.press(KeyCode::Char('x'));
    let early = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    surface.app.key(early);
    surface.press(KeyCode::Enter);
    surface.turn().await;
    assert!(tree.get("1").info.lock().unwrap().state.is_live());
}

#[tokio::test(start_paused = true)]
async fn only_an_agent_at_work_can_be_stopped() {
    let tree = FakeTree::of([
        agent("1", "done", AgentState::Finished),
        agent("2", "stuck", AgentState::Running),
        agent("3", "quick", AgentState::Running),
    ]);
    let mut surface = Surface::over(&tree).await;
    surface.press(KeyCode::Up);
    surface.press(KeyCode::Char('x'));
    let frame = surface.frame(120, 24);
    assert!(frame.contains("done has already ended"), "{frame}");

    // One that ends while the question stands takes the question with it.
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Char('x'));
    assert_eq!(surface.mode(), Mode::Asks);
    tree.get("3").end(AgentState::Finished);
    surface.until("quick ended by itself").await;
    assert_eq!(surface.mode(), Mode::List);

    // A stop the session cannot carry out says why.
    *tree.get("2").refuses.lock().unwrap() = Some("it would not die".to_owned());
    surface.press(KeyCode::Home);
    surface.press(KeyCode::Char('x'));
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface
        .until("stuck could not be stopped: it would not die")
        .await;
}

/// Esc goes back a level at a time, and Ctrl+C throws a line away before it leaves.
#[tokio::test(start_paused = true)]
async fn escape_goes_back_a_level_and_then_closes() {
    let mut surface = Surface::over(&talking()).await;
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Char('x'));
    assert_eq!(surface.mode(), Mode::Open, "a letter is text here");
    surface.chord(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(surface.mode(), Mode::Open, "the line went first");
    surface.press(KeyCode::Esc);
    assert_eq!(surface.mode(), Mode::List);
    surface.press(KeyCode::Esc);
    assert!(surface.app.agents.is_none());

    // The next thing to read is the session's own, with nothing left over.
    surface.watch.follow(&surface.app, &surface.session, None);
    assert!(
        futures::FutureExt::now_or_never(surface.watch.next()).is_none(),
        "a closed screen waits for nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn an_open_conversation_scrolls_folds_and_takes_a_paste() {
    let tree = talking();
    let agent = tree.get("1");
    for seq in 4..40 {
        agent.commit(replied(seq, &format!("line {seq}")));
    }
    let mut surface = Surface::over(&tree).await;
    surface.app.paste("lost on a list");
    surface.press(KeyCode::Enter);
    surface.until("line 39").await;
    surface.press(KeyCode::PageUp);
    assert!(!surface.frame(80, 24).contains("line 39"));
    surface.chord(KeyCode::End, KeyModifiers::CONTROL);
    assert!(surface.frame(80, 24).contains("line 39"));
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 0,
        row: 0,
        modifiers: KeyModifiers::NONE,
    };
    assert!(surface.app.wheel(&wheel));
    assert!(!surface.frame(80, 24).contains("line 39"));
    // The question about leaving goes over the conversation, and takes the wheel.
    let read = |surface: &Surface| surface.screen().opened.as_ref().expect("open").app.scroll;
    let at = read(&surface);
    surface.app.leaving = Some(crate::leaving::Leaving::new(
        crate::leaving::Going::default(),
    ));
    surface.app.wheel(&wheel);
    assert_eq!(read(&surface), at);
    surface.app.leaving = None;

    surface.app.paste("pasted words");
    assert!(surface.frame(80, 24).contains("pasted words"));
    // The editor belongs to the session's own line.
    surface.chord(KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert_eq!(surface.mode(), Mode::Open);
}

/// The field of a conversation has vim editing when the prompt does. They share
/// one register, and each has a mode of its own.
#[tokio::test(start_paused = true)]
async fn a_conversation_has_vim_editing_and_the_prompts_register() {
    let tree = talking();
    let mut app = App::new("test/model".to_owned(), History::at(None));
    app.edit_as(servo_agent_plugin_sdk::EditingMode::Vim);
    for ch in "from the prompt".chars() {
        app.key(KeyEvent::from(KeyCode::Char(ch)));
    }
    app.key(KeyEvent::from(KeyCode::Esc));
    for ch in "0dw".chars() {
        app.key(KeyEvent::from(KeyCode::Char(ch)));
    }
    app.agents = Some(Screen::new(&app, Vec::new()));
    app.cwd = "~/servo".to_owned();
    let mut surface = Surface {
        app,
        watch: Watch::default(),
        session: Arc::clone(&tree) as Arc<dyn SessionHandle>,
    };
    surface.turn().await;
    let text = |surface: &Surface| surface.screen().field().expect("open").text().to_owned();

    surface.press(KeyCode::Enter);
    assert_eq!(surface.app.editing_label(), Some("INSERT"));
    for ch in "go ".chars() {
        surface.press(KeyCode::Char(ch));
    }
    surface.press(KeyCode::Esc);
    assert_eq!(
        surface.mode(),
        Mode::Open,
        "Esc left INSERT and not the conversation"
    );
    assert_eq!(surface.app.editing_label(), Some("NORMAL"));
    surface.press(KeyCode::Char('p'));
    assert_eq!(text(&surface), "go from ");
    // An unfinished command takes one press, and the next goes back.
    surface.press(KeyCode::Char('d'));
    surface.press(KeyCode::Esc);
    assert_eq!(surface.mode(), Mode::Open);
    surface.press(KeyCode::Char('x'));
    surface.press(KeyCode::Esc);
    assert_eq!(surface.mode(), Mode::List);
    surface.press(KeyCode::Esc);
    assert!(surface.app.agents.is_none());

    // The space that was cut there is what the prompt puts.
    assert_eq!(surface.app.editing_label(), Some("NORMAL"));
    assert_eq!(surface.app.input.text(), "the prompt");
    surface.press(KeyCode::Char('p'));
    assert_eq!(surface.app.input.text(), "t he prompt");
}

/// Where the details have no room beside the list, the keys that scroll the transcript
/// move through it.
#[tokio::test(start_paused = true)]
async fn the_scroll_keys_move_through_the_list() {
    let tree = FakeTree::of(
        (1..=40).map(|at| agent(&at.to_string(), &format!("a{at}"), AgentState::Running)),
    );
    let mut surface = Surface::over(&tree).await;
    let mut to = |code, modifiers| -> usize {
        surface.frame(80, 24);
        surface.app.key(KeyEvent::new(code, modifiers));
        41 - surface.at().parse::<usize>().expect("a number")
    };
    let (ctrl, none) = (KeyModifiers::CONTROL, KeyModifiers::NONE);
    let page = to(KeyCode::PageDown, none);
    assert!(page > 5, "{page}");
    assert_eq!(to(KeyCode::PageUp, none), 1);
    let half = to(KeyCode::Char('d'), ctrl);
    assert!(half > 1 && half < page, "{half} of {page}");
    assert_eq!(to(KeyCode::Char('u'), ctrl), 1);
    let line = ctrl | KeyModifiers::SHIFT;
    assert_eq!(to(KeyCode::Down, line), 2);
    assert_eq!(to(KeyCode::End, ctrl), 40);
    assert_eq!(to(KeyCode::Down, line), 40, "scrolling does not wrap");
    assert_eq!(to(KeyCode::Home, ctrl), 1);
}

fn reviewer() -> HelpEntry {
    HelpEntry::new("reviewer", "Reviews a change and changes nothing.")
        .with_fact("Model", "the same as your session")
        .with_insert("/agents start --agent reviewer ")
}

/// Agents a person set up are below the others, and one is started where it is.
#[tokio::test(start_paused = true)]
async fn an_agent_a_person_set_up_is_started_from_the_list() {
    let tree = FakeTree::of([agent("1", "docs", AgentState::Finished)]);
    let mut surface = Surface::over(&tree).await;
    let mut screen = Screen::new(&surface.app, vec![reviewer()]);
    screen.now_ms = NOW;
    surface.app.agents = Some(screen);
    surface.watch = Watch::default();
    surface.turn().await;

    surface.press(KeyCode::Up);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("You can start"), "{frame}");
    assert!(frame.contains("Reviews a change"), "{frame}");
    surface.press(KeyCode::Enter);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("What should the reviewer do?"), "{frame}");
    assert!(frame.contains("Its task, in your words"), "{frame}");
    surface.press(KeyCode::Enter);
    assert!(surface.frame(120, 24).contains("Give it a task"));

    surface.app.caught_up();
    surface.app.paste("check the parser");
    let ask = surface
        .app
        .key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let Action::Agents(Ask::Start { name, line }) = ask else {
        panic!("it starts one");
    };
    assert_eq!(line, "/agents start --agent reviewer check the parser");
    let started = tree.clone();
    surface.watch.starts(
        name,
        Box::pin(async move {
            started.add(agent("2", "reviewer", AgentState::Running));
            Ok("Started agent 2 (reviewer)".to_owned())
        }),
    );
    surface.until("Started agent 2 (reviewer)").await;
    // The person is on it once it is there.
    for _ in 0..4 {
        surface.turn().await;
    }
    assert_eq!(surface.at(), "2");
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_was_not_started_says_why() {
    let mut surface = Surface::over(&tree()).await;
    let refused = async { Err(Error::Invalid("4 agents run already".to_owned())) };
    surface
        .watch
        .starts("reviewer".to_owned(), Box::pin(refused));
    surface
        .until("The reviewer was not started: 4 agents run already")
        .await;
}

/// What an agent said last stands beside it, read when the cursor comes to it.
#[tokio::test(start_paused = true)]
async fn an_agent_that_has_ended_shows_its_answer() {
    let tree = FakeTree::of([agent("1", "tester", AgentState::Finished)]);
    tree.get("1").commit(replied(1, "All three tests pass."));
    let mut surface = Surface::over(&tree).await;
    surface.turn().await;
    let frame = surface.frame(120, 24);
    assert!(frame.contains("Its answer"), "{frame}");
    assert!(frame.contains("All three tests pass."), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_slash_finds_an_agent_by_what_it_was_asked() {
    let mut surface = Surface::over(&tree()).await;
    for ch in "/task of docs".chars() {
        surface.press(KeyCode::Char(ch));
    }
    assert_eq!(surface.at(), "2");
    let frame = surface.frame(120, 24);
    assert!(!frame.contains("lexer"), "{frame}");
    surface.press(KeyCode::Esc);
    assert!(surface.frame(120, 24).contains("lexer"));
}

/// A click on the row under the cursor is what `Enter` is.
#[tokio::test(start_paused = true)]
async fn a_click_goes_to_a_row_and_then_opens_it() {
    let mut surface = Surface::over(&tree()).await;
    let frame = surface.frame(120, 24);
    let row = frame.lines().position(|line| line.contains("tokens"));
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 6,
        row: row.expect("it is listed") as u16,
        modifiers: KeyModifiers::NONE,
    };
    assert!(surface.app.click(&click).is_some());
    assert_eq!((surface.at(), surface.mode()), ("1.1.1", Mode::List));
    surface.frame(120, 24);
    surface.app.click(&click);
    assert_eq!(surface.mode(), Mode::Open);
}

/// A key a person gave to an action of the list does it here.
#[tokio::test(start_paused = true)]
async fn the_keys_of_the_list_can_be_moved() {
    let mut keys = Keymap::default_keys();
    keys[KeyAction::AgentsStop as usize] = vec![Key::parse("s").unwrap()];
    keys[KeyAction::AgentsNext as usize] = vec![Key::parse("n").unwrap()];
    let mut surface = Surface::over(&tree()).await;
    surface.app.keymap = Arc::new(Keymap::from_keys(keys));
    let mut screen = Screen::new(&surface.app, Vec::new());
    screen.now_ms = NOW;
    surface.app.agents = Some(screen);
    surface.watch = Watch::default();
    surface.turn().await;
    let first = surface.at().to_owned();
    surface.press(KeyCode::Char('n'));
    assert_ne!(surface.at(), first);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("s Stop"), "{frame}");
    surface.press(KeyCode::Char('s'));
    assert_eq!(surface.mode(), Mode::Asks);
}

/// A model's own words fill these rows, and none of them reach the terminal as
/// instructions or take a second row.
#[tokio::test(start_paused = true)]
async fn what_a_model_wrote_is_drawn_as_text_on_one_row() {
    let tree = FakeTree::of([agent("1", "a\u{1b}[2Jb\nc", AgentState::Running)
        .with_activity(Some("line one\nline two\u{202e}".to_owned()))]);
    let mut surface = Surface::over(&tree).await;
    let frame = surface.frame(120, 24);
    assert!(frame.contains("line one line two"), "{frame}");
    assert!(
        !frame.contains(['\u{1b}', '\u{202e}']),
        "nothing acts on the terminal: {frame:?}"
    );
}

/// An approval request takes the keyboard, so the screen steps aside until it is
/// answered and is then where it was.
#[tokio::test(start_paused = true)]
async fn a_question_from_the_session_comes_before_the_screen() {
    let mut surface = Surface::over(&tree()).await;
    surface.press(KeyCode::Down);
    surface.app.question = Some(crate::app::Question::new(
        servo_agent_plugin_sdk::QuestionId::new("q"),
        "Which branch?".to_owned(),
        None,
        Vec::new(),
        false,
        false,
    ));
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Which branch?"), "{frame}");
    assert!(!frame.contains("tokens"), "{frame}");
    surface.press(KeyCode::Esc);
    assert_eq!(surface.at(), "1.1.1");
    assert!(surface.frame(80, 24).contains("tokens"));
}

#[test]
fn the_numbers_of_a_row_read_as_a_person_says_them() {
    let at = |started, ended| {
        lasted(
            &agent("1", "a", AgentState::Finished)
                .with_started_at_ms(started)
                .with_ended_at_ms(ended),
            NOW,
        )
    };
    assert_eq!(at(0, Some(59_900)), "59s");
    assert_eq!(at(0, Some(80_000)), "1m 20s");
    assert_eq!(at(0, None), "1h 02m");
    assert_eq!(at(NOW + 5_000, None), "0s", "a clock that stepped back");
    assert_eq!(cost(0), "$0.00");
    assert_eq!(cost(9_999), "<$0.01");
    assert_eq!(cost(1_234_567), "$1.23");
}

/// A search found what an agent said, so its conversation opens there.
#[tokio::test(start_paused = true)]
async fn the_screen_opens_at_what_an_agent_said() {
    let tree = talking();
    let agent = tree.get("1");
    agent.info.lock().unwrap().session_id = Some(SessionId::new("of agent 1"));
    for at in 4..60 {
        agent.commit(replied(at, &format!("Finding number {at}.")));
    }
    let words = || Words::parse("reading");
    let mut surface = Surface::over(&tree).await;
    let screen = Screen::at(
        &surface.app,
        Vec::new(),
        SessionId::new("of agent 1"),
        Some((3, words())),
    );
    surface.app.agents = Some(screen);
    surface.watch = Watch::default();
    let frame = surface.until("I am reading it now.").await;
    assert!(!frame.contains("Finding number 59."), "{frame}");
    assert!(
        surface.screen().list().is_none(),
        "its conversation is open"
    );

    // Without a place in it, it opens where it is now.
    let agent = SessionId::new("of agent 1");
    surface.app.agents = Some(Screen::at(&surface.app, Vec::new(), agent, None));
    surface.watch = Watch::default();
    surface.until("Finding number 59.").await;
    assert!(surface.screen().list().is_none(), "it is open");

    let gone = SessionId::new("unknown");
    surface.app.agents = Some(Screen::at(&surface.app, Vec::new(), gone, None));
    surface.watch = Watch::default();
    surface.until("That agent is not listed any more").await;

    let screen = Screen::at(
        &surface.app,
        Vec::new(),
        SessionId::new("unknown"),
        Some((3, words())),
    );
    surface.app.agents = Some(screen);
    surface.watch = Watch::default();
    surface.until("is not listed any more").await;
}

/// A command shows one agent over its page, and the page is there again after that.
#[tokio::test(start_paused = true)]
async fn a_command_shows_an_agent_over_its_page() {
    let tree = talking();
    tree.get("1").info.lock().unwrap().session_id = Some(SessionId::new("of agent 1"));
    let mut surface = Surface::over(&tree).await;
    surface.app.agents = None;
    let (heard, _readings) = tokio::sync::mpsc::unbounded_channel();
    surface.app.show_modal(crate::app::modal::Shown::Page {
        id: crate::app::modal::PageId::next(),
        pager: Box::new(Pager::new(
            servo_agent_plugin_sdk::Page::text("Under", "the page"),
            24,
        )),
        heard,
    });
    assert!(surface.frame(80, 24).contains("the page"));

    let mut left = surface.app.open_agent(SessionId::new("of agent 1"));
    surface.watch = Watch::default();
    let frame = surface.until("I am reading it now.").await;
    assert!(!frame.contains("the page"), "{frame}");
    assert!(
        left.try_recv()
            .is_err_and(|why| why == oneshot::error::TryRecvError::Empty)
    );
    surface.press(KeyCode::Esc);
    assert!(surface.app.agents.is_none(), "it does not go to the list");
    assert!(surface.frame(80, 24).contains("the page"));
    assert!(left.await.is_err(), "the command hears of it");

    // It goes with the command, too.
    let _left = surface.app.open_agent(SessionId::new("of agent 1"));
    surface.app.leave_agent();
    assert!(surface.frame(80, 24).contains("the page"));
}

#[tokio::test(start_paused = true)]
async fn a_click_in_an_open_conversation_does_what_it_does_in_the_main_one() {
    let mut surface = Surface::over(&tree()).await;
    surface.press(KeyCode::Enter);
    let written = |surface: &Surface| {
        let app = surface.screen().open_app().expect("it is open");
        app.input.text().to_owned()
    };
    surface.press(KeyCode::Char('b'));
    surface.app.clicks_on("b  ", 80, 24);
    surface.press(KeyCode::Char('a'));
    assert_eq!(written(&surface), "ab");
    surface.app.clicks_on("Back", 80, 24);
    assert_eq!(surface.mode(), Mode::List);
}

/// A run that converts six files, with the agent that found them, one at work, one below
/// that, and an agent of the session's own.
fn converting() -> Arc<FakeTree> {
    let works = |info: AgentInfo, step: &str| {
        info.with_workflow(Some(RunOfWorkflow::new("convert", 1)))
            .with_step(Some(step.to_owned()))
            .with_started_at_ms(NOW - 300_000)
    };
    let tree = FakeTree::of([
        works(agent("1", "Find", AgentState::Finished), "Find"),
        works(
            agent("2", "Rewrite: export.rs", AgentState::Running),
            "Rewrite",
        )
        .with_activity(Some("Writing the handler".to_owned())),
        agent("2.1", "callers", AgentState::Running),
        agent("3", "docs", AgentState::Running),
    ]);
    let step = |name: &str, kind, state| RunStep::new(0, name, kind, state);
    let (agent, ask) = (WorkflowStepKind::Agent, WorkflowStepKind::Ask);
    let waits = WorkflowStepState::Waiting;
    let run = WorkflowRun::new(1, "convert", WorkflowState::Running, NOW - 300_000, 300_000)
        .with_about("Moves handlers to the new API".to_owned())
        .with_cost_micros(Some(1_840_000))
        .with_limits(WorkflowLimits::new().with_cost_micros(Some(10_000_000)))
        .with_steps(vec![
            step("Find", agent, WorkflowStepState::Finished),
            step(
                "Convert",
                WorkflowStepKind::Group,
                WorkflowStepState::Running,
            )
            .with_entries(Some(WorkflowEntries::new(3, 6))),
            step("Approve", ask, waits),
            step("Merge", agent, waits),
        ]);
    *tree.run.lock().unwrap() = Some(run);
    tree
}

#[tokio::test(start_paused = true)]
async fn the_agents_of_a_workflow_stand_under_it() {
    let mut surface = Surface::over(&converting()).await;
    surface.until("3 of 6").await;
    surface.press(KeyCode::Home);
    insta::assert_snapshot!(surface.frame(120, 24));
    surface.press(KeyCode::Down);
    assert_eq!(surface.at(), "2");
    let frame = surface.frame(120, 24);
    assert!(frame.contains("Convert, step Rewrite"), "{frame}");
    surface.press(KeyCode::Down);
    assert_eq!(surface.at(), "2.1");
    let frame = surface.frame(120, 24);
    assert!(frame.contains("Convert"), "{frame}");
}

/// The run has its own page, which Enter goes to, and stopping it asks first.
#[tokio::test(start_paused = true)]
async fn a_workflow_on_the_list_opens_its_page_and_stops() {
    let tree = converting();
    let mut surface = Surface::over(&tree).await;
    surface.until("3 of 6").await;
    surface.press(KeyCode::Home);
    surface.press(KeyCode::Char('x'));
    assert_eq!(surface.mode(), Mode::Asks);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("Stop Convert?"), "{frame}");
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface.until("Convert stopped").await;
    let heard = tree.heard.lock().unwrap().clone();
    assert!(heard.contains(&"stop workflow".to_owned()), "{heard:?}");

    surface.frame(120, 24);
    surface.app.caught_up();
    let opened = surface
        .app
        .key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(opened, Action::Slash(line) if line == "/workflows"));
    assert!(surface.app.agents.is_none());
}
