use servo_agent_plugin_sdk::{CallId, ToolCallDelta};

use super::ComposingCall;

fn fragment(name: Option<&str>, arguments: &str) -> ToolCallDelta {
    ToolCallDelta::new(
        0,
        name.map(CallId::new),
        name.map(str::to_owned),
        Some(arguments.to_owned()),
    )
}

/// The head of the row is what the model says the command does, read the
/// same way the command is, and never the tool's name: `bash` says which
/// tool, not what the call does.
#[test]
fn the_description_is_read_as_it_arrives() {
    let mut composing = ComposingCall::new(0);
    composing.merge(&fragment(Some("bash"), r#"{"command":""#));
    assert_eq!(composing.said(), None);
    assert_eq!(composing.description(), "Writing bash command...");
    assert!(composing.placeholder());
    composing.merge(&fragment(None, r#"ls","description":"Lists the"#));
    assert_eq!(composing.said().as_deref(), Some("Lists the"));
    composing.merge(&fragment(None, r#" files"}"#));
    assert_eq!(composing.description(), "Lists the files");
    assert!(!composing.placeholder());
    assert_eq!(composing.call.command(), Some("ls"));
}

/// Another tool has no `bash` placeholder: the surface only knows the name
/// `bash`, so anything else keeps the generic stand-in.
#[test]
fn a_non_bash_call_keeps_the_generic_placeholder() {
    let mut composing = ComposingCall::new(0);
    composing.merge(&fragment(Some("read"), r#"{"command":""#));
    assert_eq!(composing.description(), "Writing a command");
    assert!(composing.placeholder());
}

/// A key's spelling can arrive first inside another argument's value, and the
/// second time it appears it is the key: a call whose description is the word
/// `command` would otherwise draw its description as the command it runs.
#[test]
fn a_key_named_inside_another_arguments_value_is_not_that_key() {
    let mut composing = ComposingCall::new(0);
    composing.merge(&fragment(
        Some("bash"),
        r#"{"description":"command","command":"ls"}"#,
    ));
    assert_eq!(composing.call.command(), Some("ls"));
    assert_eq!(composing.said().as_deref(), Some("command"));
}
