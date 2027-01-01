//! Putting a session aside, and keeping its files.

use servo_agent_plugin_sdk::FoundKind;

use super::super::fake::found;
use super::*;

/// Put the cursor on the session `id`.
pub(super) fn goes_to(surface: &mut Surface, id: &str) {
    for _ in 0..16 {
        if surface.picked() == id {
            return;
        }
        surface.press(KeyCode::Down);
    }
    panic!("{id} is not listed: {:?}", surface.ids());
}

#[tokio::test(start_paused = true)]
async fn an_archived_session_is_out_of_the_list_and_found_by_a_search() {
    let mut surface = Surface::over(a_day()).await;
    goes_to(&mut surface, "old");
    surface.does("Archive");
    surface.until("Archived. A search still finds it").await;
    while surface.ids().contains(&"old") {
        surface.turn().await;
    }
    // Nor is it there with the sessions of every project.
    surface.does("Show all projects");
    assert!(!surface.ids().contains(&"old"));

    surface.finds("docs");
    assert_eq!(surface.ids(), ["old"]);
    insta::assert_snapshot!(surface.frame(80, 24));
    let chosen = surface.press(KeyCode::Enter).expect("it opens");
    assert!(chosen.archived);
    surface
        .app
        .sessions
        .as_mut()
        .expect("it is up")
        .not_opened();

    surface.does("Unarchive");
    surface.until("Not archived any more").await;
    surface.ctrl('c');
    while !surface.ids().contains(&"old") {
        surface.turn().await;
    }
}

/// The host finds one that the list was read without.
#[tokio::test(start_paused = true)]
async fn what_the_host_finds_says_whether_it_is_archived() {
    let library = a_day();
    let gone = saved("gone", "Gone", HERE, "2026-12-01T12:00:00.000Z");
    let gone = found(gone, 4, FoundKind::Reply, "The zebra is out.", 0);
    library
        .finds
        .lock()
        .expect("not poisoned")
        .push(gone.with_archived(true));
    let mut surface = Surface::over(library).await;
    surface.finds("zebra");
    let frame = surface.until("The zebra is out.").await;
    assert!(frame.contains("Archived  Dec 1"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn the_files_of_a_session_are_kept_until_that_is_taken_back() {
    let mut surface = Surface::over(a_day()).await;
    goes_to(&mut surface, "new");
    surface.does("Keep its files");
    surface.until("Its files are kept from every cleanup").await;
    let frame = surface.until("Kept  Dec 25").await;
    assert_eq!(frame.matches("Kept").count(), 1, "{frame}");
    surface.does("Stop keeping its files");
    surface.until("A cleanup may remove its files again").await;
    while surface.frame(80, 24).contains("Kept") {
        surface.turn().await;
    }
}

#[tokio::test(start_paused = true)]
async fn what_was_refused_says_why() {
    let mut surface = Surface::over(a_day()).await;
    goes_to(&mut surface, "new");
    for (label, said) in [
        ("Archive", "It was not archived: it is open"),
        ("Keep its files", "That could not be changed: it is open"),
        ("Export as Markdown", "It was not exported: it is open"),
    ] {
        surface.library.refuses("it is open");
        surface.does(label);
        surface.until(said).await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_export_says_where_it_is_and_what_can_still_be_in_it() {
    let mut surface = Surface::over(a_day()).await;
    goes_to(&mut surface, "new");
    surface.does("Export as Markdown");
    let frame = surface.until("Exported to /exports/a-title.md.").await;
    assert!(frame.contains("can still hold secrets Servo"), "{frame}");
    let did = surface.library.did();
    assert!(did.contains(&"exported new page".to_owned()), "{did:?}");
}

/// A kept or archived session of an earlier year has the widest time column there is.
#[tokio::test(start_paused = true)]
async fn a_long_time_column_draws_at_every_width() {
    let old = saved("old", "Docs", HERE, "2025-11-28T12:00:00.000Z");
    let library = FakeLibrary::of([], [old]);
    library
        .kept
        .lock()
        .expect("not poisoned")
        .push(SessionId::new("old"));
    let mut surface = Surface::over(library).await;
    surface.until("Kept  Nov 28 2025").await;
    for width in 1..=140 {
        surface.frame(width, 24);
    }
}

/// The list moves under the one of actions, and what is chosen is still for its row.
#[tokio::test(start_paused = true)]
async fn an_action_is_for_the_session_it_was_listed_for() {
    let mut surface = Surface::over(a_day()).await;
    goes_to(&mut surface, "new");
    surface.ctrl('k');
    let screen = surface.app.sessions.as_mut().expect("it is up");
    let was = screen.picked;
    screen.picked = (was + 1) % screen.rows.len();
    let acts = surface.screen().acts();
    let at = acts.iter().position(|act| *act == Act::Keep);
    for _ in 0..at.expect("it is listed") {
        surface.press(KeyCode::Down);
    }
    surface.press(KeyCode::Enter);
    surface.until("Its files are kept from every cleanup").await;
    assert!(surface.library.did().contains(&"kept new true".to_owned()));
}
