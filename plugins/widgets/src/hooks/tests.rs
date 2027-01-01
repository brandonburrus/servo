use super::*;
use crate::testing::{World, until, widget};
use servo_agent_plugin_sdk::protocol::{FinishReason, ModelReply};
use servo_agent_plugin_sdk::{BashArgs, BashCall, BashOutput, CallId, TurnId, Widgets as _};

async fn hears(world: &World, message: UserMessageInput) -> Option<String> {
    let own = Own(Arc::clone(&world.hub));
    match UserMessageHook::call(&own, message, &world.ctx())
        .await
        .unwrap()
    {
        UserMessageAnswer::Continue { patch } => patch.and_then(|patch| patch.reminder),
        other => panic!("{other:?}"),
    }
}

fn typed(text: &str) -> UserMessageInput {
    UserMessageInput::new(text).with_typed(text)
}

fn look(world: &World) {
    crate::hub::Shown(Arc::clone(&world.hub)).shown(&world.handle());
}

#[tokio::test]
async fn the_model_gets_the_command_when_the_owner_writes_the_word() {
    let world = World::new();
    look(&world);
    assert_eq!(hears(&world, typed("Fix the tests")).await, None);
    let outside = UserMessageInput::new("a widget");
    assert_eq!(hears(&world, outside).await, None);
    let mail = typed("a widget").with_from(Some("mail".to_owned()));
    assert_eq!(hears(&world, mail).await, None);
    assert!(!world.hub.offered.load(Ordering::SeqCst) && !is_offered(&world.ctx()));

    let note = hears(&world, typed("Make a widget with the time")).await;
    assert_eq!(note.as_deref(), Some(NOTE));
    assert!(world.hub.offered.load(Ordering::SeqCst) && is_offered(&world.ctx()));
}

/// In a surface that draws none, the word is only a word. `/widgets new` leaves no doubt.
#[tokio::test]
async fn a_session_that_draws_none_has_no_command() {
    let world = World::new();
    assert_eq!(hears(&world, typed("a widget")).await, None);
    let room = world.hub.room(&world.handle().id());
    room.wished.store(true, Ordering::SeqCst);
    assert_eq!(
        hears(&world, typed("the time")).await.as_deref(),
        Some(NOTE_NEW)
    );

    let world = World::new();
    look(&world);
    *world.host.open.lock().unwrap() = Some("no sandbox".to_owned());
    assert_eq!(hears(&world, typed("a widget")).await, None);
}

/// A session that was closed and opened again goes on with the command it had.
#[tokio::test]
async fn a_session_that_is_opened_again_has_it_still() {
    let world = World::new();
    look(&world);
    hears(&world, typed("a widget")).await;
    world.hub.offered.store(false, Ordering::SeqCst);
    let start = TurnStartInput::new(TurnId::from("t2"), Vec::new());
    TurnStartHook::call(&Own(Arc::clone(&world.hub)), start, &world.ctx())
        .await
        .unwrap();
    assert!(world.hub.offered.load(Ordering::SeqCst));
}

#[test]
fn only_the_word_itself_counts() {
    for text in [
        "widget",
        "Widgets, please",
        "(a widget.)",
        "my WIDGET's color",
        "a widget. Now",
    ] {
        assert!(has_word(text), "{text}");
    }
    for text in [
        "widgetry",
        "src/widget.rs",
        "my-widget",
        "widget_new",
        "widgets/a",
        "subwidget",
    ] {
        assert!(!has_word(text), "{text}");
    }
}

#[test]
fn a_command_goes_by_the_name_of_its_program() {
    for (command, name) in [
        ("cargo test --all", "cargo"),
        ("cd /tmp && TOKEN=x /usr/bin/python3 a.py", "python3"),
        ("KEY=secret make", "make"),
        ("$(echo secret)", "sh"),
        ("", "sh"),
    ] {
        assert_eq!(program(command), name);
    }
}

/// A turn as a session calls the hooks, and what a widget hears of it.
#[tokio::test]
async fn a_widget_hears_a_turn() {
    let world = World::new();
    let more = r#","line":"top","reads":["turns","messages","output"]"#;
    let does = r#"  case $method in initialize|shutdown) ;; tick) show '{"line":["up"]}' ;;
    *) printf '%s\n' "$line" >> ../tmp/told ;; esac"#;
    let store = world.store();
    store.turn_on("log", &widget(more, does), false).unwrap();
    until("it runs", || {
        let shown = crate::hub::Shown(Arc::clone(&world.hub)).shown(&world.handle());
        !shown.is_empty()
    })
    .await;
    let own = Own(Arc::clone(&world.hub));
    let ctx = world.ctx();
    let start = TurnStartInput::new(TurnId::from("t1"), Vec::new());
    TurnStartHook::call(&own, start, &ctx).await.unwrap();
    hears(&world, typed("my key is sk-secret")).await;
    let args = BashArgs::new("cargo test".to_owned(), "Test".to_owned(), None, None);
    let before = ToolBeforeInput::new(BashCall::new(args, CallId::from("c1")));
    ToolBeforeHook::call(&own, before, &ctx).await.unwrap();
    let text = "31 passed".to_owned();
    let id = CallId::from("c1");
    let output = BashOutput::new(
        id,
        Some(0),
        None,
        false,
        false,
        2100,
        text,
        false,
        None,
        9,
        1,
        false,
    );
    ToolAfterHook::call(&own, ToolAfterInput::new(output), &ctx)
        .await
        .unwrap();
    let stop = FinishReason::new(FinishReason::STOP);
    let reply = ModelReply::new("They pass".to_owned(), Vec::new(), stop, Default::default());
    ModelResponseHook::call(&own, ModelResponseInput::new(reply), &ctx)
        .await
        .unwrap();
    let end = TurnEndInput::new(TurnId::from("t1"), TurnReason::Interrupted);
    TurnEndHook::call(&own, end, &ctx).await.unwrap();
    let told = store.writable("log").join("told");
    let mut said = String::new();
    until("it heard the end", || {
        said = fs::read_to_string(&told).unwrap_or_default();
        said.contains("turn.ended")
    })
    .await;
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 5, "{said}");
    assert!(lines[0].contains("turn.started"));
    assert!(lines[1].contains("my key is [redacted]"));
    assert!(lines[2].contains(r#""command":"cargo test""#) && lines[2].contains("31 passed"));
    assert!(lines[2].contains(r#""name":"cargo""#) && lines[2].contains(r#""seconds":2"#));
    assert!(lines[3].contains(r#""from":"model""#));
    assert!(lines[4].contains("interrupted"));
}

#[test]
fn a_long_text_keeps_its_end() {
    let text = format!("ä{}", "x".repeat(TEXT_MOST - 1));
    assert_eq!(end(&text).len(), TEXT_MOST - 1);
    assert_eq!(end("short"), "short");
}
