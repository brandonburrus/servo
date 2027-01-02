use super::*;
use crate::testing::{Shape, World};

fn text(world: &World) -> String {
    let track = world.hub.known().expect("it is known");
    let spans = spans(&track.state());
    spans.iter().map(|span| span.text.as_str()).collect()
}

#[tokio::test]
async fn each_pull_request_has_its_number_and_its_marks() {
    let world = World::new();
    for (number, branch) in [
        (312, "retry"),
        (309, "upload"),
        (320, "draft"),
        (300, "old"),
    ] {
        world.opened(number, branch);
    }
    world.on_github(309, |pull| {
        pull.checks = ["FAILURE", "", "SUCCESS", "FAILURE"]
            .iter()
            .enumerate()
            .map(|(at, how)| (format!("check {at}"), *how))
            .collect();
        pull.thread("T_1", "sam", "?");
    });
    world.on_github(320, |pull| {
        pull.draft = true;
        pull.checks[0].1 = "";
    });
    let track = world.track().await;
    for branch in ["retry", "upload", "draft", "old"] {
        world.commit(branch, "x.txt", branch, "More");
        track.on_branch(&world.project);
    }
    track.look().await.expect("GitHub answers");
    world.on_github(300, |pull| pull.state = "MERGED");
    track.look().await.expect("GitHub answers");
    assert_eq!(
        text(&world),
        "PRs: #320 ⋯ 0/1, #309 ✕2 ⋯ 3/4 ❝1, #312 ✓, #300"
    );

    let state = track.state();
    let spans = spans(&state);
    let link = spans[1].link.as_deref();
    assert_eq!(link, Some("https://github.com/you/shop/pull/320"));
    assert_eq!(spans[1].role, Role::Dim, "a draft");
    let turning: Vec<&str> = spans
        .iter()
        .filter(|span| span.turning)
        .map(|span| &*span.text)
        .collect();
    assert_eq!(turning, ["⋯", "⋯"]);
    assert_eq!(
        spans.iter().filter(|span| span.item).count(),
        4,
        "each can be left out"
    );
    let tones: Vec<Role> = Mark::of(&state.pulls[&309])
        .into_iter()
        .map(Mark::tone)
        .collect();
    assert_eq!(tones, [Role::Alert, Role::Accent, Role::Warn]);
}

#[tokio::test]
async fn it_begins_to_look_once_it_is_shown_and_draws_nothing_before() {
    let world = World::new();
    world.opened(312, "retry");
    let line = Line {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    assert_eq!(
        (line.id(), line.slot()),
        ("pull-requests", PromptAdornmentSlot::BelowRight)
    );
    let draws = || line.render(&PromptAdornmentEnv::new("/", "gpt")).is_some();
    assert!(!draws());
    line.shown(&*world.session);
    let track = world.hub.known().expect("it is known");
    assert!(!draws(), "GitHub has not answered");
    assert!(track.state().worker.is_some());
    let mut changes = track.changes();
    while !draws() {
        changes.changed().await.expect("it changes");
    }
    assert_eq!(text(&world), "PRs: #312 ✓");

    let world = World::shaped(Shape {
        depth: 1,
        ..Shape::default()
    });
    let line = Line {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    line.shown(&*world.session);
    assert!(
        world.hub.known().is_none(),
        "an agent has no line of its own"
    );
}
