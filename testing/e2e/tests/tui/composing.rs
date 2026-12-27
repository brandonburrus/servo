//! A call as the model writes it, in a build that takes secrets out of what it shows.

use super::*;

const TOKEN: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";

/// The command takes several seconds to write, and the words before the call end in one
/// that could still become a secret. Neither holds the description back.
#[test]
fn the_description_is_shown_while_the_command_is_still_being_written() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mut reply = Reply {
        piece_ms: 150,
        text: Some("Looking now".to_owned()),
        ..running("placeholder")
    };
    reply.tool_calls[0].arguments = serde_json::json!({
        "description": format!("Greet {TOKEN} politely"),
        "command": format!("echo {} > written", "word ".repeat(40)),
    });
    let mock = Mock::start(vec![reply, saying("all greeted")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("greet them\r");
    surface.wait_for("Greet [redacted] politely");
    assert_eq!(
        mock.received(),
        1,
        "the command was already written and run"
    );
    surface.wait_for("all greeted");
    surface.wait_until_idle();
    assert_eq!(mock.received(), 2);
    assert!(!surface.raw.contains(TOKEN));
}
