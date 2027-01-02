use std::sync::atomic::Ordering;

use serde_json::json;
use servo_agent_plugin_sdk::{BrowserRow, MemoryBy, PageContent, ServiceHandle, Sheet};

use super::*;
use crate::kept::Shown;
use crate::suggest::{self, Does as Does2};
use crate::testing::at_once;
use crate::testing::{Does, HOUR, Screen, World, drawn, lines, typed};

async fn runs(slash: &ReflectSlash, args: &str, screen: &Screen, world: &World) {
    let done = slash.run(args, screen, world.handle()).await;
    // This surface opens no other session.
    assert!(done.is_ok() || !screen.went.lock().unwrap().is_empty());
}

fn on(world: &World) -> ReflectSlash {
    ReflectSlash::On(Arc::clone(&world.reflection))
}

/// A project where one session gave one memory.
async fn learned() -> World {
    let world = World::new();
    world.had("one", 5 * HOUR, vec![typed(1, "staging is on port 8443")]);
    world.says(&json!({ "lessons": [{
        "kind": "said", "quotes": [{ "n": 1, "text": "port 8443" }],
        "failed": null, "passed": null, "memory": null,
    }] }));
    world.says(&json!({ "notes": [{
        "id": 0, "keep": true, "name": "staging-port", "about": "Staging is on 8443",
        "details": "", "all_said": true, "changes": "new",
    }] }));
    assert_eq!(world.round().await, None);
    world.note("staging-port", "Staging is on 8443", MemoryBy::Reflection);
    world
}

#[tokio::test]
async fn the_page_shows_what_was_learned_and_undoes_it() {
    let world = learned().await;
    let screen = Screen::doing([
        Does::Act(page::UNDO, "memory:staging-port"),
        Does::Act(page::UNDO, "session:one"),
        Does::Act("nothing", ""),
        Does::Back,
    ]);
    runs(&on(&world), "", &screen, &world).await;
    assert!(
        screen
            .page()
            .starts_with("Memory it changed\n- staging-port: new")
    );
    assert_eq!(*world.notes.undone.lock().unwrap(), ["staging-port"]);
    assert_eq!(
        screen.told(),
        ["Undid it. Reflection does not change staging-port that way again"]
    );
}

/// Have two suggestions wait, from a session that is there.
pub(crate) fn offered(world: &World) -> Vec<String> {
    let kept = &world.reflection.kept;
    let said = Shown::Said(vec!["use pnpm, hunter2".to_owned()]);
    let line = Does2::Line {
        line: "Use pnpm".to_owned(),
        folder: None,
        instead_of: None,
    };
    let rule = Does2::Rule {
        pattern: "git push".to_owned(),
        denies: false,
    };
    let both = [(0, line), (1, rule)].map(|(at, does)| suggest::new("one", at, does, &said));
    let ids = both.iter().map(|one| one.id.clone()).collect();
    let past = world.had("one", 5 * HOUR, vec![typed(1, "use pnpm")]);
    let mut about = kept.about(&past.id).unwrap();
    let offered = both.iter().map(|one| suggest::Offered {
        id: one.id.clone(),
        says: one.says(),
        from: said.clone(),
    });
    about.passes = vec![crate::kept::Pass {
        at: crate::kept::now(),
        model: "a/b".to_owned(),
        cost_micros: None,
        outcomes: Vec::new(),
        offered: offered.collect(),
        marked: None,
        dropped: Vec::new(),
    }];
    kept.keep(&past.id, &mut about).unwrap();
    let project = &world.reflection.project;
    at_once(kept.change_suggestions(project, |there| there.extend(both))).unwrap();
    ids
}

fn act(what: &'static str, id: &str) -> Does {
    Does::Act(what, format!("suggestion:{id}").leak())
}

#[tokio::test]
async fn a_suggestion_is_edited_and_accepted_or_declined() {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let screen = Screen::doing([
        act(page::EDIT, &ids[0]),
        Does::Types("Use pnpm 9"),
        act(page::EDIT, &ids[0]),
        Does::Back,
        act(page::ACCEPT, &ids[0]),
        act(page::DECLINE, &ids[1]),
        act(page::TAKE_BACK, &ids[1]),
        act(page::ACCEPT, &ids[1]),
        Does::Back,
    ]);
    runs(&on(&world), "", &screen, &world).await;
    let pages: Vec<String> = screen
        .shown
        .pages
        .lock()
        .unwrap()
        .iter()
        .map(drawn)
        .collect();
    let session = "\nSessions it read\n- Work on one: 2 suggestions";
    let has = |at: usize, rows: &str| assert_eq!(pages[at], format!("{rows}{session}"));
    has(
        0,
        "To decide\n- Use pnpm: instructions\n- Ask before git push: permission",
    );
    has(
        1,
        "To decide\n- Use pnpm 9: instructions\n- Ask before git push: permission",
    );
    has(
        2,
        "To decide\n- Ask before git push: permission\nAccepted\n- Use pnpm 9: instructions",
    );
    has(
        3,
        "Accepted\n- Use pnpm 9: instructions\nDeclined\n- Ask before git push: permission",
    );
    has(
        5,
        "Accepted\n- Ask before git push: permission\n- Use pnpm 9: instructions",
    );
    let file = world.reflection.root.clone().unwrap().join("AGENTS.md");
    let text = std::fs::read_to_string(file).unwrap();
    assert_eq!(text, "- Be kind\n- Use pnpm 9\n");
    assert_eq!(screen.set.rules.lock().unwrap()[0].pattern, "git push");
    assert_eq!(screen.told().len(), 5);
}

#[tokio::test]
async fn one_that_cannot_be_written_stays() {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let screen = Screen::doing([act(page::ACCEPT, &ids[1]), Does::Back]);
    screen.set.refuses.store(true, Ordering::SeqCst);
    runs(&on(&world), "", &screen, &world).await;
    assert_eq!(screen.told(), ["Nothing was accepted: the project changed"]);
    assert_eq!(world.reflection.suggestions()[1].state, State::Waits);
}

#[tokio::test]
async fn a_suggestion_shows_its_whole_change_and_what_speaks_for_it() {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let screen = Screen::doing([Does::Back]);
    runs(&on(&world), "", &screen, &world).await;
    let pages = screen.shown.pages.lock().unwrap();
    let PageContent::Browser { browser, sheets } = &pages[0].content else {
        panic!("rows are shown");
    };
    let read = |id: &str| {
        let is_it = |row: &BrowserRow| row.id == format!("suggestion:{id}");
        let at = browser.rows.iter().position(is_it).unwrap();
        lines(sheets.read(at, Sheet::default()))
    };
    let line = read(&ids[0]);
    let start = ["# AGENTS.md", " - Be kind\n+- Use pnpm", "# You said"];
    assert_eq!(line[..3], start);
    assert_eq!(line[3], "\"use pnpm, [redacted]\"");
    assert!(
        line.last()
            .unwrap()
            .starts_with("Project: AGENTS.md 1 lines"),
        "{line:?}"
    );
    let rule = read(&ids[1]);
    assert_eq!(
        rule[..3],
        ["# /work/shop/.servo.json", "A new file", "+git push"]
    );
    assert!(rule[3].contains("first rule"), "{rule:?}");
    let accept = &browser.rows[1].actions[0];
    assert!(accept.read_first && accept.id == page::ACCEPT);
}

#[tokio::test]
async fn a_hook_says_what_it_does_and_can_be_edited() {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let kept = &world.reflection.kept;
    kept.change_suggestions(&world.reflection.project, |there| {
        there[0].does = Does2::Hook {
            command: "task fmt".to_owned(),
            from: None,
        };
    })
    .await
    .unwrap();
    let screen = Screen::doing([
        act(page::EDIT, &ids[0]),
        Does::Types("task format"),
        act(page::ACCEPT, &ids[0]),
        Does::Back,
    ]);
    runs(&on(&world), "", &screen, &world).await;
    let pages = screen.shown.pages.lock().unwrap();
    let list = drawn(&pages[0]);
    assert!(
        list.contains("Run task fmt at the end of each turn: hook"),
        "{list}"
    );
    let PageContent::Browser { sheets, .. } = &pages[0].content else {
        panic!("rows are shown");
    };
    let shown = lines(sheets.read(1, Sheet::default())).join("\n");
    assert!(shown.contains("+turn_end task fmt"), "{shown}");
    assert!(
        shown.contains("runs once when the model is done"),
        "{shown}"
    );
    let hooks = screen.set.hooks.lock().unwrap();
    assert_eq!(hooks[0].args, ["format"]);
}

#[tokio::test]
async fn the_session_behind_a_memory_can_be_opened() {
    let world = learned().await;
    let screen = Screen::doing([
        Does::Act(page::OPEN, "nothing"),
        Does::Act(page::OPEN, "memory:staging-port"),
    ]);
    runs(&on(&world), "", &screen, &world).await;
    let went = screen.went.lock().unwrap().join("");
    assert!(went.contains("one"), "{went}");
}

/// The review of the project, when the owner goes there from elsewhere or is in it.
#[tokio::test]
async fn a_review_opens_once_with_the_suggestion_that_was_chosen() {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let kept = &world.reflection.kept;
    for id in ["fresh", "ses_now"] {
        std::fs::create_dir_all(world.home.path().join("sessions").join(id)).unwrap();
    }
    let about = |id: &str| kept.review(&SessionId::from(id)).map(|it| it.suggestion);
    let goes = async |args: &str, does: Vec<Does>, opens: &'static str| {
        let mut screen = Screen::doing(does);
        screen.opens = Some(opens);
        runs(&on(&world), args, &screen, &world).await;
        (
            screen.went.into_inner().unwrap().concat(),
            screen.said.into_inner().unwrap().concat(),
        )
    };

    let (went, said) = goes("review", Vec::new(), "fresh").await;
    assert!(went.starts_with("New("), "{went}");
    assert!(went.contains(PURPOSE) && went.contains("read_only: true"));
    assert_eq!(about("fresh").as_ref(), Some(&ids[0]));
    assert!(said.contains("+ - Use pnpm"), "{said}");
    assert!(said.contains("use pnpm, [redacted]"), "{said}");

    // One that nobody has open is over.
    let list = |is_open: bool| {
        let past = PastSession::new("fresh".into(), None, "2020-01-01T00:00:00Z")
            .with_purpose(Some(PURPOSE.to_owned()))
            .with_is_open(is_open);
        let mut list = world.session.past.list.lock().unwrap();
        list.retain(|one| one.id.as_str() != "fresh");
        list.push(past);
    };
    list(false);
    let (went, _) = goes("review", Vec::new(), "fresh").await;
    assert!(went.starts_with("New("), "{went}");
    list(true);
    let (went, said) = goes("", vec![act(page::REVIEW, &ids[1])], "fresh").await;
    assert!(went.starts_with("Stored("), "{went}");
    assert_eq!(about("fresh").as_ref(), Some(&ids[1]));
    assert!(said.contains("+ ask git push"), "{said}");

    let here = About {
        suggestion: ids[0].clone(),
        told: true,
    };
    kept.set_review(&"ses_now".into(), &here).unwrap();
    let (went, _) = goes("", vec![act(page::REVIEW, &ids[1])], "fresh").await;
    assert_eq!(went, "");
    assert_eq!(about("ses_now").as_ref(), Some(&ids[1]));

    let none = World::new();
    let screen = Screen::default();
    runs(&on(&none), "review", &screen, &none).await;
    assert_eq!(
        *screen.said.lock().unwrap(),
        ["There is nothing to decide on"]
    );
}

#[tokio::test]
async fn what_a_review_changed_is_told_and_not_accepted_unseen() {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let project = &world.reflection.project;
    let reword = |to: &str| {
        let change = |there: &mut Vec<Suggestion>| {
            let one = &mut there[0];
            let does = Does2::Line {
                line: to.to_owned(),
                folder: None,
                instead_of: None,
            };
            let before = std::mem::replace(&mut one.does, does);
            one.before.get_or_insert(before);
            one.note = Some("only in the tests".to_owned());
        };
        at_once(world.reflection.kept.change_suggestions(project, change))
    };
    reword("Use pnpm in web").unwrap();
    let screen = Screen::doing([act(page::EDIT, &ids[0]), Does::Types("Use pnpm 9")]);
    let slash = on(&world);
    let shown = {
        let mut up = Up {
            reflection: Arc::clone(&world.reflection),
            session: world.handle(),
            redact: Arc::new(str::to_owned),
            sessions: world.session.past.list.lock().unwrap().clone(),
            config: screen.config(),
            drafts: Drafts::default(),
            to: SuggestionPlace::default(),
        };
        let look = up.look().await.unwrap();
        let PageContent::Browser { sheets, .. } = look.page().content else {
            panic!("rows are shown");
        };
        let read = lines(sheets.read(1, Sheet::default())).join("\n");
        reword("Use yarn").unwrap();
        let page = screen.open_page(look.page()).await.unwrap();
        let said = up
            .decide(
                page.as_ref(),
                &screen,
                page::ACCEPT,
                look.offer(&format!("suggestion:{}", ids[0])).unwrap(),
            )
            .await;
        assert_eq!(said.unwrap(), "It changed meanwhile. Read it once more");
        read
    };
    let parts = [
        "Written by the model in a review.\n# It said before\nUse pnpm\n# You said",
        "# Noted in a review\nonly in the tests",
    ];
    for part in parts {
        assert!(shown.contains(part), "{shown}");
    }
    runs(&slash, "", &screen, &world).await;
    let one = &world.reflection.suggestions()[0];
    assert_eq!((one.says().as_str(), &one.before), ("Use pnpm 9", &None));
}

#[tokio::test]
async fn setup_opens_from_the_page_and_by_its_name() {
    let world = World::new();
    let screen = Screen::doing([Does::Act(page::SETUP, ""), Does::Back, Does::Back]);
    runs(&on(&world), "", &screen, &world).await;
    let pages = screen.shown.pages.lock().unwrap().len();
    assert_eq!(pages, 2);
    let screen = Screen::doing([Does::Back]);
    runs(&on(&world), " setup ", &screen, &world).await;
    assert!(screen.page().starts_with("- Reflection: On"));
}

#[tokio::test]
async fn what_it_cannot_show_is_said() {
    let world = World::new();
    let says = async |slash: &ReflectSlash, args: &str, plain: bool| {
        let screen = Screen {
            plain,
            ..Screen::default()
        };
        runs(slash, args, &screen, &world).await;
        screen.said.into_inner().unwrap().join("\n")
    };
    assert!(
        says(&on(&world), "now", false)
            .await
            .contains("/reflect setup")
    );
    assert!(
        says(&ReflectSlash::Refused, "", false)
            .await
            .contains("trust")
    );
    assert_eq!(
        says(&on(&world), "", true).await,
        "Reflection has read no session yet"
    );
    world.notes.broken.store(true, Ordering::SeqCst);
    assert!(
        says(&on(&world), "", false)
            .await
            .contains("no such folder")
    );

    let without = Reflection {
        kept: world.reflection.kept.clone(),
        project: String::new(),
        settings: world.reflection.settings.clone(),
        memories: ServiceHandle::default(),
        root: None,
        context: ServiceHandle::default(),
        workflows: ServiceHandle::default(),
        agents: ServiceHandle::default(),
        skills: ServiceHandle::default(),
        hooks: ServiceHandle::default(),
        servers: ServiceHandle::default(),
        github: ServiceHandle::default(),
        hub: Arc::default(),
    };
    // The rest works without the memory plugin.
    assert_eq!(
        says(&ReflectSlash::On(Arc::new(without)), "", true).await,
        "Reflection has read no session yet"
    );
}

#[test]
fn help_says_what_it_is() {
    let slash = ReflectSlash::Refused;
    assert_eq!(
        (slash.name(), slash.usage(), slash.opens()),
        ("reflect", "[here|review|setup]", true)
    );
    assert!(slash.details().contains("/reflect setup"));
    assert_eq!(
        slash.activity(),
        CommandActivity::new("Opening reflection").with_form("here", "Reading this session")
    );
}

#[tokio::test]
async fn a_suggestion_goes_to_a_branch_unless_the_owner_puts_it_elsewhere() {
    let world = suggest::tests::world("- Be kind\n");
    let root = world.reflection.root.clone().unwrap();
    crate::branch::tests::repository(&root);
    let ids = offered(&world);
    let screen = Screen::doing([
        act(page::ACCEPT, &ids[0]),
        act(page::PLACE, &ids[1]),
        act(page::PULL, &ids[0]),
        act(page::TAKE_BACK, &ids[0]),
        act(page::PLACE, &ids[0]),
        act(page::ACCEPT, &ids[0]),
        act(page::TAKE_BACK, &ids[0]),
        Does::Back,
    ]);
    runs(&on(&world), "", &screen, &world).await;
    assert_eq!(
        screen.told(),
        [
            "It is on reflect/use-pnpm now. Your open files are as they were",
            "Creating the pull request",
            "The github plugin is off, so Servo cannot open one",
            "It is there to decide on again",
            "Done, and not committed. It works from the next session on",
            "It is there to decide on again",
        ]
    );
    let text = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert_eq!(text, "- Be kind\n");
    let pages = screen.shown.pages.lock().unwrap();
    let read = |page: usize, row: usize| {
        let PageContent::Browser { sheets, .. } = &pages[page].content else {
            panic!("it has rows");
        };
        lines(sheets.read(row, Sheet::Details)).join("\n")
    };
    let first = read(0, 1);
    let places = "Where it goes\n\u{203a} A new branch      reflect/use-pnpm\n  Your open files   On main, \
                  without a commit";
    assert!(first.contains(places), "{first}");
    assert!(
        first.contains("It works once the branch is merged."),
        "{first}"
    );
    let accepted = read(1, 3);
    for says in ["reflect/use-pnpm", "None yet", "Press p and Servo pushes"] {
        assert!(accepted.contains(says), "{accepted}");
    }
    let other = read(2, 1);
    assert!(
        other.contains("  A new branch      reflect/ask-before-git-push\n\u{203a} Your last branch  reflect/use-pnpm"),
        "{other}"
    );
}
