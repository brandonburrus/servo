use servo_agent_plugin_sdk::{
    ApprovalDecision, ApprovalId, AssistantBlock, Attachment, CallId, CommittedPayload, Escalation,
    Event, FinishReason, MsgId, PermissionAnswer, PermissionCause, PermissionId, PermissionItem,
    PermissionMode, PermissionVerdict, SubmitWhileRunning, TurnId, Usage,
};

use super::*;
use crate::agents::fake::{FakeTree, event, said};
use crate::queue::fake::FakeQueue;

fn replied(seq: u64, text: &str) -> Event {
    event(
        seq,
        CommittedPayload::ModelResponse {
            msg_id: MsgId::from(format!("m{seq}")),
            blocks: vec![AssistantBlock::text(text)],
            req_id: "r1".to_owned().into(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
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

/// The session asks whether it may run `line`.
fn asks(id: &str, line: &str) -> CommittedPayload {
    let words = line.split(' ').map(|word| Some(word.to_owned())).collect();
    let cause = PermissionCause::mode(PermissionMode::Manual, None);
    let item = PermissionItem::command(words, PermissionVerdict::Ask, cause)
        .suggesting(line)
        .at(0, line.len());
    CommittedPayload::PermissionRequested {
        permission_id: id.into(),
        call_id: Some(CallId::new("call_1")),
        line: line.to_owned(),
        items: vec![item],
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
        view: None,
    }
}

impl Surface {
    /// The preview of `long`, which runs as `tree` says, once it is read.
    async fn at(tree: &Arc<FakeTree>) -> Self {
        let library = a_day();
        let id = SessionId::new("long");
        library
            .trees
            .lock()
            .expect("not poisoned")
            .insert(id.clone(), Arc::clone(tree));
        *tree.id.lock().expect("not poisoned") = id;
        let mut surface = Self::over(library).await;
        surface.shows("long").await;
        surface
    }

    /// Show the session `id` in place of the list, and wait for it.
    async fn shows(&mut self, id: &str) {
        for _ in 0..16 {
            if self.picked() == id {
                break;
            }
            self.press(KeyCode::Down);
        }
        assert_eq!(self.picked(), id);
        self.press(KeyCode::Right);
        assert!(self.screen().preview.is_some());
        for _ in 0..16 {
            if !self.draws().contains("Reading the session") {
                return;
            }
            self.turn().await;
        }
        panic!("it was never read:\n{}", self.draws());
    }

    /// Draw, as the loop does it: what is on screen is known to the app from then on.
    fn draws(&mut self) -> String {
        self.draws_at(80, 24)
    }

    fn draws_at(&mut self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
        let mut settled = None;
        terminal
            .draw(|frame| settled = Some(crate::view::draw(frame, &View::from(&self.app))))
            .expect("the frame renders");
        self.app.settle(settled.expect("it was drawn"));
        self.app.caught_up();
        self.frame(width, height)
    }

    /// Passes of the loop until the frame shows `text`.
    async fn sees(&mut self, text: &str) -> String {
        for _ in 0..32 {
            let frame = self.draws();
            if frame.contains(text) {
                return frame;
            }
            self.turn().await;
        }
        panic!("never drew {text:?}:\n{}", self.draws());
    }

    /// Leave what is asked on screen for long enough to be read.
    fn stands(&mut self) {
        self.draws();
        let preview = self.app.sessions.as_mut().and_then(|s| s.preview.as_mut());
        preview.expect("it is shown").app_mut().stands();
    }

    fn written(&self) -> &str {
        self.screen().preview().expect("it is shown").input.text()
    }
}

fn talking() -> Arc<FakeTree> {
    let tree = FakeTree::of([]);
    tree.has_logged(vec![
        said(1, "Limit the login route"),
        replied(2, "The limiter counts each address on its own."),
    ]);
    tree
}

#[tokio::test(start_paused = true)]
async fn the_conversation_takes_the_place_of_the_list_and_goes_back_to_it() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    let frame = surface.draws();
    assert!(frame.contains("Rate limiter"), "{frame}");
    assert!(frame.contains("The limiter counts each address"), "{frame}");
    assert!(!frame.contains("Billing export"), "{frame}");
    assert!(!frame.contains("Not running"), "{frame}");
    insta::assert_snapshot!(frame);

    surface.press(KeyCode::Esc);
    let frame = surface.draws();
    assert!(frame.contains("Billing export"), "{frame}");
    assert_eq!(surface.picked(), "long", "the cursor is where it was");
}

#[tokio::test(start_paused = true)]
async fn the_open_session_is_not_previewed() {
    let mut surface = Surface::over(a_day()).await;
    for _ in 0..8 {
        if surface.picked() == "open" {
            break;
        }
        surface.press(KeyCode::Down);
    }
    surface.press(KeyCode::Right);
    assert!(surface.screen().preview.is_none());
    assert!(surface.draws().contains("is open in this terminal"));
}

#[tokio::test(start_paused = true)]
async fn the_right_arrow_moves_in_a_search_until_its_end() {
    let mut surface = Surface::over(a_day()).await;
    surface.finds("rate");
    surface.press(KeyCode::Left);
    surface.press(KeyCode::Right);
    assert!(surface.screen().preview.is_none(), "it was within the word");
    surface.press(KeyCode::Right);
    assert!(surface.screen().preview.is_some());
    surface.press(KeyCode::Esc);
    assert_eq!(surface.screen().search.text(), "rate", "it is still there");
}

#[tokio::test(start_paused = true)]
async fn what_is_said_next_is_followed() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    tree.commit(CommittedPayload::UserMessage {
        keyed: Vec::new(),
        msg_id: MsgId::from("later"),
        content: vec![servo_agent_plugin_sdk::ContentPart::Text {
            text: "And the signup route".to_owned(),
        }],
        steered: false,
        typed: None,
        drafted: false,
        queue_id: None,
    });
    surface.sees("And the signup route").await;
}

#[tokio::test(start_paused = true)]
async fn a_message_that_waits_for_the_turn_is_shown_above_the_field() {
    let tree = talking();
    *tree.queue.lock().expect("not poisoned") = Some(FakeQueue::default());
    tree.turn.send_replace(true);
    let mut surface = Surface::at(&tree).await;
    tree.hears_from_elsewhere(servo_agent_plugin_sdk::Input::new("then the signup route"));
    surface.sees("then the signup route").await;
}

#[tokio::test(start_paused = true)]
async fn a_message_goes_to_the_session_and_the_field_is_empty_again() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    surface.types("jk/ go on");
    assert_eq!(surface.written(), "jk/ go on", "every letter is text here");
    surface.press(KeyCode::Enter);
    assert_eq!(surface.written(), "");
    surface.turn().await;
    tree.begins();
    surface.sees("jk/ go on").await;
    assert_eq!(*tree.took.lock().expect("not poisoned"), ["jk/ go on"]);
    assert!(surface.library.did().iter().all(|did| did == "read"));
}

#[tokio::test(start_paused = true)]
async fn a_message_queues_behind_the_running_turn_or_steers_it_as_the_setting_says() {
    for (setting, steers) in [
        (SubmitWhileRunning::Queue, false),
        (SubmitWhileRunning::Steer, true),
    ] {
        let tree = talking();
        tree.turn.send_replace(true);
        let mut surface = Surface::at(&tree).await;
        surface.press(KeyCode::Esc);
        surface.app.submit_while_running = setting;
        let look = Look::of(&surface.app);
        surface.app.sessions.as_mut().expect("it is up").look = look;
        surface.shows("long").await;
        tree.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::new("turn"),
        });
        surface.sees("Working").await;
        surface.types("one");
        surface.press(KeyCode::Enter);
        for _ in 0..4 {
            surface.turn().await;
        }
        let heard = tree.heard();
        assert_eq!(heard.contains(&"steer one".to_owned()), steers, "{heard:?}");
        assert_eq!(*tree.took.lock().expect("not poisoned"), ["one"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_message_that_is_not_taken_is_there_again() {
    let tree = talking();
    *tree.refuses.lock().expect("not poisoned") = Some("it is closing".to_owned());
    let mut surface = Surface::at(&tree).await;
    surface.types("go on");
    surface.press(KeyCode::Enter);
    surface.types("and more");
    let frame = surface.sees("it is closing").await;
    assert!(frame.contains("did not take it"), "{frame}");
    assert!(surface.written().contains("go on"), "{frame}");
    assert!(surface.written().contains("and more"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn what_is_half_written_stays_with_its_session() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    surface.types("half a mess");
    surface.press(KeyCode::Esc);
    assert!(surface.screen().preview.is_none());
    surface.shows("long").await;
    assert_eq!(surface.written(), "half a mess");

    let id = SessionId::new("long");
    surface.app.sessions = None;
    let kept = surface.shared.drafts().take(&id).expect("it is kept");
    assert_eq!(kept.text(), "half a mess");
}

#[tokio::test(start_paused = true)]
async fn a_file_of_the_unsent_message_goes_with_it_from_here() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    surface.press(KeyCode::Esc);
    let mut unsent = crate::input::Input::default();
    unsent.attach(Attachment::new("shot.png", b"\x89PNG\r\n\x1a\n".to_vec()));
    let id = SessionId::new("long");
    surface.shared.drafts().keep(&id, unsent);
    surface.shows("long").await;
    assert_eq!(surface.written(), "[Image: shot.png] ");

    surface.types("why?");
    surface.press(KeyCode::Enter);
    surface.turn().await;
    assert_eq!(*tree.files.lock().expect("not poisoned"), ["shot.png"]);
    assert_eq!(surface.written(), "");
}

#[tokio::test(start_paused = true)]
async fn an_image_is_attached_only_where_the_session_is_open() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    surface.types("look");
    surface.ctrl('v');
    let frame = surface.draws();
    assert!(
        frame.contains("Open the session to attach an image"),
        "{frame}"
    );
    assert_eq!(surface.written(), "look");
    surface.press(KeyCode::Enter);
    surface.turn().await;
    assert_eq!(*tree.took.lock().expect("not poisoned"), ["look"]);
}

#[tokio::test(start_paused = true)]
async fn enter_opens_the_session_when_nothing_is_written() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    let chosen = surface.press(KeyCode::Enter).expect("it is opened");
    assert_eq!(chosen.id, SessionId::new("long"));
    assert_eq!(chosen.dir, None, "it runs");
    assert!(surface.draws().contains("Opening Rate limiter"));
}

#[tokio::test(start_paused = true)]
async fn a_command_opens_the_session_on_the_second_enter() {
    let tree = talking();
    for line in ["/model", "!ls"] {
        let mut surface = Surface::at(&tree).await;
        surface.types(line);
        assert_eq!(surface.press(KeyCode::Enter), None);
        let frame = surface.draws();
        assert!(frame.contains("needs the session open"), "{frame}");
        assert_eq!(surface.written(), line);
        assert!(surface.press(KeyCode::Enter).is_some());
        surface.app.sessions = None;
        let kept = surface.shared.drafts().take(&SessionId::new("long"));
        assert_eq!(kept.expect("it is kept").text(), line);
    }
    assert!(tree.took.lock().expect("not poisoned").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_saved_session_shows_its_last_messages_and_a_message_starts_it() {
    let library = a_day();
    let log = vec![
        said(7, "Raise the pool size"),
        event(
            8,
            CommittedPayload::TurnStarted {
                turn_id: TurnId::new("cut"),
            },
        ),
        replied(9, "It is raised to 40."),
    ];
    library
        .logs
        .lock()
        .expect("not poisoned")
        .insert(SessionId::new("rest"), log);
    library
        .running
        .lock()
        .expect("not poisoned")
        .retain(|session| session.id != SessionId::new("rest"));
    library.stored.lock().expect("not poisoned").push(saved(
        "rest",
        "Release notes",
        HERE,
        "2026-12-25T11:30:00.000Z",
    ));
    let mut surface = Surface::over(Arc::clone(&library)).await;
    surface.shows("rest").await;
    let frame = surface.draws();
    assert!(frame.contains("It is raised to 40."), "{frame}");
    assert!(
        frame.contains("Not running. A message starts it"),
        "{frame}"
    );
    surface.types("go on");
    surface.press(KeyCode::Enter);
    assert!(surface.draws().contains("Starting Release notes"));
    for _ in 0..8 {
        surface.turn().await;
    }
    assert!(library.did().contains(&"sent rest go on".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn a_session_that_cannot_be_read_says_why() {
    let mut surface = Surface::over(a_day()).await;
    surface.shows("long").await;
    let frame = surface.draws();
    assert!(frame.contains("the session did not answer"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_question_is_answered_from_here() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    tree.commit(asks("perm_1", "git push origin main"));
    let frame = surface.sees("git push origin main").await;
    insta::assert_snapshot!(frame);
    // It just came up.
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    let answered = |tree: &FakeTree| {
        let heard = tree.heard();
        heard
            .iter()
            .filter(|call| call.starts_with("perm_1"))
            .count()
    };
    surface.stands();
    assert_eq!(answered(&tree), 0);
    let ask = surface
        .app
        .key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let Action::Sessions(Ask::Answer { id, answer, .. }) = ask else {
        panic!("it is answered: {ask:?}");
    };
    assert_eq!(id, SessionId::new("long"));
    assert!(matches!(
        answer,
        Answer::Permission(id, PermissionAnswer::Once) if id == PermissionId::from("perm_1")
    ));
}

#[tokio::test(start_paused = true)]
async fn escape_goes_back_and_refuses_nothing() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    tree.commit(asks("perm_1", "git push origin main"));
    surface.sees("git push origin main").await;
    surface.stands();
    surface.press(KeyCode::Esc);
    assert!(surface.screen().preview.is_none());
    assert!(!tree.heard().iter().any(|call| call.starts_with("perm_1")));
}

#[tokio::test(start_paused = true)]
async fn a_question_waits_behind_what_is_being_written() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    surface.types("half a mess");
    tree.commit(asks("perm_1", "git push origin main"));
    let frame = surface.sees("It asks something").await;
    assert!(!frame.contains("git push origin main"), "{frame}");
    surface.types("age");
    assert_eq!(surface.written(), "half a message");

    surface.ctrl('y');
    let frame = surface.draws();
    assert!(frame.contains("git push origin main"), "{frame}");
    surface.stands();
    surface.press(KeyCode::Enter);
    surface.turn().await;
    let heard = tree.heard();
    assert!(
        heard.iter().any(|call| call.starts_with("perm_1")),
        "{heard:?}"
    );
    assert_eq!(surface.written(), "half a message", "it is still there");
    assert!(surface.draws().contains("half a message"));
}

#[tokio::test(start_paused = true)]
async fn what_does_not_fit_is_not_answered_from_here() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    let line = "echo ".to_owned() + &"part of a long line ".repeat(120);
    tree.commit(asks("perm_1", line.trim()));
    let frame = surface.sees("does not fit here").await;
    assert!(frame.contains("Open"), "{frame}");
    assert_eq!(surface.press(KeyCode::Enter), None, "it just came up");
    surface.stands();
    surface.press(KeyCode::Down);
    assert!(surface.press(KeyCode::Enter).is_some(), "it is opened");
    assert!(!tree.heard().iter().any(|call| call.starts_with("perm_1")));
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_comes_too_late_says_so() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    tree.commit(CommittedPayload::ApprovalRequested {
        approval_id: ApprovalId::from("apr_1"),
        call_id: CallId::new("call_1"),
        detail: Escalation::new(Some(1), Vec::new(), None),
    });
    surface.turn().await;
    let id = SessionId::new("long");
    let refused = Err(Error::Invalid("it is no longer pending".to_owned()));
    tree.sits_on("apr_1 deny");
    tree.answers("apr_1 deny", refused);
    let answer = Answer::Approval(ApprovalId::from("apr_1"), ApprovalDecision::Deny);
    let title = "Rate limiter".to_owned();
    surface
        .watch
        .ask(Ask::Answer { id, title, answer }, &surface.shared);
    surface.sees("it is no longer pending").await;
}

#[tokio::test(start_paused = true)]
async fn it_draws_in_any_size() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    for asked in [false, true] {
        for (width, height) in [(12, 6), (20, 8), (30, 10), (60, 12), (200, 60), (80, 7)] {
            surface.draws_at(width, height);
        }
        if !asked {
            tree.commit(asks("perm_1", "git push origin main"));
            surface.sees("git push origin main").await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_session_that_ends_is_read_again() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    let id = SessionId::new("long");
    let library = Arc::clone(&surface.library);
    let log = tree.log.lock().expect("not poisoned").clone();
    library.trees.lock().expect("not poisoned").clear();
    library.logs.lock().expect("not poisoned").insert(id, log);
    surface.types("half");
    tree.falls_silent();
    surface.sees("Not running").await;
    assert_eq!(surface.written(), "half");
}

#[tokio::test(start_paused = true)]
async fn a_click_on_a_question_here_marks_an_answer_and_gives_none() {
    let tree = talking();
    let mut surface = Surface::at(&tree).await;
    tree.commit(asks("perm_1", "git push origin main"));
    surface.sees("git push origin main").await;
    surface.stands();
    for words in ["Once", "Once", "Choose"] {
        let done = surface.app.clicks_on(words, 80, 24);
        assert!(matches!(done, None | Some(Action::None)), "{done:?}");
    }
    let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert!(matches!(
        surface.app.key(key),
        Action::Sessions(Ask::Answer {
            answer: Answer::Permission(_, PermissionAnswer::Once),
            ..
        })
    ));
}
