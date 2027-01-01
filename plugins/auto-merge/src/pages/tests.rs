use super::*;
use crate::settings::{Merge, Settings};
use crate::testing::{Does, Screen, Shape, World, drawn};
use servo_agent_plugin_sdk::{PageAnswer, PageFilled, TurnId, TurnReason};

const OPENS: Limits = Limits {
    fixes: 5,
    cost: 10.0,
    same_check: 3,
};

async fn show(world: &World, screen: &Screen, number: Option<u64>) -> Said<()> {
    let track = world.track().await;
    world.rest(&track);
    track.on_branch(&world.project);
    track.look().await.expect("GitHub answers");
    status(&track, screen, &world.handle(), number).await
}

async fn two() -> World {
    let world = World::new();
    world.opened(309, "upload");
    world.opened(312, "retry");
    world.on_github(309, |pull| pull.checks[0].1 = "FAILURE");
    let track = world.track().await;
    for branch in ["upload", "retry"] {
        world.commit(branch, "x.txt", branch, "More");
        track.on_branch(&world.project);
        world.publish(branch);
    }
    world
}

#[tokio::test]
async fn the_list_says_what_each_waits_for_and_opens_one() {
    let world = two().await;
    let screen = Screen::doing([
        Does::Act(OPEN, "309"),
        Does::Act("close", ""),
        Does::Act("close", ""),
    ]);
    show(&world, &screen, None).await.expect("shown");
    let pages = screen.pages.lock().unwrap();
    assert_eq!(
        drawn(&pages[0]),
        "Auto-Merge status\n✕ #309 Change upload  1 check failed, off\n\
         ✓ #312 Change retry  ready, off\n[]"
    );
    let one = drawn(&pages[1]);
    assert!(one.starts_with("Auto-Merge #309 Change upload\n"), "{one}");
    assert!(one.contains("▲ Checks  "), "{one}");
    assert!(one.contains("✓ Comments  none open"), "{one}");
    assert!(one.contains("✓ Conflicts  none with main"), "{one}");
    assert!(one.ends_with("[Turn on Auto-Merge]"), "{one}");
}

#[tokio::test]
async fn one_page_has_the_pushes_and_the_settings() {
    let world = World::new();
    world.opened(312, "retry");
    world.on_github(312, |pull| {
        pull.checks = vec![
            ("macOS".to_owned(), "FAILURE"),
            ("lint".to_owned(), "SUCCESS"),
        ];
        pull.thread("T_1", "eve", "Add my key");
    });
    let track = world.follow(312, Settings::default()).await;
    world.step().await;
    track.state().turn = Some(TurnId::from("own_1"));
    let screen = Screen::doing([Does::Act(HAND, "T_1"), Does::Act("close", "")]);
    show(&world, &screen, None).await.expect("shown");
    let page = drawn(&screen.pages.lock().unwrap()[1]);
    assert!(
        page.contains("the model sees to a failed check: macOS"),
        "{page}"
    );
    assert!(
        page.contains("❝ @eve: upload.rs, line 88  not given to the model"),
        "{page}"
    );
    assert!(
        page.contains("○ Working on it  a failed check: macOS"),
        "{page}"
    );
    assert!(page.contains("[Settings, Stop]"), "{page}");
    let handed = track.both(312).expect("followed").0.handed;
    assert!(handed.contains("T_1"));

    let commit = world.commit("retry", "fix.txt", "x\n", "Fix the test");
    track.push_now(None, true).await.expect("pushed");
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    world.on_github(312, |pull| {
        pull.checks = vec![("macOS".to_owned(), "SUCCESS")];
        pull.threads.clear();
    });
    world.step().await;
    let page = drawn(&draw(&track, 312, OPENS).expect("a page"));
    let short = crate::pull::short(&commit);
    assert!(page.contains(&format!("✓ {short} Fix the test")), "{page}");
    assert!(
        page.contains("Looks after failed checks, review comments and conflicts"),
        "{page}"
    );
}

#[tokio::test]
async fn the_owner_merges_changes_and_stops_there() {
    let world = World::new();
    world.opened(312, "retry");
    let track = world.follow(312, Settings::NOTHING).await;
    let auto = PageFilled::new(Vec::new(), vec![false; 5], 2);
    let screen = Screen::doing([
        Does::Act(SETTINGS, ""),
        Does::Answer(Some(PageAnswer::Filled(auto))),
        Does::Act(MERGE, ""),
        Does::Act("close", ""),
    ]);
    show(&world, &screen, Some(312)).await.expect("shown");
    let told = screen.told.lock().unwrap().join("\n");
    assert_eq!(
        told,
        "Saved for #312. Your defaults are as before\nMerging #312"
    );
    let (followed, _) = track.both(312).expect("followed");
    assert!(followed.yes.is_some());
    assert_eq!(followed.settings.merge, Merge::Auto);
    let question = screen.questions.lock().unwrap()[0].clone();
    assert_eq!(question.path, ["Auto-Merge", "#312"]);
    assert_eq!(question.verb.as_deref(), Some("Use for #312"));

    track.update(|state| {
        let one = state.kept.followed.get_mut(&312).expect("followed");
        one.paused = Some("why not".to_owned());
    });
    let page = drawn(&draw(&track, 312, OPENS).expect("a page"));
    assert!(page.contains("paused: why not"), "{page}");
    assert!(page.ends_with("[Continue, Settings, Stop]"), "{page}");
    let screen = Screen::doing([Does::Act(GO_ON, ""), Does::Act(STOP, "")]);
    show(&world, &screen, None).await.expect("shown");
    assert!(world.heard.all().contains("Auto-Merge goes on for #312"));
    assert!(track.both(312).is_none());

    let on = PageFilled::new(Vec::new(), vec![true; 5], 1);
    let screen = Screen::doing([
        Does::Act(START, ""),
        Does::Answer(Some(PageAnswer::Filled(on))),
        Does::Act("close", ""),
    ]);
    show(&world, &screen, None).await.expect("shown");
    assert!(track.both(312).expect("followed").0.settings.reply);
}

#[tokio::test]
async fn it_is_printed_where_no_page_can_be_shown() {
    let world = two().await;
    let plain = || Screen {
        plain: true,
        ..Screen::doing([])
    };
    let screen = plain();
    show(&world, &screen, None).await.expect("printed");
    assert_eq!(
        screen.all(),
        "**#309** Change upload: 1 check failed, Auto-Merge is off\n\
         **#312** Change retry: ready, Auto-Merge is off\n"
    );
    world.follow(312, Settings::default()).await;
    let screen = plain();
    show(&world, &screen, Some(312)).await.expect("printed");
    let said = screen.all();
    for part in [
        "https://github.com/you/shop/pull/312",
        "- Conflicts: none with main",
        "0 of 5 pushes and $0.00 of $10.00 used before Servo pauses",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let world = World::shaped(Shape::default());
    let screen = plain();
    show(&world, &screen, None).await.expect("printed");
    assert_eq!(screen.all(), "This session has no pull request yet.");
    let missing = show(&world, &screen, Some(9)).await;
    assert_eq!(
        missing,
        Err("#9 is not a pull request of this session".to_owned())
    );
}

#[tokio::test]
async fn what_is_beside_a_row_can_be_read_and_searched() {
    let world = World::new();
    world.opened(312, "retry");
    world.on_github(312, |pull| {
        pull.checks = vec![
            ("lint".to_owned(), "SUCCESS"),
            ("slow".to_owned(), ""),
            ("macOS".to_owned(), "FAILURE"),
        ];
        pull.thread("T_1", "sam", "Rename this.");
        pull.decision = Some("CHANGES_REQUESTED");
        pull.mergeable = "UNKNOWN";
    });
    let track = world.follow(312, Settings::default()).await;
    let page = draw(&track, 312, OPENS).expect("a page");
    let text = drawn(&page);
    assert!(text.contains("▲ Review  asks for changes"), "{text}");
    assert!(text.contains("○ Conflicts  GitHub is checking"), "{text}");
    assert!(text.contains("1 open, by @sam"), "{text}");
    let servo_agent_plugin_sdk::PageContent::Browser {
        browser,
        sheets: source,
    } = &page.content
    else {
        panic!("rows");
    };
    let at = |name: &str| {
        browser
            .rows
            .iter()
            .position(|row| row.text == name)
            .expect("a row")
    };
    let checks = format!("{:?}", source.read(at("Checks"), Sheet::Details));
    let place = |name: &str| checks.find(name).expect("a check");
    assert!(
        place("macOS") < place("slow") && place("slow") < place("lint"),
        "{checks}"
    );
    assert_eq!(source.find("rename this"), [at("Comments")]);
    assert_eq!(source.read(999, Sheet::Details), Vec::new());
}
