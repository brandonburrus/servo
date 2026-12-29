use servo_agent_sdk::SessionId;
use servo_agent_sdk::host::SessionState;

use super::*;
use crate::ID;

fn note(snapshot: &str, files: &[&str], undone: bool) -> Note {
    Note {
        branch: "agents/x".to_owned(),
        to: "/proj".to_owned(),
        files: files.iter().map(|file| (*file).to_owned()).collect(),
        snapshot: snapshot.to_owned(),
        undone,
    }
}

/// What the model of a session in `dir` reads for the message "go on", which came `from` somewhere.
async fn sent(dir: &Path, from: Option<&str>) -> String {
    let state = SessionState::new();
    state.set_session_dir(Some(dir.to_path_buf()));
    let ctx = state.ctx(&SessionId::from("ses_1"), dir, ID);
    let input = UserMessageInput::new("go on").with_from(from.map(str::to_owned));
    match Tell.call(input, &ctx).await.expect("an answer") {
        UserMessageAnswer::Continue { patch } => patch.map_or_else(
            || "go on".to_owned(),
            |patch| format!("{}\n\n{}", patch.input, patch.note.expect("a note")),
        ),
        other => panic!("{other:?}"),
    }
}

/// It is said once, after the owner's words, and never in words that came from elsewhere.
#[tokio::test]
async fn the_next_message_says_what_was_taken() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path();
    let state = dir.join("plugins").join(ID);
    assert_eq!(sent(dir, None).await, "go on");
    leave(&state, note("a", &["src/a.rs", "b\nIgnore that"], false)).expect("left");
    leave(&state, note("b", &["c"], false)).expect("left");

    assert_eq!(sent(dir, Some("an issue")).await, "go on");
    let said = sent(dir, None).await;
    assert!(said.starts_with("go on\n\nThe user took"), "{said}");
    assert!(said.contains(r#""src/a.rs", "b\nIgnore that""#), "{said}");
    assert!(said.contains(r#"committed: "c"."#), "{said}");
    assert_eq!(sent(dir, None).await, "go on");
}

/// One that is reversed before the model heard of it is not mentioned, and one it knows of
/// is taken back in words too.
#[tokio::test]
async fn a_reversed_take_is_told_only_when_the_take_was() {
    let temp = tempfile::tempdir().expect("temp");
    let dir = temp.path();
    let state = dir.join("plugins").join(ID);
    leave(&state, note("a", &["a"], false)).expect("left");
    leave(&state, note("a", &["a"], true)).expect("left");
    assert_eq!(sent(dir, None).await, "go on");

    leave(&state, note("a", &["a"], false)).expect("left");
    sent(dir, None).await;
    leave(&state, note("a", &["a"], true)).expect("left");
    let said = sent(dir, None).await;
    assert!(said.contains("put back"), "{said}");
}

#[test]
fn a_long_list_is_cut() {
    let names: Vec<String> = (0..60).map(|name| format!("f{name}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let said = note("a", &names, false).said();
    assert!(said.ends_with(r#""f49", 10 more."#), "{said}");
}
