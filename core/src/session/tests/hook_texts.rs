//! What configured hooks tell the model, and how one keeps a turn going.

use super::*;
use servo_agent_plugin_sdk::{
    ContextEdit, ContextOp, Event, EventPayload, HookOutcome, HookPayload, HookPoint,
    RegisteredHook, SessionCtx, TurnReason, UserMessageAnswer, UserMessageHook, UserMessageInput,
    UserMessagePatch, hook_words,
};

type Seen = Arc<Mutex<Vec<HookPayload>>>;

fn context(text: &str) -> HookOutcome {
    HookOutcome::Context {
        text: text.to_owned(),
    }
}

fn block(reason: &str) -> HookOutcome {
    HookOutcome::Block {
        reason: reason.to_owned(),
    }
}

fn opened(cwd: &Path, keeps: &Keeps, plays: &Arc<Plays>, hooks: Vec<RegisteredHook>) -> Session {
    configured_session(
        cwd,
        keeps,
        Arc::clone(plays) as Arc<dyn Provider>,
        hooks,
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    )
}

pub(super) async fn sent(session: &mut Session, text: &str) -> TurnReason {
    let turn = session.send(text, &CancellationToken::new()).await;
    turn.expect("the turn ran").reason
}

/// Each message of the conversation, with only the words of a hook's.
fn told(messages: &[Message]) -> Vec<String> {
    let line = |message: &Message| match message {
        Message::Report { content } => {
            let (name, words) = hook_words(content).expect("a hook's");
            format!("{name}: {words}")
        }
        Message::Assistant { .. } if !message.tool_calls().is_empty() => "calls".to_owned(),
        Message::Tool { .. } => "result".to_owned(),
        other => other.text(),
    };
    messages.iter().map(line).collect()
}

/// What the model was asked last.
pub(super) fn last_asked(plays: &Plays) -> Vec<String> {
    told(&plays.asked().last().expect("it was asked").messages)
}

fn warned(keeps: &Keeps) -> Vec<(String, String)> {
    let warning = |event: Event| match event.payload {
        EventPayload::Warning { code, message, .. } => Some((code, message)),
        _ => None,
    };
    keeps.events().into_iter().filter_map(warning).collect()
}

pub(super) fn resumed(
    cwd: &Path,
    plays: &Arc<Plays>,
    log: Vec<Event>,
    hooks: Vec<RegisteredHook>,
) -> Session {
    resumed_in(&Keeps::default(), cwd, plays, log, hooks)
}

fn resumed_in(
    keeps: &Keeps,
    cwd: &Path,
    plays: &Arc<Plays>,
    log: Vec<Event>,
    hooks: Vec<RegisteredHook>,
) -> Session {
    let mut set = settings(cwd);
    set.hooks = hooks;
    Session::resume(
        set,
        instructed_prompt(),
        Arc::clone(plays) as Arc<dyn Provider>,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &crate::recover::StoredLog::new(log),
        ResumeFindings::default(),
    )
}

#[tokio::test]
async fn the_model_reads_each_text_where_its_event_was() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new([
        running("true"),
        saying("done", FinishReason::STOP),
        saying("again", FinishReason::STOP),
    ]);
    let hooks = || {
        vec![
            handled("start", HookPoint::SessionStart, |_| context("facts")),
            handled("prompt", HookPoint::UserMessage, |_| context("a note")),
            handled("prompt2", HookPoint::UserMessage, |_| context("another")),
            handled("after", HookPoint::ToolAfter, |_| context("it ran")),
        ]
    };
    let mut session = opened(&cwd, &keeps, &plays, hooks());

    assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
    let first = [
        "start: facts",
        "go",
        "prompt: a note",
        "prompt2: another",
        "calls",
        "result",
        "after: it ran",
    ];
    assert_eq!(last_asked(&plays), first);

    // The conversation still has all of them, so none is told again.
    assert_eq!(sent(&mut session, "more").await, TurnReason::Completed);
    let mut whole = first.map(str::to_owned).to_vec();
    whole.extend(["done".to_owned(), "more".to_owned()]);
    assert_eq!(last_asked(&plays), whole);

    // A resume sends the same bytes, and is not told again either.
    let live = plays.asked().pop().expect("asked").messages;
    let plays = Plays::new([saying("back", FinishReason::STOP)]);
    let mut session = resumed(&cwd, &plays, keeps.events(), hooks());
    assert_eq!(sent(&mut session, "third").await, TurnReason::Completed);
    assert_eq!(plays.asked()[0].messages[..live.len()], live);
    whole.extend(["again".to_owned(), "third".to_owned()]);
    assert_eq!(last_asked(&plays), whole);
}

#[tokio::test]
async fn a_text_that_left_the_conversation_is_told_again() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new(["one", "two"].map(|text| saying(text, FinishReason::STOP)));
    let hook = handled("prompt", HookPoint::UserMessage, |_| context("a note"));
    let mut session = opened(&cwd, &keeps, &plays, vec![hook]);
    sent(&mut session, "go").await;

    let id = session.transcript.entries()[1].id.clone().expect("an id");
    let edit = ContextEdit::new(ContextOp::Drop, vec![id], None);
    // As a command does it, which has no hold of the session.
    let edit = CommittedPayload::ContextEdit { edit };
    session.emitter().commit(edit);
    sent(&mut session, "more").await;

    let texts = ["go", "prompt: a note", "one", "more", "prompt: a note"];
    assert_eq!(last_asked(&plays), texts);
}

/// A plugin that ships with Servo, with something to say of each message.
struct Notes;

#[async_trait]
impl UserMessageHook for Notes {
    async fn call(
        &self,
        input: UserMessageInput,
        _: &SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<UserMessageAnswer> {
        let patch = UserMessagePatch::new(input.input)
            .with_note(Some("The files moved.".to_owned()))
            .with_reminder(Some("There is a goal.".to_owned()))
            .with_context(Some("a file's words".to_owned()));
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

/// Servo says what its own plugins know, and a reminder only to a model that does not have it.
#[tokio::test]
async fn a_plugins_note_is_servos_and_its_reminder_is_told_once() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new(["one", "two", "three"].map(|text| saying(text, FinishReason::STOP)));
    let hook = RegisteredHook::user_message("goals", Arc::new(Notes));
    let mut session = opened(&cwd, &keeps, &plays, vec![hook]);
    sent(&mut session, "go").await;

    let first = [
        "go",
        "The files moved.",
        "There is a goal.",
        "goals: a file's words",
    ];
    assert_eq!(last_asked(&plays), first);
    let by_servo = |message: &&Message| matches!(message, Message::Developer { .. });
    let asked = plays.asked().pop().expect("asked").messages;
    assert_eq!(asked.iter().filter(by_servo).count(), 2, "{asked:?}");
    let shown = |event: Event| {
        matches!(
            event.payload,
            EventPayload::DeveloperMessage { quiet: false, .. }
        )
    };
    assert!(
        !keeps.events().into_iter().any(shown),
        "nobody else is told"
    );

    sent(&mut session, "more").await;
    let mut whole = first.to_vec();
    whole.extend(["one", "more", "The files moved."]);
    assert_eq!(last_asked(&plays), whole);

    let id = session.transcript.entries()[2].id.clone().expect("an id");
    let edit = ContextEdit::new(ContextOp::Drop, vec![id], None);
    let edit = CommittedPayload::ContextEdit { edit };
    session.emitter().commit(edit);
    sent(&mut session, "third").await;
    let last = last_asked(&plays);
    assert_eq!(
        last[last.len() - 2..],
        ["The files moved.", "There is a goal."]
    );
}

#[tokio::test]
async fn a_blocked_prompt_drops_its_texts_and_keeps_those_of_the_start() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new([saying("ok", FinishReason::STOP)]);
    let hooks = vec![
        handled("start", HookPoint::SessionStart, |_| context("facts")),
        handled("prompt", HookPoint::UserMessage, |_| context("a note")),
        handled("gate", HookPoint::UserMessage, |payload| {
            match payload.prompt.as_deref() {
                Some("bad") => block("no"),
                _ => HookOutcome::Continue,
            }
        }),
    ];
    let mut session = opened(&cwd, &keeps, &plays, hooks);

    assert_eq!(sent(&mut session, "bad").await, TurnReason::Stopped);
    assert!(session.transcript.is_empty());
    assert_eq!(sent(&mut session, "good").await, TurnReason::Completed);
    let texts = ["start: facts", "good", "prompt: a note"];
    assert_eq!(last_asked(&plays), texts);
}

#[tokio::test]
async fn a_text_is_redacted_and_one_for_another_event_is_ignored() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new([saying("ok", FinishReason::STOP)]);
    let hooks = vec![
        handled("prompt", HookPoint::UserMessage, |_| {
            context("the key is provider-secret")
        }),
        handled("end", HookPoint::PreTurnEnd, |_| context("unread")),
    ];
    let mut session = opened(&cwd, &keeps, &plays, hooks);
    session.set_redaction(test_redaction().with_seeds(["provider-secret"]));

    assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
    let log = serde_json::to_string(&keeps.events()).expect("a log");
    assert!(!log.contains("provider-secret"), "{log}");
    assert!(log.contains("the key is "), "{log}");
    assert!(!log.contains("unread"), "{log}");
}

#[tokio::test]
async fn tool_after_is_handed_the_call_as_it_ran() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new([running("true"), saying("done", FinishReason::STOP)]);
    let seen = Seen::default();
    let mut hooks = Vec::new();
    for point in [HookPoint::ToolBefore, HookPoint::ToolAfter] {
        configured_into(&mut hooks, &seen, "command#0", point, |_| {
            HookOutcome::Continue
        });
    }
    let mut session = opened(&cwd, &keeps, &plays, hooks);
    sent(&mut session, "go").await;

    let seen = take_seen(&seen);
    let input = seen[1].tool_input.as_ref().expect("the input");
    assert_eq!(input["command"], "true");
    assert_eq!(seen[0].tool_input.as_ref(), Some(input));
}

#[tokio::test]
async fn a_block_keeps_the_turn_going_until_the_hook_is_satisfied() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new(["one", "two", "three"].map(|text| saying(text, FinishReason::STOP)));
    let (hook, seen) = configured("check", HookPoint::PreTurnEnd, |payload| {
        match payload.answer.as_deref() {
            Some("three") => HookOutcome::Continue,
            // The same reason is told again, since the model did not act on it.
            _ => block("run the tests"),
        }
    });
    let mut session = opened(&cwd, &keeps, &plays, vec![hook]);

    assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
    let texts = [
        "go",
        "one",
        "check: run the tests",
        "two",
        "check: run the tests",
    ];
    assert_eq!(last_asked(&plays), texts);
    let seen = take_seen(&seen);
    let handed: Vec<_> = seen
        .iter()
        .map(|payload| (payload.answer.as_deref(), payload.continued))
        .collect();
    let answers = [("one", 0), ("two", 1), ("three", 2)];
    assert_eq!(
        handed,
        answers.map(|(text, count)| (Some(text), Some(count)))
    );
    assert!(seen.iter().all(|payload| payload.turn_id.is_some()));
    let finished = |event: &Event| matches!(event.payload, EventPayload::TurnFinished { .. });
    assert_eq!(
        keeps
            .events()
            .iter()
            .filter(|event| finished(event))
            .count(),
        1
    );
    assert!(warned(&keeps).is_empty());
}

#[tokio::test]
async fn the_sixth_block_ends_the_turn_with_a_warning() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let answers = (0..12).map(|n| saying(&format!("answer {n}"), FinishReason::STOP));
    let plays = Plays::new(answers);
    let (hook, seen) = configured("check", HookPoint::PreTurnEnd, |_| block(""));
    let mut session = opened(&cwd, &keeps, &plays, vec![hook]);

    assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
    assert_eq!(plays.asked().len(), 6);
    assert_eq!(take_seen(&seen).len(), 6);
    let warnings = warned(&keeps);
    let [(code, message)] = &warnings[..] else {
        panic!("one warning: {warnings:?}");
    };
    assert_eq!(code, "hook_continue_limit");
    assert!(message.contains("hook check"), "{message}");
    assert!(message.ends_with("The hook gave no reason."), "{message}");

    // The next turn counts from nothing.
    sent(&mut session, "more").await;
    assert_eq!(take_seen(&seen)[0].continued, Some(0));
}

#[tokio::test]
async fn only_an_answer_of_the_main_session_is_asked_about() {
    for (reason, depth, asked) in [
        (FinishReason::STOP, 0, 1),
        (FinishReason::STOP, 1, 0),
        (FinishReason::LENGTH, 0, 0),
        (FinishReason::REFUSAL, 0, 0),
        (super::super::CONTENT_FILTER_FINISH, 0, 0),
    ] {
        let cwd = std::env::temp_dir();
        let plays = Plays::new([saying("said", reason)]);
        let (hook, seen) = configured("check", HookPoint::PreTurnEnd, |_| HookOutcome::Continue);
        let mut session = opened(&cwd, &Keeps::default(), &plays, vec![hook]);
        session.settings.depth = depth;
        assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
        assert_eq!(take_seen(&seen).len(), asked, "{reason} at depth {depth}");
    }
}

/// A session whose `pre_turn_end` handler blocks, after it did `act` the first time.
fn acting(
    cwd: &Path,
    keeps: &Keeps,
    plays: &Arc<Plays>,
    act: impl Fn(&crate::steer::Steering) + Send + Sync + 'static,
) -> (Session, Seen) {
    let seat: Arc<std::sync::OnceLock<crate::steer::Steering>> = Arc::default();
    let held = Arc::clone(&seat);
    let first = std::sync::atomic::AtomicBool::new(true);
    let (hook, seen) = configured("check", HookPoint::PreTurnEnd, move |_| {
        if first.swap(false, Ordering::SeqCst) {
            act(held.get().expect("a session"));
            return block("not yet");
        }
        HookOutcome::Continue
    });
    let session = opened(cwd, keeps, plays, vec![hook]);
    assert!(seat.set(session.steering()).is_ok());
    (session, seen)
}

#[tokio::test]
async fn a_message_that_arrives_meanwhile_goes_first() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new(["one", "two"].map(|text| saying(text, FinishReason::STOP)));
    let (mut session, seen) = acting(&cwd, &keeps, &plays, |steering| {
        let input = crate::steer::Accepted::plain("wait".into());
        steering.offer(input, |_, _| Ok(())).expect("it is taken");
    });

    assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
    assert_eq!(last_asked(&plays), ["go", "one", "wait"]);
    let seen = take_seen(&seen);
    assert_eq!(seen.len(), 2, "it is asked again about the next answer");
    assert_eq!(seen[1].continued, Some(0), "the block was dropped");
}

#[tokio::test]
async fn an_interrupt_meanwhile_ends_the_turn() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new([saying("one", FinishReason::STOP)]);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let (mut session, _) = acting(&cwd, &keeps, &plays, move |_| stop.cancel());

    let turn = session.send("go", &cancel).await.expect("the turn ran");
    assert_eq!(turn.reason, TurnReason::Interrupted);
    assert_eq!(session.transcript.len(), 2, "nothing was added");
}

#[tokio::test]
async fn a_steered_message_gets_the_text_of_its_hook() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new(["one", "two"].map(|text| saying(text, FinishReason::STOP)));
    let seat: Arc<std::sync::OnceLock<crate::steer::Steering>> = Arc::default();
    let held = Arc::clone(&seat);
    let hooks = vec![
        handled("prompt", HookPoint::UserMessage, |payload| {
            context(&format!(
                "about {}",
                payload.prompt.as_deref().unwrap_or("?")
            ))
        }),
        handled("check", HookPoint::PreTurnEnd, move |payload| {
            if payload.answer.as_deref() == Some("one") {
                let input = crate::steer::Accepted::plain("wait".into());
                let steering = held.get().expect("a session");
                steering.offer(input, |_, _| Ok(())).expect("it is taken");
            }
            HookOutcome::Continue
        }),
    ];
    let mut session = opened(&cwd, &keeps, &plays, hooks);
    assert!(seat.set(session.steering()).is_ok());
    sent(&mut session, "go").await;
    let texts = [
        "go",
        "prompt: about go",
        "one",
        "wait",
        "prompt: about wait",
    ];
    assert_eq!(last_asked(&plays), texts);
}

/// Has one thing to say, and says it with each message until it was told.
#[derive(Default)]
struct Once(Arc<std::sync::atomic::AtomicBool>);

#[async_trait]
impl UserMessageHook for Once {
    async fn call(
        &self,
        input: UserMessageInput,
        _: &SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<UserMessageAnswer> {
        if self.0.load(Ordering::Relaxed) {
            return Ok(UserMessageAnswer::unchanged());
        }
        let told = Arc::clone(&self.0);
        let patch = UserMessagePatch::new(input.input)
            .with_note(Some("The files moved.".to_owned()))
            .when_told(move || told.store(true, Ordering::Relaxed));
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

#[tokio::test]
async fn a_hook_hears_that_its_note_was_told_only_once_the_message_was_taken() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let plays = Plays::new(["one", "two"].map(|text| saying(text, FinishReason::STOP)));
    let hooks = vec![
        RegisteredHook::user_message("worktree", Arc::new(Once::default())),
        handled("gate", HookPoint::UserMessage, |payload| {
            match payload.prompt.as_deref() {
                Some("bad") => block("no"),
                _ => HookOutcome::Continue,
            }
        }),
    ];
    let mut session = opened(&cwd, &keeps, &plays, hooks);

    assert_eq!(sent(&mut session, "bad").await, TurnReason::Stopped);
    sent(&mut session, "good").await;
    assert_eq!(last_asked(&plays), ["good", "The files moved."]);
    sent(&mut session, "more").await;
    let whole = ["good", "The files moved.", "one", "more"];
    assert_eq!(last_asked(&plays), whole);
}

/// Asks the owner what a server wants to know.
struct Elicits;

#[async_trait]
impl UserMessageHook for Elicits {
    async fn call(
        &self,
        _: UserMessageInput,
        ctx: &SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<UserMessageAnswer> {
        let request =
            servo_agent_plugin_sdk::ElicitationRequest::new("github", "1", "url", "Sign in");
        let _ = ctx.elicit(request).await;
        Ok(UserMessageAnswer::unchanged())
    }
}

/// A started session and a resumed one record what a server asked.
#[tokio::test]
async fn a_resumed_session_takes_what_a_server_asks_too() {
    let cwd = std::env::temp_dir();
    let hook = || vec![RegisteredHook::user_message("mcp", Arc::new(Elicits))];
    let asked = |keeps: &Keeps| {
        let asked =
            |event: &Event| matches!(event.payload, EventPayload::McpElicitationRequested { .. });
        keeps.events().iter().filter(|event| asked(event)).count()
    };
    let first = Keeps::default();
    let plays = Plays::new(["one", "two"].map(|text| saying(text, FinishReason::STOP)));
    let mut session = opened(&cwd, &first, &plays, hook());
    sent(&mut session, "go").await;
    assert_eq!(asked(&first), 1);

    let second = Keeps::default();
    let mut session = resumed_in(&second, &cwd, &plays, first.events(), hook());
    sent(&mut session, "more").await;
    assert_eq!(asked(&second), 1);
}
