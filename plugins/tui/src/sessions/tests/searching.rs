use servo_agent_plugin_sdk::FoundKind;

use super::super::fake::found;
use super::*;
use crate::agents::fake::said;

/// What the host finds in a day: a reply here, a command elsewhere, and a session that is
/// known by its title already.
fn finds() -> Arc<FakeLibrary> {
    let library = a_day();
    let at = |id: &str, title: &str, cwd: &str, day: &str| {
        saved(id, title, cwd, &format!("2026-12-{day}T12:00:00.000Z"))
    };
    *library.finds.lock().expect("not poisoned") = vec![
        found(
            at("far", "Invoice layout", "/work/billing", "24"),
            9,
            FoundKind::Command,
            "cargo test theme",
            0,
        ),
        found(
            at("old", "Docs search", HERE, "20"),
            4,
            FoundKind::Reply,
            "The page takes its theme from the system.",
            2,
        ),
        found(
            at("new", "Theme colors", HERE, "25"),
            2,
            FoundKind::Prompt,
            "Make the theme darker",
            0,
        ),
    ];
    library
}

fn did(surface: &Surface) -> Vec<String> {
    surface.library.did.lock().expect("not poisoned").clone()
}

/// Titles are there at once, and what was said in the sessions comes after them.
#[tokio::test(start_paused = true)]
async fn what_was_said_is_found_under_the_titles() {
    let mut surface = Surface::over(finds()).await;
    surface.finds("theme");
    assert_eq!(surface.ids(), ["new"], "titles need no reading");
    assert_eq!(surface.screen().mode(), Mode::Search(Hit::Title));
    surface.until("+2 more").await;
    assert_eq!(
        surface.ids(),
        ["new", "old", "far"],
        "this project is first"
    );
    insta::assert_snapshot!(surface.frame(100, 24));
    for (width, height) in [(1, 1), (11, 5), (12, 6), (80, 3), (20, 8)] {
        surface.frame(width, height);
    }
}

#[tokio::test(start_paused = true)]
async fn a_match_opens_where_it_is_and_a_title_as_ever() {
    let mut surface = Surface::over(finds()).await;
    surface.finds("theme");
    surface.until("+2 more").await;
    let chosen = surface.press(KeyCode::Enter).expect("it opens");
    assert_eq!(chosen.place, None);
    surface
        .app
        .sessions
        .as_mut()
        .expect("it is up")
        .not_opened();

    surface.press(KeyCode::Down);
    assert_eq!(surface.screen().mode(), Mode::Search(Hit::Said));
    assert!(surface.frame(100, 24).contains("Open at match"));
    let chosen = surface.press(KeyCode::Enter).expect("it opens");
    let place = chosen.place.expect("it opens at the match");
    assert_eq!(place.agent, None);
    assert_eq!(place.at, Some((4, Words::parse("theme"))));
}

/// What an agent said is found in the session it works for, and opens at the agent.
#[tokio::test(start_paused = true)]
async fn a_match_of_an_agent_opens_the_session_at_the_agent() {
    let library = finds();
    {
        let mut finds = library.finds.lock().expect("not poisoned");
        finds.truncate(1);
        let mut line = finds[0].matches[0].clone();
        line.session = SessionId::new("agent");
        finds[0].matches = vec![line];
    }
    let mut surface = Surface::over(library).await;
    surface.finds("cargo");
    surface.until("$ cargo test theme").await;
    let chosen = surface.press(KeyCode::Enter).expect("it opens");
    let place = chosen.place.expect("it opens at the match");
    assert_eq!(place.agent, Some(SessionId::new("agent")));
}

/// One search is made once the typing stops, and what it found stays until the next one says
/// something.
#[tokio::test(start_paused = true)]
async fn the_host_is_asked_once_the_typing_stops() {
    let mut surface = Surface::over(finds()).await;
    surface.finds("theme");
    surface.until("In conversations").await;
    let searched = |surface: &Surface| -> Vec<String> {
        let did = did(surface).into_iter();
        did.filter(|did| did.starts_with("searched")).collect()
    };
    assert_eq!(searched(&surface), ["searched theme"]);
    surface.press(KeyCode::Backspace);
    assert!(surface.frame(100, 24).contains("In conversations"));
    surface.types("ex");
    assert_eq!(surface.ids(), Vec::<&str>::new(), "that is not in them");
    surface.press(KeyCode::Backspace);
    surface.press(KeyCode::Backspace);
    surface.types("e");
    surface.press(KeyCode::Tab);
    for _ in 0..4 {
        surface.turn().await;
    }
    assert_eq!(
        searched(&surface),
        ["searched theme", "searched theme here"]
    );

    // Nothing is looked for without words.
    surface.press(KeyCode::Esc);
    assert_eq!(surface.ids().len(), 8);
}

#[tokio::test(start_paused = true)]
async fn a_search_that_fails_says_so_and_keeps_the_titles() {
    let library = finds();
    let mut surface = Surface::over(Arc::clone(&library)).await;
    *library.refusal.lock().expect("not poisoned") = Some("the folder is locked".to_owned());
    surface.finds("theme");
    let frame = surface.until("The search did not work").await;
    assert!(frame.contains("Theme colors"), "{frame}");
}

/// The preview reads the log around the match, and shows it.
#[tokio::test(start_paused = true)]
async fn the_preview_of_a_match_shows_what_is_around_it() {
    let library = finds();
    library.logs.lock().expect("not poisoned").insert(
        SessionId::new("old"),
        vec![
            said(3, "Where do colors come from?"),
            said(4, "The system theme"),
        ],
    );
    let mut surface = Surface::over(library).await;
    surface.finds("theme");
    surface.until("+2 more").await;
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Right);
    let frame = surface.until("The system theme").await;
    assert!(frame.contains("Where do colors come from?"), "{frame}");
    assert!(did(&surface).contains(&"looked at old 4".to_owned()));
    let chosen = surface.press(KeyCode::Enter).expect("it opens");
    let place = chosen.place.expect("it opens at the match");
    assert_eq!(place.at.map(|(seq, _)| seq), Some(4));
}

/// `/sessions search` starts with the words in the field.
#[tokio::test(start_paused = true)]
async fn a_search_can_be_there_from_the_start() {
    let mut surface = Surface::empty(finds());
    let screen = surface.app.sessions.as_mut().expect("it is up");
    screen.search_for("theme");
    let frame = surface.until("+2 more").await;
    assert!(
        frame.contains("\u{276f} theme") || frame.contains("theme"),
        "{frame}"
    );
    surface.press(KeyCode::Esc);
    assert_eq!(surface.ids().len(), 8);
}
