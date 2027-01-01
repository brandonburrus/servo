use super::*;
use crate::testing::{Owner, World};

fn shows(world: &World) -> Option<String> {
    let line = Line::new(Arc::clone(&world.hub));
    line.shown(&*world.session);
    let spans = line.render(&PromptAdornmentEnv::new("/", "m"))?;
    Some(spans.iter().map(|span| span.text.as_str()).collect())
}

#[tokio::test]
async fn it_says_how_the_plan_stands() {
    let world = World::new();
    assert_eq!(shows(&world), None);
    world.starts().await;
    assert_eq!(shows(&world).unwrap(), "Plan: Planning");
    world.proposes(&["One", "Two"], "", Owner::Later("")).await;
    assert_eq!(shows(&world).unwrap(), "Plan: Needs you");
    let world = World::works_on(&["One", "Two"]).await;
    let track = world.track();
    let first = ["1".to_owned()];
    track
        .mark(
            &first,
            servo_agent_plugin_sdk::protocol::TaskState::Failed,
            Some("no"),
        )
        .await
        .unwrap();
    assert_eq!(shows(&world).unwrap(), "Plan: 0 of 2, 1 failed");
}
