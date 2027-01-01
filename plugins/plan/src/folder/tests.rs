use super::*;
use crate::testing::{World, plan};

async fn propose(world: &World) -> Result<String, String> {
    world.track().propose("").await
}

async fn started() -> World {
    let world = World::new();
    world.starts().await;
    world.writes(1, "plan.md", plan(&["One"]));
    world
}

#[tokio::test]
async fn every_file_comes_along_and_stays_as_it_was() {
    let world = started().await;
    let gif = b"GIF89a\x03\0\x02\0rest";
    world.writes(1, "a/picture.gif", gif);
    world.writes(1, "data.sql", "select 'sk-secret';");
    propose(&world).await.unwrap();
    world.writes(1, "data.sql", "drop table x;");
    let shown = world.facts();
    assert_eq!(shown.files, ["a/picture.gif", "data.sql"]);
    let copy = world.session.dir.join("plugins/plan/plans/1/1");
    let read = |name: &str| std::fs::read(copy.join(name)).unwrap();
    assert_eq!(read("data.sql"), b"select '[redacted]';");
    assert_eq!(read("a/picture.gif"), gif);
}

#[tokio::test]
async fn what_can_not_come_along_is_refused_by_name() {
    let refused = [
        ("page.html", "<p>", "page.html can't come with a plan"),
        ("tool", "\0\x01", "tool can't come with a plan"),
        ("broken.png", "text", "broken.png is no picture"),
        (
            "notes.md",
            "see $SESSION/scratch/schema.sql.",
            "notes.md names $SESSION/scratch/schema.sql, which doesn't go with the plan. Copy it to $SESSION/plan/1 and name it there.",
        ),
        ("more.md", "see `$TMPDIR/x`", "more.md names $TMPDIR/x,"),
    ];
    for (name, what, expected) in refused {
        let world = started().await;
        world.writes(1, name, what);
        let problem = propose(&world).await.unwrap_err();
        assert!(problem.contains(expected), "{problem}");
        assert!(world.said().len() == 1, "nothing is shown");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn no_link_leads_out_of_it() {
    let world = started().await;
    let link = world.session.dir.join("plan/1/link.md");
    std::os::unix::fs::symlink("/etc/passwd", link).unwrap();
    assert!(
        propose(&world)
            .await
            .unwrap_err()
            .contains("link.md in $SESSION/plan/1 is a link")
    );
}

#[tokio::test]
async fn what_is_too_much_is_refused() {
    let world = World::new();
    world.starts().await;
    assert!(
        propose(&world)
            .await
            .unwrap_err()
            .contains("there is no plan.md in $SESSION/plan/1")
    );
    world.writes(
        1,
        "plan.md",
        format!("{}{}", plan(&["One"]), "x".repeat(LONGEST)),
    );
    assert!(
        propose(&world)
            .await
            .unwrap_err()
            .contains("longer than 64 KiB")
    );
    world.writes(1, "plan.md", "no plan");
    assert!(
        propose(&world)
            .await
            .unwrap_err()
            .contains("no front matter")
    );
    world.writes(1, "plan.md", plan(&["One"]));
    for at in 0..=FILES {
        world.writes(1, &format!("{at}.txt"), "x");
    }
    assert!(
        propose(&world)
            .await
            .unwrap_err()
            .contains("21 files beside plan.md")
    );
}
