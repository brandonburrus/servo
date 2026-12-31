use super::*;
use crate::testing::{World, widget};

async fn tries(more: &str, does: &str) -> (Tried, String) {
    let world = World::new();
    let folder = widget(more, does);
    let session = &*world.session;
    let tried = attempt(&world.hub, "w", &folder, Place::of(session))
        .await
        .unwrap();
    // It leaves nothing behind.
    let left = std::fs::read_dir(world.store().whole("w").parent().unwrap());
    assert_eq!(left.unwrap().count(), 0);
    let text = tried.text(&folder.manifest);
    (tried, text)
}

#[tokio::test]
async fn it_prints_what_a_widget_draws_and_says() {
    let more = r#","line":"above_field","entry":true,"page":"Turn","reads":["turns"],
        "command":{"name":"turn","about":"Look at it"}"#;
    let does = r#"  case $method in
    turn.started) show '{"line":[["Working ",{"spinner":true}]],"entry":"busy"}' ;;
    turn.ended) show '{"line":[["Done ",{"button":"Why","press":"why"}]],"page":{"summary":"1 file","rows":[{"row":["a.rs"],"detail":["+1"]}]}}' ;;
    press) printf '{"id":%s,"result":{"text":"Because"}}\n' "$id"; id= ;;
    slash.run) printf '{"id":%s,"result":{"fill":"Look"}}\n' "$id"; id= ;;
  esac"#;
    let (tried, text) = tries(more, does).await;
    assert_eq!(tried.problems, Vec::<String>::new(), "{text}");
    assert!(
        text.contains("Drawing 1\n  line (above_field): Working"),
        "{text}"
    );
    assert!(text.contains("  entry: busy\n"), "{text}");
    assert!(
        text.contains("  page: 1 file\n    a.rs\n      +1\n"),
        "{text}"
    );
    assert!(
        text.contains("/turn puts in the message field: Look\n"),
        "{text}"
    );
    assert!(text.contains("[Why] says: Because\n"), "{text}");
    let end = "1 line, 1 entry, 1 page. 0 problems in 4 recorded events.\n";
    assert!(text.ends_with(end), "{text}");
    assert_eq!(tried.preview().len(), 1);
}

#[tokio::test]
async fn it_says_what_is_wrong() {
    let (tried, text) = tries(r#","line":"top""#, "").await;
    assert!(!tried.broke);
    let nothing = "Problem: widget.json has `line`, and it never showed one\nNothing drawn. 1 problem in 0 recorded events.\n";
    assert_eq!(text, nothing);

    let (tried, text) = tries(
        r#","line":"top","every":1"#,
        "  [ \"$method\" = tick ] && exit 4",
    )
    .await;
    assert!(tried.broke);
    assert!(
        text.contains("Problem: it stopped with exit code 4\n"),
        "{text}"
    );

    let draws = r#"  [ "$method" = tick ] && show '{"line":["a","b"],"entry":"x"}'"#;
    let (tried, text) = tries(r#","line":"top""#, draws).await;
    assert!(!tried.broke);
    assert!(
        text.contains("its `entry`, which widget.json does not name"),
        "{text}"
    );
}

/// A widget with a site that it can't reach yet has nothing to show, which is no problem.
#[tokio::test]
async fn one_with_a_site_may_show_nothing() {
    let more = r#","line":"top","sites":["status.example.com"]"#;
    let (tried, _) = tries(more, "").await;
    assert!(tried.problems.is_empty());
}

#[tokio::test]
async fn nothing_is_tried_without_a_sandbox() {
    let world = World::new();
    *world.host.open.lock().unwrap() = Some("the sandbox is off".to_owned());
    let folder = widget(r#","line":"top""#, "");
    let tried = attempt(&world.hub, "w", &folder, Place::of(&*world.session)).await;
    assert_eq!(tried, Err("the sandbox is off".to_owned()));
}

/// What it reads is what the owner is asked about, so the recorded session has all of it.
#[test]
fn the_recorded_session_has_every_event() {
    let all: Vec<&str> = recorded().iter().map(|(method, _)| *method).collect();
    for method in [
        "tick",
        "turn.started",
        "turn.ended",
        "command.ended",
        "files.changed",
        "usage.changed",
        "pull_request",
        "costs",
        "message",
    ] {
        assert!(all.contains(&method), "{method}");
    }
}
