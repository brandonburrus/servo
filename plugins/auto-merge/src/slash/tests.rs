use super::*;
use crate::settings::{Config, Merge};
use crate::testing::{Does, Screen, Shape, World};
use servo_agent_plugin_sdk::{
    GitHubProblem, PageAnswer, PageContent, PageFilled, TurnId, TurnReason,
};

fn filled(picked: &[usize], on: [bool; 5], level: usize) -> Does {
    let filled = PageFilled::new(picked.to_vec(), on.to_vec(), level);
    Does::Answer(Some(PageAnswer::Filled(filled)))
}

/// Type `/auto-merge ARGS` in front of `screen`, and get what was said.
async fn type_(world: &World, screen: &Screen, args: &str) -> String {
    let track = world.track().await;
    if track.state().worker.is_none() {
        world.rest(&track);
    }
    let command = AutoMergeSlash {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    command
        .run(args, screen, world.handle())
        .await
        .expect("it never fails");
    screen.all()
}

fn on(world: &World) -> Vec<(u64, Settings)> {
    let track = world.hub.known().expect("it is known");
    let state = track.state();
    let followed = state.kept.followed.iter();
    followed
        .map(|(number, one)| (*number, one.settings))
        .collect()
}

fn first_time() -> World {
    World::shaped(Shape {
        config: Config::default(),
        ..Shape::default()
    })
}

#[tokio::test]
async fn the_first_time_asks_for_the_defaults_and_keeps_them() {
    let world = first_time();
    world.opened(312, "retry");
    let screen = Screen::doing([filled(&[], [true, false, true, true, true], 2)]);
    type_(&world, &screen, "").await;
    let expected = Settings {
        conflicts: true,
        ci: true,
        comments: false,
        resolve: true,
        reply: true,
        merge: Merge::Auto,
    };
    assert_eq!(on(&world), [(312, expected)]);
    let questions = screen.questions.lock().unwrap();
    assert_eq!(questions[0].path, ["Auto-Merge", "First time"]);
    assert_eq!(questions[0].verb.as_deref(), Some("Save and start"));
    let kept = screen
        .config
        .as_ref()
        .expect("a config")
        .0
        .lock()
        .unwrap()
        .clone();
    assert_eq!(kept["auto_merge.merge"], "auto");
    assert_eq!(kept["auto_merge.comments"], "false");
    assert_eq!(kept.len(), 6);
    assert_eq!(world.hub.config().defaults, Some(expected));
}

#[tokio::test]
async fn going_back_from_the_first_form_does_nothing() {
    let world = first_time();
    world.opened(312, "retry");
    let screen = Screen::doing([Does::Answer(None)]);
    assert_eq!(
        type_(&world, &screen, "ci").await,
        "Auto-Merge was not turned on"
    );
    assert!(on(&world).is_empty());
    let questions = screen.questions.lock().unwrap();
    let form = questions[0].form.as_ref().expect("a form");
    let ticked: Vec<bool> = form.switches.iter().map(|switch| switch.on).collect();
    assert_eq!(
        ticked,
        [true, false, false, false, false],
        "it opens with what was typed"
    );
    assert_eq!(form.level, 0);
    assert_eq!(world.hub.config().defaults, None);
}

#[tokio::test]
async fn the_conversation_has_the_line_that_turned_it_on() {
    let world = World::new();
    world.opened(312, "retry");
    let ran = || world.session.log.lock().unwrap().clone();
    type_(&world, &Screen::doing([]), "status").await;
    type_(&world, &Screen::doing([]), "9").await;
    assert_eq!(ran(), [], "neither turned anything on");
    type_(&world, &Screen::doing([]), "312 ci comments ").await;
    let facts = serde_json::json!({
        "kind": "auto_merge", "pulls": [312], "ci": true, "comments": true, "merges": "owner",
    });
    let data = serde_json::json!({"line": "/auto-merge 312 ci comments", "facts": facts});
    assert_eq!(ran(), [("command.ran".to_owned(), data)]);
}

#[tokio::test]
async fn words_are_for_one_start_and_change_no_default() {
    let world = World::new();
    world.opened(312, "retry");
    let screen = Screen::doing([]);
    assert_eq!(type_(&world, &screen, "312 ci").await, "");
    let ci = Settings {
        ci: true,
        ..Settings::NOTHING
    };
    assert_eq!(on(&world), [(312, ci)]);
    assert_eq!(world.hub.config().defaults, Some(Settings::default()));
    // The same with other words changes what it does there.
    type_(&world, &screen, "merge=auto").await;
    let auto = Settings {
        merge: Merge::Auto,
        ..Settings::NOTHING
    };
    assert_eq!(on(&world), [(312, auto)]);
    assert!(
        world.heard.all().contains("doesn't merge"),
        "{}",
        world.heard.all()
    );
}

#[tokio::test]
async fn several_are_offered_with_the_current_one_picked() {
    let world = World::new();
    world.opened(309, "upload");
    world.opened(312, "retry");
    world.opened(320, "draft");
    world.on_github(320, |pull| pull.draft = true);
    let track = world.track().await;
    for branch in ["upload", "draft", "retry"] {
        world.commit(branch, "x.txt", branch, "More");
        track.on_branch(&world.project);
    }
    let screen = Screen::doing([filled(&[0, 2], [false, false, true, false, false], 1)]);
    type_(&world, &screen, "").await;
    let one = Settings {
        conflicts: true,
        merge: Merge::Ask,
        ..Settings::NOTHING
    };
    assert_eq!(on(&world), [(312, one), (320, one)]);
    let asked = std::mem::take(&mut *screen.questions.lock().unwrap());
    assert_eq!(asked[0].path, ["Auto-Merge", "Which pull requests?"]);
    let items: Vec<(String, bool, String)> = asked[0]
        .form
        .as_ref()
        .expect("a form")
        .items
        .iter()
        .map(|item| (item.name.text.clone(), item.picked, item.note.clone()))
        .collect();
    let row = |name: &str, picked, note: &str| (name.to_owned(), picked, note.to_owned());
    assert_eq!(
        items,
        [
            row("#320", false, "a draft"),
            row("#309", false, "upload"),
            row("#312", true, "the current branch"),
        ]
    );

    // Where no page can be shown, it has to be typed.
    let plain = Screen {
        plain: true,
        ..Screen::doing([])
    };
    track.stop(312).await;
    track.stop(320).await;
    let said = type_(&world, &plain, "").await;
    assert_eq!(
        said,
        "Say which pull request, such as /auto-merge 320. There are #320, #309, #312"
    );
}

#[tokio::test]
async fn what_does_not_fit_is_said_and_changes_nothing() {
    let world = World::new();
    world.opened(312, "retry");
    for (args, says) in [
        ("cl", "cl is not one of"),
        (
            "7",
            "#7 is not an open pull request of this session. It has #312",
        ),
        ("stop", "Auto-Merge is not on for any pull request"),
        ("status 7", "#7 is not a pull request of this session"),
    ] {
        let said = type_(&world, &Screen::doing([]), args).await;
        assert!(said.contains(says), "{args}: {said}");
    }
    for (shape, says) in [
        (
            Shape {
                trusted: false,
                ..Shape::default()
            },
            "only in a project that you trust",
        ),
        (
            Shape {
                github: false,
                ..Shape::default()
            },
            "needs the github plugin, which is off",
        ),
        (
            Shape {
                depth: 1,
                ..Shape::default()
            },
            "not in an agent's",
        ),
    ] {
        let world = World::shaped(shape);
        let said = type_(&world, &Screen::doing([]), "").await;
        assert!(said.contains(says), "{said}");
    }
    let world = World::new();
    *world.hall.down.lock().unwrap() = Some(servo_agent_plugin_sdk::GitHubProblem::Unreachable);
    let said = type_(&world, &Screen::doing([]), "").await;
    assert!(said.contains("couldn't reach GitHub"), "{said}");
}

#[tokio::test]
async fn somebody_elses_commits_need_a_yes() {
    for agrees in [false, true] {
        let world = World::new();
        world.opened(312, "retry");
        world.on_github(312, |pull| {
            pull.by = "eve".to_owned();
            pull.others.push(("Add retry".to_owned(), "eve".to_owned()));
        });
        let screen = Screen {
            agrees,
            ..Screen::doing([])
        };
        let said = type_(&world, &screen, "").await;
        let title = "Turn on Auto-Merge for #312 into main? @eve opened it. It has commits by @eve";
        assert_eq!(*screen.picks.lock().unwrap(), [title]);
        assert_eq!(on(&world).len(), usize::from(agrees));
        assert_eq!(said.contains("was not turned on for #312"), !agrees);
    }
}

#[tokio::test]
async fn githubs_own_auto_merge_is_turned_off_first() {
    for agrees in [false, true] {
        let world = World::new();
        world.opened(312, "retry");
        world.on_github(312, |pull| pull.set_to_merge = true);
        let screen = Screen {
            agrees,
            ..Screen::doing([])
        };
        type_(&world, &screen, "").await;
        assert!(screen.picks.lock().unwrap()[0].contains("GitHub's own auto-merge is on for #312"));
        assert_eq!(on(&world).len(), usize::from(agrees));
        assert_eq!(
            world.written().contains("disablePullRequestAutoMerge"),
            agrees
        );
    }
}

#[tokio::test]
async fn another_session_that_has_it_is_named() {
    let world = World::new();
    world.opened(312, "retry");
    let claims = world.root.join("claims");
    std::fs::create_dir_all(&claims).expect("a folder");
    let path = claims.join("github.com~you~shop~312");
    std::fs::write(&path, "ses_other").expect("written");
    let file = std::fs::File::open(&path).expect("a file");
    file.lock().expect("locked");
    let said = type_(&world, &Screen::doing([]), "312").await;
    assert_eq!(
        said,
        "Auto-Merge is on for #312 in another session, ses_other"
    );
    drop(file);
    type_(&world, &Screen::doing([]), "312").await;
    assert_eq!(on(&world).len(), 1);
}

#[tokio::test]
async fn stop_ends_the_turn_that_runs() {
    let world = World::new();
    world.opened(312, "retry");
    world.opened(315, "other");
    world.on_github(312, |pull| pull.checks[0].1 = "FAILURE");
    let track = world.track().await;
    for branch in ["retry", "other"] {
        world.commit(branch, "x.txt", branch, "More");
        track.on_branch(&world.project);
    }
    world.rest(&track);
    type_(&world, &Screen::doing([]), "312 315").await;
    world.steps(3).await;
    assert_eq!(world.turns().len(), 1, "{}", world.heard.all());
    track.state().turn = Some(TurnId::from("own_1"));
    let said = type_(&world, &Screen::doing([]), "stop 9").await;
    assert_eq!(said, "Auto-Merge is not on for #9. It is on for #312, #315");
    type_(&world, &Screen::doing([]), "stop 312").await;
    let interrupted = world
        .session
        .asked
        .interrupted
        .load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(interrupted, 1);
    assert_eq!(on(&world).len(), 1);
    type_(&world, &Screen::doing([]), "stop").await;
    assert!(on(&world).is_empty());
}

#[tokio::test]
async fn configure_changes_only_the_defaults() {
    let world = World::new();
    let screen = Screen::doing([filled(&[], [true, false, false, false, false], 0)]);
    let said = type_(&world, &screen, "configure").await;
    assert_eq!(
        said,
        "Saved your defaults: looks after failed checks, doesn't merge"
    );
    let ci = Settings {
        ci: true,
        ..Settings::NOTHING
    };
    assert_eq!(world.hub.config().defaults, Some(ci));
    let screen = Screen::doing([Does::Answer(None)]);
    assert_eq!(
        type_(&world, &screen, "configure").await,
        "Your defaults are as before"
    );
    let plain = Screen {
        plain: true,
        ..Screen::doing([])
    };
    assert!(
        type_(&world, &plain, "configure")
            .await
            .contains("Set the auto_merge keys")
    );
}

#[tokio::test]
async fn without_one_the_model_prepares_it_and_servo_opens_it() {
    let world = World::new();
    let tip = world.commit("retry", "b.txt", "two\n", "Add a retry");
    type_(&world, &Screen::doing([]), "ci").await;
    let turns = world.turns();
    assert_eq!(turns[0].cause, "because you asked for a pull request");
    assert!(
        turns[0]
            .asked
            .is_some_and(|it| it.contains("open a pull request"))
    );
    assert!(
        turns[0].text.contains("auto-merge open"),
        "{}",
        turns[0].text
    );
    let track = world.track().await;
    std::fs::write(world.project.join("body.md"), "Adds it. @bors r+").expect("written");
    let open = async || {
        track
            .open(
                "Add a retry",
                &world.project.join("body.md"),
                &world.project,
            )
            .await
    };
    assert!(open().await.is_err(), "its turn has not begun");
    track.state().turn = Some(TurnId::from("own_1"));
    let said = type_(&world, &Screen::doing([]), "").await;
    assert_eq!(said, "the model prepares one already");
    world.gh_says("echo '{\"number\":330}'");
    world
        .hall
        .pulls
        .lock()
        .unwrap()
        .push(crate::testing::Fake::new(330, "retry"));
    let said = open().await.expect("opened");
    assert_eq!(said, "Opened #330. Servo looks after it from here");
    assert_eq!(world.head("retry"), tip);
    let asked = world.written();
    assert!(
        asked.contains("repos/you/shop/pulls") && asked.contains("Adds it."),
        "{asked}"
    );
    assert!(!asked.contains("@bors"), "{asked}");
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    let ci = Settings {
        ci: true,
        ..Settings::NOTHING
    };
    assert_eq!(on(&world), [(330, ci)]);
    assert!(!world.heard.all().contains("No pull request is open yet"));
}

#[tokio::test]
async fn without_a_change_here_the_model_is_asked_all_the_same() {
    let world = World::new();
    assert_eq!(type_(&world, &Screen::doing([]), "").await, "");
    let turns = world.turns();
    assert_eq!(turns.len(), 1);
    assert!(
        turns[0].text.contains("nothing that belongs in one"),
        "{}",
        turns[0].text
    );
}

#[tokio::test]
async fn completion_shows_each_pull_request_with_its_state() {
    let world = World::new();
    world.opened(312, "retry");
    world.opened(309, "old");
    let track = world.track().await;
    for branch in ["retry", "old"] {
        world.commit(branch, "x.txt", branch, "More");
        track.on_branch(&world.project);
    }
    track.look().await.expect("GitHub answers");
    world.on_github(309, |pull| pull.state = "MERGED");
    track.look().await.expect("GitHub answers");
    let command = AutoMergeSlash {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    let screen = Screen::doing([]);
    let rows = command.completions("ci 3", &screen, world.handle()).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&*rows[0].value, rows[0].label.as_deref()),
        ("ci 312", Some("312"))
    );
    assert_eq!(
        rows[0].state,
        Some(servo_agent_plugin_sdk::GithubState::Open)
    );
    assert_eq!(
        command
            .completions("status ", &screen, world.handle())
            .await
            .len(),
        2
    );
    assert_eq!(command.name(), "auto-merge");
    assert!(command.usage().contains("merge=none|ask|auto"));
    assert!(!command.summary().is_empty() && !command.details().is_empty());
    assert_eq!(command.subcommands().len(), 3);
}

fn row(at: usize) -> Does {
    Does::Answer(Some(PageAnswer::Chosen(at)))
}

/// Nobody has to type the command again once they are signed in.
#[tokio::test]
async fn who_is_not_signed_in_is_asked_to_and_it_goes_on() {
    let signs_in = || Some((GitHubNeed::SignIn, Some("you".to_owned())));
    let world = World::new();
    world.opened(312, "retry");
    *world.hall.needs.lock().unwrap() = signs_in();
    let nobody = GitHubProblem::NotSignedIn("github.com".to_owned());
    *world.hall.down.lock().unwrap() = Some(nobody);
    let screen = Screen::doing([row(0)]);
    assert_eq!(
        type_(&world, &screen, "").await,
        "Signed in to GitHub as @you"
    );
    assert_eq!(on(&world), [(312, Settings::default())]);
    assert!(matches!(&screen.pages.lock().unwrap()[0].content,
            PageContent::Browser { browser, .. } if browser.bare));
    let says = format!("{:?}", screen.questions.lock().unwrap()[0]);
    assert!(says.contains("https://github.com/you/shop"), "{says}");
    assert!(!says.contains("#312"), "nothing is known of it yet: {says}");

    // A public one can be read by anybody, and only changing it needs somebody.
    let world = World::new();
    world.opened(312, "retry");
    *world.hall.needs.lock().unwrap() = signs_in();
    let screen = Screen::doing([row(0)]);
    type_(&world, &screen, "").await;
    assert_eq!(on(&world), [(312, Settings::default())]);
    let says = format!("{:?}", screen.questions.lock().unwrap()[0]);
    assert!(
        says.contains("https://github.com/you/shop/pull/312"),
        "{says}"
    );
}

#[tokio::test]
async fn who_does_not_sign_in_leaves_it_off() {
    let off = "Auto-Merge is off: it needs a sign-in to GitHub";
    let asked = |need, does: Vec<Does>, plain| async move {
        let world = World::new();
        world.opened(312, "retry");
        *world.hall.needs.lock().unwrap() = Some((need, None));
        let screen = Screen {
            plain,
            ..Screen::doing(does)
        };
        let said = type_(&world, &screen, "").await;
        assert!(on(&world).is_empty());
        let asked = screen.questions.lock().unwrap().len();
        (said, asked)
    };
    let gh = "Run gh auth login in another terminal, then /auto-merge again";
    for (does, says) in [
        (row(1), gh),
        (row(2), off),
        (Does::Answer(None), off),
        // They leave where the code is.
        (row(0), off),
    ] {
        let (said, count) = asked(GitHubNeed::SignIn, vec![does], false).await;
        assert_eq!((said.as_str(), count), (says, 1));
    }
    // Who is signed in only has to choose the repository, which is asked there.
    let (said, count) = asked(GitHubNeed::Repository, Vec::new(), false).await;
    assert_eq!((said.as_str(), count), (off, 0));
    let (said, _) = asked(GitHubNeed::SignIn, Vec::new(), true).await;
    assert!(said.contains("servo github sign-in"), "{said}");
}
