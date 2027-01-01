//! The sessions of another machine, where no path is one of this one.

use std::path::PathBuf;

use servo_agent_plugin_sdk::Machine;

use super::*;

const APP: &str = "/home/far/code/app";
const TREE: &str = "/home/far/code/app-worktrees/theme";

/// Two sessions of one project, one of them in a worktree, and one of another project.
fn mini() -> Arc<FakeLibrary> {
    let library = FakeLibrary::of(
        [runs(
            "ask",
            "Billing export",
            APP,
            RunningState::NeedsYou,
            "2026-12-26T11:56:00.000Z",
            "Run git push origin main?",
        )],
        [
            saved("ask", "Billing export", APP, "2026-12-26T11:56:00.000Z"),
            saved("tree", "Theme colors", TREE, "2026-12-25T12:00:00.000Z"),
            saved("site", "Docs", "/srv/site", "2026-12-24T12:00:00.000Z"),
        ],
    );
    let root = |id: &str, root: &str| (SessionId::new(id), PathBuf::from(root));
    *library.roots.lock().expect("not poisoned") = Some(
        [
            root("ask", APP),
            root("tree", APP),
            root("site", "/srv/site"),
        ]
        .into(),
    );
    library
}

/// The list of `mini`, over the session `open` in `project` if there is one.
async fn there(library: Arc<FakeLibrary>, project: &str, open: Option<&str>) -> Surface {
    let mut surface = Surface::empty(library);
    let machine = Machine::new("mini").with_home(Some("/home/far".into()));
    surface.app.machine = Some(Arc::new(machine));
    let drafts = surface.shared.drafts();
    let screen = Screen::new(
        &surface.app,
        project.into(),
        open.map(SessionId::new),
        drafts,
    );
    surface.app.sessions = Some(screen);
    surface.app.sessions.as_mut().expect("it is up").now_ms = NOW;
    surface.turn().await;
    surface.turn().await;
    surface
}

#[tokio::test(start_paused = true)]
async fn without_a_session_every_one_of_the_machine_is_listed() {
    let surface = there(mini(), "/home/far", None).await;
    assert_eq!(surface.ids(), ["ask", "tree", "site"]);
    let frame = surface.frame(80, 24);
    assert!(frame.contains("╭ Sessions on mini ─"), "{frame}");
    assert!(frame.contains("~/code/app-worktrees/theme"), "{frame}");
    let foot = frame.lines().last().expect("a row").trim();
    assert!(foot.starts_with("mini:~/code/app "), "{foot}");
}

#[tokio::test(start_paused = true)]
async fn over_a_session_the_saved_ones_are_those_of_its_project() {
    let surface = there(mini(), APP, Some("open")).await;
    assert_eq!(surface.ids(), ["ask", "tree"]);
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Saved in ~/code/app"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_new_one_starts_in_a_folder_that_only_the_machine_knows() {
    let mut surface = there(mini(), "/home/far", None).await;
    surface.press(KeyCode::Down);
    assert_eq!(surface.picked(), "tree");
    surface.ctrl('n');
    let foot = surface.frame(80, 24);
    let foot = foot.lines().last().expect("a row").trim().to_owned();
    // Of a worktree it is the repository.
    assert!(foot.starts_with("mini:~/code/app "), "{foot}");

    surface.press(KeyCode::Tab);
    let frame = surface.frame(80, 24);
    assert!(frame.contains("/srv/site"), "{frame}");
    surface.press(KeyCode::Char('/'));
    surface.types("~/code/new");
    surface.press(KeyCode::Enter);
    surface.types("jot it down");
    surface.press(KeyCode::Enter);
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Starting in ~/code/new"), "{frame}");
    surface.until("Started jot it down").await;
    let started = "started in /home/far/code/new: jot it down".to_owned();
    assert!(surface.library.did().contains(&started));
}

#[tokio::test(start_paused = true)]
async fn an_export_says_which_machine_has_the_file() {
    let mut surface = there(mini(), "/home/far", None).await;
    surface.press(KeyCode::Down);
    surface.does("Export as Markdown");
    surface.until("on mini. It can still hold").await;
}

#[tokio::test(start_paused = true)]
async fn that_nothing_could_be_read_is_said_until_it_can_be() {
    let library = mini();
    let mut surface = there(Arc::clone(&library), "", None).await;
    let lost = servo_agent_plugin_sdk::Error::Other("Lost the connection to mini".to_owned());
    let same = library.running.lock().expect("not poisoned").clone();
    let screen = surface.app.sessions.as_mut().expect("it is up");
    assert!(screen.runs(Err(lost)));
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Lost the connection to mini"), "{frame}");

    let screen = surface.app.sessions.as_mut().expect("it is up");
    assert!(screen.runs(Ok(same.clone())), "there is less to draw");
    assert!(!screen.runs(Ok(same)));
    let frame = surface.frame(80, 24);
    assert!(!frame.contains("Lost the connection"), "{frame}");
}
