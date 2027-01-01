use super::*;
use crate::settings::Config;
use crate::testing::{Shape, World, git};

/// The model was asked to open a pull request, and its turn runs.
async fn asked(world: &World) -> Arc<Track> {
    let track = world.track().await;
    world.rest(&track);
    track.look().await.expect("GitHub answers");
    let (reader, repository) = track.able().await.expect("it can work");
    let way = Way { reader, repository };
    track
        .prepare(&way, Some(Settings::NOTHING), false)
        .await
        .expect("it is asked");
    track.state().turn = Some(TurnId::from("own_1"));
    std::fs::write(world.root.join("body.md"), "Body").expect("written");
    track
}

async fn open(world: &World, track: &Arc<Track>) -> Result<String, String> {
    track
        .open("Title", &world.root.join("body.md"), &world.project)
        .await
}

#[tokio::test]
async fn a_branch_that_cannot_be_opened_is_refused_and_can_be_tried_again() {
    let world = World::new();
    let track = asked(&world).await;
    let refused = open(&world, &track).await.expect_err("refused");
    assert_eq!(refused, "\"main\" is the default branch. Make another one");
    git(&world.project, &["checkout", "--quiet", "-b", "empty"]);
    let refused = open(&world, &track).await.expect_err("refused");
    assert_eq!(refused, "the branch has no commit that GitHub lacks");
    git(&world.project, &["checkout", "--quiet", "--detach"]);
    assert_eq!(
        open(&world, &track).await,
        Err("no branch is checked out".to_owned())
    );
    // GitHub has one by that name with other work.
    world.commit("retry", "a2.txt", "a\n", "A");
    world.publish("retry");
    git(&world.project, &["commit", "--quiet", "--amend", "-m", "B"]);
    let refused = open(&world, &track).await.expect_err("refused");
    assert!(
        refused.contains("GitHub has another branch called \"retry\""),
        "{refused}"
    );
    *world.hall.protected.lock().unwrap() = true;
    let refused = open(&world, &track).await.expect_err("refused");
    assert!(refused.contains("is a protected branch"), "{refused}");
    let missing = track
        .open("Title", &world.root.join("none"), &world.project)
        .await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn what_is_unusual_about_a_push_is_asked_first() {
    let world = World::new();
    let track = asked(&world).await;
    let tip = world.commit("retry", "key.txt", "sk-secret\n", "Add a key");
    world.answer(None);
    let refused = open(&world, &track).await;
    assert_eq!(
        refused,
        Err("the user didn't want it opened, so leave it".to_owned())
    );
    let question = &world.questions()[0];
    assert_eq!(
        question.title.as_deref(),
        Some("Push retry and open a pull request?")
    );
    assert!(question.question.contains("Add a key"), "{question:?}");
    assert!(
        question
            .look
            .warning
            .as_deref()
            .is_some_and(|says| says.contains("looks like a secret"))
    );
    assert!(
        open(&world, &track)
            .await
            .expect_err("no more")
            .contains("once the user has run /auto-merge")
    );
    let there = git(&world.hall.bare, &["branch", "--list", "retry"]);
    assert_eq!(there, "", "{tip} is not on GitHub");
}

#[tokio::test]
async fn one_that_github_does_not_show_yet_is_left_for_the_owner() {
    let world = World::new();
    let track = asked(&world).await;
    world.commit("retry", "b.txt", "b\n", "B");
    world.gh_says("echo '{\"message\":\"Validation Failed\"}'; echo 'gh: (HTTP 422)' >&2; exit 1");
    let refused = open(&world, &track).await;
    assert_eq!(
        refused,
        Err("GitHub refused it: Validation Failed".to_owned())
    );
    // The branch is there now, which the owner has to know of.
    world.answer(Some("Push and open it"));
    world.gh_says("echo '{\"number\":330}'");
    open(&world, &track).await.expect("opened");
    let warning = world.questions()[0]
        .look
        .warning
        .clone()
        .unwrap_or_default();
    assert!(
        warning.contains("retry is on GitHub already, without a pull request"),
        "{warning}"
    );
    assert!(
        world.heard.all().contains("/auto-merge 330 tracks it"),
        "{}",
        world.heard.all()
    );
}

#[tokio::test]
async fn a_session_without_a_sandbox_is_told_what_that_means() {
    let world = World::shaped(Shape {
        sandboxed: false,
        config: Config::default(),
        ..Shape::default()
    });
    world.opened(312, "retry");
    let track = world.follow(312, Settings::NOTHING).await;
    assert!(
        world
            .heard
            .all()
            .contains("the model's own commands can use your GitHub login")
    );
    world.heard.take();
    // The same settings again change nothing, and say what they are.
    track
        .follow(312, Settings::NOTHING)
        .await
        .expect("it is on");
    track.change(9, Settings::NOTHING);
    assert_eq!(
        world.heard.take(),
        "Auto-Merge is on for #312: doesn't merge"
    );
    assert!(track.follow(9, Settings::NOTHING).await.is_err());
}

#[tokio::test]
async fn only_so_many_branches_are_kept() {
    let world = World::new();
    let track = world.track().await;
    for at in 0..BRANCHES + 3 {
        git(
            &world.project,
            &["checkout", "--quiet", "-b", &format!("b{at}")],
        );
        track.on_branch(&world.project);
    }
    let kept = track.state().kept.branches.clone();
    assert_eq!(kept.len(), BRANCHES);
    assert_eq!(kept.last().map(String::as_str), Some("b22"));
    track.on_branch(Path::new("/"));
    assert_eq!(track.state().kept.branches, kept);
}

#[tokio::test]
async fn a_pull_request_of_a_sha256_project_is_opened() {
    let world = World::shaped(Shape {
        format: crate::git::ObjectFormat::Sha256,
        ..Shape::default()
    });
    let track = asked(&world).await;
    let tip = world.commit("retry", "b.txt", "b\n", "B");
    world.gh_says("echo '{\"number\":330}'");
    open(&world, &track).await.expect("opened");
    assert_eq!(world.head("retry"), tip);
}

#[tokio::test]
async fn one_can_be_opened_in_a_later_turn_and_another_only_after_a_yes() {
    let world = World::new();
    let track = asked(&world).await;
    let refused = open(&world, &track).await.expect_err("refused");
    assert!(refused.contains("is the default branch"), "{refused}");
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    world.heard.take();
    world.step().await;
    assert_eq!(
        world.heard.take(),
        "No pull request is open yet. Auto-Merge starts once there is one"
    );
    assert!(!world.is_held(), "nothing is left to look for");
    world.commit("retry", ".github/ci.yml", "on: push\n", "B");
    world.gh_says("echo '{\"number\":330}'");
    let idle = open(&world, &track).await.expect_err("refused");
    assert!(idle.contains("only while a turn of yours runs"), "{idle}");
    let known = |number, branch: &str| {
        let fake = crate::testing::Fake::new(number, branch);
        world.hall.pulls.lock().unwrap().push(fake);
    };
    known(330, "retry");
    track.state().turn = Some(TurnId::from("mine"));
    open(&world, &track).await.expect("opened");
    assert!(world.questions().is_empty());
    let doubts = track.state().kept.followed[&330].doubts.clone();
    assert!(
        doubts.iter().any(|says| says.contains(".github/ci.yml")),
        "{doubts:?}"
    );
    world.rest(&track);

    // The owner asked for one.
    world.commit("other", "c.txt", "c\n", "C");
    world.answer(Some("Don't push"));
    let refused = open(&world, &track).await.expect_err("refused");
    assert_eq!(refused, "the user didn't want it opened, so leave it");
    world.answer(Some("Push and open it"));
    known(331, "other");
    world.gh_says("echo '{\"number\":331}'");
    open(&world, &track).await.expect("opened");
    assert_eq!(world.questions()[1].look.warning, None);
    let kept = track.state().kept.clone();
    assert!(!kept.followed.contains_key(&331), "nobody turned it on");
    let heard = world.heard.all();
    assert!(heard.contains(". /auto-merge 331 tracks it"), "{heard}");
}

/// The model pushes and opens `number` by itself, from a checkout that Servo doesn't look at.
fn opens(world: &World, number: u64, change: impl FnOnce(&mut crate::testing::Fake)) {
    world.opened(number, "retry");
    git(&world.project, &["checkout", "--quiet", "main"]);
    world.on_github(number, change);
}

#[tokio::test]
async fn one_that_the_model_opens_in_its_own_way_is_followed_when_the_turn_ends() {
    let world = World::new();
    let track = asked(&world).await;
    opens(&world, 330, |_| {});
    track.printed("As in https://github.com/you/shop/pull/99999, which is none");
    track.printed("Creating it\nhttps://github.com/You/shop/pull/330\n");
    world.step().await;
    assert!(track.state().kept.followed.is_empty(), "its turn runs");
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    assert!(world.is_held(), "it stays until it has looked");
    world.step().await;
    let kept = track.state().kept.clone();
    assert_eq!(kept.followed[&330].settings, Settings::NOTHING);
    assert!(kept.followed[&330].doubts.is_empty());
    let heard = world.heard.all();
    assert!(heard.contains("Opened #330 Change retry"), "{heard}");
    assert!(heard.contains("Auto-Merge is on for #330"), "{heard}");
    assert!(!heard.contains("No pull request is open yet"), "{heard}");
    assert!(track.state().opening.is_none());
}

#[tokio::test]
async fn one_on_a_branch_of_the_session_needs_no_address() {
    let world = World::new();
    let track = asked(&world).await;
    world.commit("retry", ".github/ci.yml", "on: push\n", "B");
    world.publish("retry");
    track.on_branch(&world.project);
    let fake = crate::testing::Fake::new(330, "retry");
    world.hall.pulls.lock().unwrap().push(fake);
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    world.step().await;
    let doubts = track.state().kept.followed[&330].doubts.clone();
    assert!(
        doubts.iter().any(|says| says.contains(".github/ci.yml")),
        "{doubts:?}"
    );
}

#[tokio::test]
async fn an_address_that_a_command_printed_makes_no_other_one_the_sessions() {
    let old = |fake: &mut crate::testing::Fake| fake.created = jiff::Timestamp::UNIX_EPOCH;
    let theirs = |fake: &mut crate::testing::Fake| fake.by = "sam".to_owned();
    let forked = |fake: &mut crate::testing::Fake| fake.forked = true;
    let merged = |fake: &mut crate::testing::Fake| fake.state = "MERGED";
    let changes: [fn(&mut crate::testing::Fake); 4] = [old, theirs, forked, merged];
    for change in changes {
        let world = World::new();
        let track = asked(&world).await;
        opens(&world, 330, change);
        track.printed("https://github.com/you/shop/pull/330");
        track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
        world.step().await;
        let state = track.state();
        assert!(state.kept.followed.is_empty() && state.kept.numbers.is_empty());
        assert!(state.pulls.is_empty() && state.opening.is_some());
        drop(state);
        let heard = world.heard.all();
        assert!(heard.contains("No pull request is open yet"), "{heard}");
    }
}

#[tokio::test]
async fn one_that_the_owner_has_to_agree_to_is_only_offered() {
    let set = |fake: &mut crate::testing::Fake| fake.set_to_merge = true;
    let others = |fake: &mut crate::testing::Fake| {
        fake.others.push(("Add retry".to_owned(), "sam".to_owned()));
    };
    let changes: [fn(&mut crate::testing::Fake); 2] = [set, others];
    for change in changes {
        let world = World::new();
        let track = asked(&world).await;
        opens(&world, 330, change);
        track.printed("https://github.com/you/shop/pull/330");
        track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
        world.step().await;
        assert!(track.state().kept.followed.is_empty());
        let heard = world.heard.all();
        assert!(heard.contains("/auto-merge 330 tracks it"), "{heard}");
    }
}

#[tokio::test]
async fn only_addresses_of_this_repository_count_and_only_while_one_is_asked_for() {
    let world = World::new();
    let track = asked(&world).await;
    track.printed(
        "https://github.com/you/shop/pull/12/files https://github.com/me/shop/pull/13 \
         https://github.com/you/shop/pull/ https://github.com/you/shop/pull/x",
    );
    let named = track.state().opening.as_ref().expect("asked").named.clone();
    assert_eq!(named, std::collections::BTreeSet::from([12]));
    track.state().opening = None;
    track.printed("https://github.com/you/shop/pull/14");
    assert!(track.state().opening.is_none());
}

#[tokio::test]
async fn the_owner_hears_when_github_cannot_say_whether_there_is_one() {
    let world = World::new();
    let track = asked(&world).await;
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    *world.hall.down.lock().unwrap() = Some(servo_agent_plugin_sdk::GitHubProblem::RateLimit);
    world.step().await;
    world.step().await;
    let heard = world.heard.all();
    let says = "couldn't look for the new pull request";
    assert_eq!(heard.matches(says).count(), 1, "{heard}");
    assert!(!world.is_held());
    // It is still followed once it is found.
    *world.hall.down.lock().unwrap() = None;
    opens(&world, 330, |_| {});
    track.on_branch(&world.project);
    track.printed("https://github.com/you/shop/pull/330");
    world.step().await;
    assert!(track.state().kept.followed.contains_key(&330));
}

#[tokio::test]
async fn one_that_the_owner_only_wants_opened_is_not_followed() {
    let world = World::new();
    let track = asked(&world).await;
    track.update(|state| {
        let opening = state.opening.as_mut().expect("the model prepares one");
        opening.settings = None;
        opening.draft = true;
    });
    world.commit("retry", "b.txt", "b\n", "B");
    world.gh_says("echo '{\"number\":330}'");
    let said = open(&world, &track).await.expect("opened");
    assert_eq!(said, "Opened #330. The user looks after it from here");
    let sent = world.written();
    assert!(sent.contains(r#""draft":true"#), "{sent}");
    let state = track.state();
    assert!(state.opening.is_none() && state.kept.followed.is_empty());
    assert!(state.kept.numbers.contains(&330));
}

#[tokio::test]
async fn one_that_was_worked_on_in_another_folder_is_the_sessions() {
    let world = World::new();
    world.opened(330, "elsewhere");
    git(&world.project, &["checkout", "--quiet", "main"]);
    let track = world.track().await;
    track.on_branch(&world.project);
    track.look().await.expect("GitHub answers");
    assert!(!track.state().pulls.contains_key(&330));
    world
        .hall
        .worked
        .lock()
        .unwrap()
        .push("elsewhere".to_owned());
    track.look().await.expect("GitHub answers");
    assert!(track.state().pulls.contains_key(&330));
}
