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
        .prepare(&way, Settings::NOTHING)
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
    let tip = world.commit("retry", ".github/ci.yml", "on: push\n", "Add checks");
    world.answer(None);
    let refused = open(&world, &track).await;
    assert_eq!(refused, Err("the owner did not want it pushed".to_owned()));
    let question = &world.questions()[0];
    assert_eq!(
        question.title.as_deref(),
        Some("Push retry and open a pull request?")
    );
    assert!(question.question.contains("Add checks"), "{question:?}");
    assert!(
        question
            .look
            .warning
            .as_deref()
            .is_some_and(|says| says.contains(".github/ci.yml"))
    );
    assert!(
        open(&world, &track)
            .await
            .expect_err("no more")
            .contains("only once")
    );
    let there = git(&world.hall.bare, &["branch", "--list", "retry"]);
    assert_eq!(there, "", "{tip} is not on GitHub");
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    assert!(
        world
            .heard
            .all()
            .contains("the turn ended without a pull request")
    );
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
async fn one_that_failed_can_be_tried_again_once_the_owner_writes() {
    let world = World::new();
    let track = asked(&world).await;
    let refused = open(&world, &track).await.expect_err("refused");
    assert!(refused.contains("is the default branch"), "{refused}");
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    world.commit("retry", "b.txt", "b\n", "B");
    world.gh_says("echo '{\"number\":330}'");
    // A turn that the owner didn't start has no say in it.
    track.state().turn = Some(TurnId::from("wake"));
    let refused = open(&world, &track).await.expect_err("refused");
    assert!(refused.contains("only in the turn that"), "{refused}");
    track.turn_ended(&TurnId::from("wake"), TurnReason::Completed);

    let says = track.tell().expect("the model hears of it");
    assert!(says.contains("`auto-merge open` works again"), "{says}");
    track.state().turn = Some(TurnId::from("other"));
    track.turn_ended(&TurnId::from("other"), TurnReason::Completed);
    track.state().turn = Some(TurnId::from("wake"));
    assert!(open(&world, &track).await.is_err(), "that turn is over");
    track.turn_ended(&TurnId::from("wake"), TurnReason::Completed);

    assert_eq!(track.tell(), None, "it is told once");
    track.state().turn = Some(TurnId::from("mine"));
    open(&world, &track).await.expect("opened");
    track.turn_ended(&TurnId::from("mine"), TurnReason::Completed);
    track.tell();
    track.state().turn = Some(TurnId::from("later"));
    assert!(open(&world, &track).await.is_err(), "it is open already");
}

#[tokio::test]
async fn what_the_owner_did_not_want_is_not_tried_again() {
    let world = World::new();
    let track = asked(&world).await;
    open(&world, &track)
        .await
        .expect_err("on the default branch");
    world.commit("retry", ".github/ci.yml", "on: push\n", "Add checks");
    world.answer(None);
    let refused = open(&world, &track).await;
    assert_eq!(refused, Err("the owner did not want it pushed".to_owned()));
    track.turn_ended(&TurnId::from("own_1"), TurnReason::Completed);
    assert_eq!(track.tell(), None);
    track.state().turn = Some(TurnId::from("mine"));
    assert!(open(&world, &track).await.is_err());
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
