//! Deleting a session for good, and the question before it.

use servo_agent_plugin_sdk::{Kept, Stays};

use super::archiving::goes_to;
use super::*;
use crate::keymap_file;

/// What goes with the session `new`, which has some of everything.
fn all() -> Deletion {
    Deletion::new(SessionId::new("new"), "2026-12-24T11:00:00.000Z")
        .with_messages(41)
        .with_agents(3)
        .with_bytes(12 * 1024 * 1024)
        .with_kept(true)
        .with_only_copy(true)
        .with_stays(vec![
            Stays::new("Its worktree, with uncommitted work")
                .with_place(Some("~/.servo/worktrees/api/rate-limiter".to_owned())),
            Stays::new("The branch agents/parser, not merged"),
        ])
}

async fn over(goes: Deletion) -> Surface {
    let library = a_day();
    *library.goes.lock().expect("not poisoned") = Some(goes);
    let mut surface = Surface::over(library).await;
    goes_to(&mut surface, "new");
    surface
}

fn deleted(surface: &Surface) -> bool {
    surface.library.did().contains(&"deleted new".to_owned())
}

#[tokio::test(start_paused = true)]
async fn what_goes_and_what_stays_is_read_before_the_answer() {
    let mut surface = over(all()).await;
    surface.does("Delete");
    surface.until("These stay:").await;
    insta::assert_snapshot!("question", surface.frame(100, 28));
    insta::assert_snapshot!("question_narrow", surface.frame(46, 24));
    let many = (0..9).map(|at| Stays::new(format!("The branch agents/b{at}, not merged")));
    surface.app.sessions.as_mut().expect("it is up").over = None;
    let goes = all().with_stays(many.collect());
    let screen = surface.app.sessions.as_mut().expect("it is up");
    screen.asks_to_delete("Theme colors".to_owned(), goes);
    let frame = surface.frame(80, 20);
    assert!(
        frame.contains("more") && frame.contains("Yes, delete it"),
        "{frame}"
    );
    for (width, height) in [(1, 1), (12, 6), (20, 8), (80, 7)] {
        surface.frame(width, height);
    }

    // "No" is what the cursor starts on.
    surface.press(KeyCode::Enter);
    assert!(surface.ids().contains(&"new") && !deleted(&surface));
    surface.does("Delete");
    surface.until("These stay:").await;
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface.until("Deleted Theme colors").await;
    while surface.ids().contains(&"new") {
        surface.turn().await;
    }
    assert!(deleted(&surface));
}

#[tokio::test(start_paused = true)]
async fn what_is_left_or_refused_says_so() {
    let mut surface = over(all()).await;
    surface.library.refuses("it is open");
    surface.does("Delete");
    surface.until("It can't be deleted: it is open").await;
    surface.does("Delete");
    surface.until("These stay:").await;
    surface.library.refuses("it has changed");
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface
        .until("Theme colors was not deleted: it has changed")
        .await;
    goes_to(&mut surface, "new");

    let left = "the worktree /w: git said no".to_owned();
    surface
        .library
        .left
        .lock()
        .expect("not poisoned")
        .push(left);
    surface.does("Delete");
    surface.until("These stay:").await;
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    let frame = surface.until("Deleted Theme colors.").await;
    assert!(frame.contains("git said no"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_worktree_that_a_hook_kept_is_named_with_the_reason() {
    let mut surface = over(all()).await;
    let kept = Kept::new("~/trees/fix", "a demo runs there");
    let hooked = &surface.library.hooked;
    hooked.lock().expect("not poisoned").push(kept);
    surface.does("Delete");
    surface.until("These stay:").await;
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    surface.until("Deleted Theme colors").await;
    let said = surface.screen().notice.as_ref().expect("a notice");
    assert_eq!(
        said.text,
        "Deleted Theme colors. Its worktree ~/trees/fix stays, because a hook blocked its \
         removal: a demo runs there"
    );
}

#[tokio::test(start_paused = true)]
async fn the_question_does_not_come_up_over_something_else() {
    let mut surface = over(all()).await;
    surface.does("Delete");
    assert_eq!(surface.screen().mode(), Mode::Reading);
    assert_eq!(surface.press(KeyCode::Enter), None, "it opens nothing");
    surface.press(KeyCode::Esc);
    for _ in 0..4 {
        surface.turn().await;
    }
    let frame = surface.frame(80, 24);
    assert!(!frame.contains("These stay:"), "{frame}");
    assert_eq!(surface.screen().mode(), Mode::List { any: true });
}

#[tokio::test(start_paused = true)]
async fn a_running_session_or_the_open_one_is_not_offered() {
    let mut surface = over(all()).await;
    for id in ["open", "long"] {
        goes_to(&mut surface, id);
        let acts = surface.screen().acts();
        assert!(!acts.contains(&Act::Delete), "{id}");
    }
}

/// All but deleting have no key until the person gives them one, which `Ctrl+K` then shows.
#[tokio::test(start_paused = true)]
async fn each_action_can_have_a_key() {
    let mut surface = over(all()).await;
    let (keymap, warnings) = keymap_file::from_text(
        r#"{"sessions": {"keep": "f", "export": "e", "archive": "a", "delete": "d"}}"#,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    surface.app.keymap = Arc::new(keymap);
    surface.ctrl('k');
    insta::assert_snapshot!("menu_with_keys", surface.frame(80, 24));
    surface.press(KeyCode::Esc);
    for (letter, said) in [
        ('f', "Its files are kept from every cleanup"),
        ('e', "Exported to"),
        ('a', "Archived."),
    ] {
        goes_to(&mut surface, "new");
        surface.press(KeyCode::Char(letter));
        surface.until(said).await;
    }
    goes_to(&mut surface, "old");
    surface.press(KeyCode::Char('d'));
    surface.until("These stay:").await;
    surface.press(KeyCode::Esc);
    for (id, said) in [
        ("open", "This session is open here"),
        ("long", "Rate limiter is running. Stop it first"),
    ] {
        goes_to(&mut surface, id);
        for letter in ['a', 'd'] {
            surface.press(KeyCode::Char(letter));
            surface.until(said).await;
        }
    }
}

/// What is deleted is gone, so it takes the key.
#[tokio::test(start_paused = true)]
async fn a_click_marks_the_answer_and_deletes_nothing() {
    let mut surface = over(all()).await;
    surface.does("Delete");
    surface.until("These stay:").await;
    for _ in 0..3 {
        let done = surface.app.clicks_on("Yes, delete it", 100, 28);
        assert_eq!(done, Some(Action::None));
    }
    assert!(!deleted(&surface));
    surface.press(KeyCode::Enter);
    surface.until("Deleted Theme colors").await;
    assert!(deleted(&surface));
}

fn plain_one(id: &str) -> Deletion {
    Deletion::new(SessionId::new(id), "2026-12-24T11:00:00.000Z")
        .with_messages(41)
        .with_bytes(12 * 1024 * 1024)
}

/// With nothing to weigh it is one line, and the cursor is on the next session after it.
#[tokio::test(start_paused = true)]
async fn x_clears_out_one_session_after_another() {
    let mut surface = over(plain_one("new")).await;
    let before: Vec<String> = surface.ids().iter().map(|id| (*id).to_owned()).collect();
    let at = surface.screen().picked;
    surface.press(KeyCode::Char('x'));
    surface.until("Delete Theme colors for good?").await;
    assert_eq!(surface.screen().mode(), Mode::Delete);
    insta::assert_snapshot!("one_line", surface.frame(80, 24));

    // Neither the key that asked nor a held one answers.
    for _ in 0..3 {
        surface.press(KeyCode::Char('x'));
    }
    let held = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    surface.app.key(held);
    assert_eq!(surface.screen().mode(), Mode::Delete);
    surface.press(KeyCode::Esc);
    assert!(surface.ids().contains(&"new") && !deleted(&surface));

    surface.press(KeyCode::Char('x'));
    surface.until("Delete Theme colors for good?").await;
    surface.press(KeyCode::Enter);
    // It is out of the list before the host has answered.
    assert!(!surface.ids().contains(&"new"));
    assert_eq!(surface.screen().picked, at);
    assert_eq!(surface.picked(), before[at + 1]);
    surface.until("Deleted Theme colors").await;
    assert!(deleted(&surface));
    for _ in 0..3 {
        surface.turn().await;
    }
    assert_eq!(surface.picked(), before[at + 1]);
}

#[tokio::test(start_paused = true)]
async fn one_that_was_not_deleted_is_in_the_list_again() {
    let mut surface = over(plain_one("new")).await;
    surface.press(KeyCode::Char('x'));
    surface.until("Delete Theme colors for good?").await;
    surface.library.refuses("it has changed");
    surface.press(KeyCode::Enter);
    assert!(!surface.ids().contains(&"new"));
    surface
        .until("Theme colors was not deleted: it has changed")
        .await;
    assert!(surface.ids().contains(&"new"));
}

/// In a search it is a letter.
#[tokio::test(start_paused = true)]
async fn x_is_text_in_a_search() {
    let mut surface = over(plain_one("new")).await;
    surface.finds("x");
    assert_eq!(surface.screen().search.text(), "x");
    assert!(matches!(surface.screen().mode(), Mode::Search(_)));
}
