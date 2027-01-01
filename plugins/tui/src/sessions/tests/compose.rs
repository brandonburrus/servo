use super::*;

impl Surface {
    /// Press `Enter` over a task, and wait for what comes of it.
    async fn starts(&mut self, held: KeyModifiers) -> Heard {
        self.chord(KeyCode::Enter, held);
        // A long folder, as a temporary one is on macOS, goes on the next row.
        assert!(self.frame(80, 24).contains("Starting in"), "it is said");
        self.comes_of_it().await
    }

    /// Passes of the loop until something is said of the start, on the screen or without it.
    async fn comes_of_it(&mut self) -> Heard {
        for _ in 0..8 {
            let heard = self.turn().await;
            let notice = self.app.sessions.as_ref();
            let notice = notice.and_then(|screen| screen.notice.as_ref());
            let said = notice.is_some_and(|notice| !notice.text.starts_with("Starting"));
            if heard.open.is_some() || heard.refused.is_some() || said {
                return heard;
            }
        }
        panic!("nothing came of it:\n{}", self.frame(80, 24));
    }

    /// What was started, reading aside.
    fn started(&self) -> Vec<String> {
        let did = self.library.did().into_iter();
        did.filter(|what| what.starts_with("started")).collect()
    }
}

#[tokio::test(start_paused = true)]
async fn a_task_starts_a_session_that_goes_on_by_itself() {
    let mut surface = Surface::over(a_day()).await;
    assert!(surface.frame(100, 24).contains("Ctrl+N New"));
    surface.ctrl('n');
    let frame = surface.frame(80, 24);
    assert!(frame.contains("╭ New session ─"), "{frame}");
    assert!(frame.contains("What should it do?"), "{frame}");
    let foot = frame.lines().last().expect("a row").trim();
    assert!(
        foot.starts_with(HERE) && foot.contains("Tab Folder"),
        "{foot}"
    );

    surface.press(KeyCode::Enter);
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("Write what the session should do first"),
        "{frame}"
    );
    surface.types("jot it down");
    surface.chord(KeyCode::Enter, KeyModifiers::SHIFT);
    surface.types("and stop");
    let frame = surface.frame(80, 24);
    assert!(frame.contains("│ jot it down"), "{frame}");
    assert!(frame.contains("│ and stop"), "{frame}");

    let heard = surface.starts(KeyModifiers::NONE).await;
    assert_eq!(heard.open, None);
    assert_eq!(
        surface.started(),
        [format!("started in {HERE}: jot it down\nand stop")]
    );
    surface.until("Started jot it down").await;
    while surface.screen().started.is_some() {
        surface.turn().await;
    }
    assert_eq!(surface.picked(), "fresh-4", "the cursor is on it");
    surface.ctrl('n');
    assert!(surface.frame(80, 24).contains("What should it do?"));
}

#[tokio::test(start_paused = true)]
async fn the_other_enter_goes_to_the_session_too() {
    for held in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
        let mut surface = Surface::over(a_day()).await;
        surface.ctrl('n');
        surface.types("fix it");
        let opened = surface.starts(held).await.open.expect("it is opened");
        assert_eq!((opened.id.as_str(), opened.dir), ("fresh-4", None));
        assert!(surface.frame(80, 24).contains("Opening fix it"));
    }
}

/// Going back does not stop it, and nobody is taken away from what they do next.
#[tokio::test(start_paused = true)]
async fn whoever_goes_back_while_it_starts_is_not_taken_to_it() {
    let mut surface = Surface::over(a_day()).await;
    surface.ctrl('n');
    surface.types("fix it");
    surface.chord(KeyCode::Enter, KeyModifiers::ALT);
    surface.types("not text any more");
    surface.press(KeyCode::Esc);
    assert_eq!(surface.comes_of_it().await.open, None);
    assert!(surface.frame(80, 24).contains("Started fix it"));
    surface.ctrl('n');
    assert!(surface.frame(80, 24).contains("What should it do?"));
}

#[tokio::test(start_paused = true)]
async fn a_task_that_does_not_start_is_not_lost() {
    let mut surface = Surface::over(a_day()).await;
    surface.library.refuses("OPENAI_API_KEY is not set");
    surface.ctrl('n');
    surface.types("fix it");
    surface.starts(KeyModifiers::NONE).await;
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("It did not start: OPENAI_API_KEY is not set"),
        "{frame}"
    );
    surface.types(" now");
    assert!(surface.frame(80, 24).contains("│ fix it now"));

    // Behind the list, and behind the session.
    surface.library.refuses("no key");
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Esc);
    surface.comes_of_it().await;
    let frame = surface.frame(80, 24);
    assert!(
        frame.contains("fix it now did not start: no key"),
        "{frame}"
    );
    surface.library.refuses("no key");
    surface.ctrl('n');
    assert!(surface.frame(80, 24).contains("│ fix it now"));
    surface.press(KeyCode::Enter);
    surface.press(KeyCode::Esc);
    surface.press(KeyCode::Esc);
    let refused = surface.comes_of_it().await.refused;
    assert_eq!(refused.as_deref(), Some("fix it now did not start: no key"));
    let kept = surface.shared.drafts().take_new();
    assert_eq!(kept.text(), "fix it now");
}

#[tokio::test(start_paused = true)]
async fn what_is_written_waits_until_the_person_comes_back() {
    let mut surface = Surface::over(a_day()).await;
    surface.ctrl('n');
    surface.types("half a tas");
    surface.press(KeyCode::Esc);
    assert!(surface.frame(80, 24).contains("Needs you"));
    surface.ctrl('n');
    surface.types("k");
    assert!(surface.frame(80, 24).contains("│ half a task"));
    assert!(surface.started().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_image_waits_for_the_session() {
    let mut surface = Surface::over(a_day()).await;
    surface.ctrl('n');
    surface.types("look");
    surface.ctrl('v');
    let frame = surface.frame(80, 24);
    assert!(frame.contains("Start the session first"), "{frame}");
    assert!(frame.contains("│ look"), "{frame}");
}

#[tokio::test(start_paused = true)]
async fn a_command_is_no_task() {
    let mut surface = Surface::over(a_day()).await;
    for line in ["/new", "!ls"] {
        surface.ctrl('n');
        surface.types(line);
        surface.press(KeyCode::Enter);
        let frame = surface.frame(80, 24);
        assert!(frame.contains("not with a command"), "{frame}");
        surface.ctrl('w');
        surface.press(KeyCode::Backspace);
        surface.press(KeyCode::Esc);
    }
}

#[tokio::test(start_paused = true)]
async fn the_folder_is_one_that_was_worked_in_or_a_path() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a path");
    let at = |name: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("a folder");
        dir.to_str().expect("a name").to_owned()
    };
    let (api, billing, typed) = (at("api"), at("billing"), at("typed"));
    let library = FakeLibrary::of(
        [],
        [
            saved("a", "One", &api, "2026-12-26T09:00:00.000Z"),
            saved("b", "Two", &api, "2026-12-26T08:00:00.000Z"),
            saved("c", "Three", &billing, "2026-12-26T07:00:00.000Z"),
            saved("d", "Four", "/not/there", "2026-12-26T06:00:00.000Z"),
        ],
    );
    let mut surface = Surface::over(library).await;
    surface.ctrl('n');
    surface.types("fix it");
    surface.press(KeyCode::Tab);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("New session › Folder"), "{frame}");
    assert!(frame.contains("/ to search or type a path"), "{frame}");
    assert_eq!(frame.matches("/api").count(), 1, "{frame}");
    assert!(!frame.contains("/not/there"), "{frame}");

    for name in ["/billing", "/api"] {
        surface.app.clicks_on(name, 120, 24);
        let compose = surface.screen().compose.as_ref().expect("it is up");
        assert!(compose.folders.is_some(), "a click selects first");
    }
    surface.app.clicks_on("/ to search", 120, 24);
    surface.types("bill");
    let frame = surface.frame(120, 24);
    assert!(!frame.contains("/api"), "{frame}");
    surface.press(KeyCode::Enter);
    let compose = |surface: &Surface| {
        let compose = surface.screen().compose.as_ref().expect("it is up");
        (compose.dir.clone(), compose.folders.is_some())
    };
    assert_eq!(compose(&surface), (PathBuf::from(&billing), false));
    assert!(surface.frame(120, 24).contains("│ fix it"), "it is kept");

    surface.press(KeyCode::Tab);
    surface.press(KeyCode::Down);
    surface.press(KeyCode::Enter);
    assert_eq!(compose(&surface), (PathBuf::from(&api), false));

    surface.press(KeyCode::Tab);
    surface.press(KeyCode::Char('/'));
    surface.types(&format!("{}/nowhere", root.display()));
    surface.press(KeyCode::Enter);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("There is no folder"), "{frame}");
    surface.press(KeyCode::Esc);
    surface.press(KeyCode::Char('/'));
    surface.types("no such name");
    surface.press(KeyCode::Enter);
    let frame = surface.frame(120, 24);
    assert!(frame.contains("begins with / or ~"), "{frame}");
    surface.press(KeyCode::Esc);
    surface.app.paste(&format!("{typed}/\n"));
    surface.press(KeyCode::Enter);
    assert_eq!(compose(&surface), (PathBuf::from(&typed), false));

    surface.starts(KeyModifiers::NONE).await;
    assert_eq!(surface.started(), [format!("started in {typed}: fix it")]);
}

#[test]
fn a_worktree_starts_a_session_in_its_repository() {
    use crate::sessions::compose::main_of;
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a path");
    let (main, linked) = (root.join("main"), root.join("linked"));
    let admin = main.join(".git/worktrees/linked");
    std::fs::create_dir_all(&admin).expect("a repository");
    std::fs::create_dir_all(main.join("sub")).expect("a folder");
    std::fs::create_dir_all(linked.join("sub")).expect("a worktree");
    std::fs::write(admin.join("commondir"), "../..").expect("written");
    let dot_git = linked.join(".git");
    std::fs::write(admin.join("gitdir"), dot_git.to_str().expect("a name")).expect("written");
    std::fs::write(&dot_git, format!("gitdir: {}", admin.display())).expect("written");
    assert_eq!(main_of(&linked.join("sub")), main);
    assert_eq!(main_of(&main.join("sub")), main.join("sub"));
    assert_eq!(main_of(&root), root);
}

/// The field is the prompt's, with its modes.
#[tokio::test(start_paused = true)]
async fn vim_editing_works_in_the_task() {
    let mut surface = Surface::empty(a_day());
    surface
        .app
        .edit_as(servo_agent_plugin_sdk::EditingMode::Vim);
    let open = Some(SessionId::new("open"));
    let drafts = surface.shared.drafts();
    surface.app.sessions = Some(Screen::new(&surface.app, HERE.into(), open, drafts));
    surface.ctrl('n');
    surface.types("one two");
    assert!(surface.frame(100, 24).contains("INSERT"));
    surface.press(KeyCode::Esc);
    assert!(surface.frame(100, 24).contains("NORMAL"));
    surface.types("db");
    assert!(surface.frame(100, 24).contains("│ one o"));
    surface.press(KeyCode::Esc);
    assert!(surface.screen().compose.is_none());
}

/// A start that was gone back from says nothing to the one that is written after it.
#[tokio::test(start_paused = true)]
async fn what_comes_of_one_start_is_not_taken_for_another() {
    let mut surface = Surface::over(a_day()).await;
    surface.library.refuses("no room");
    surface.ctrl('n');
    surface.types("first");
    let first = surface.app.key(KeyCode::Enter.into());
    surface.ctrl('c');
    surface.ctrl('n');
    surface.types("second");
    let second = surface.app.key(KeyCode::Enter.into());
    for action in [first, second] {
        let Action::Sessions(ask) = action else {
            panic!("nothing was asked");
        };
        surface.watch.ask(ask, &surface.shared);
    }
    surface.comes_of_it().await;
    let screen = surface.screen();
    let compose = screen.compose.as_ref().expect("the second is up");
    assert!(compose.waits.is_some(), "it still waits for its own");
}
