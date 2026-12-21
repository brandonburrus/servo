use servo_agent_sdk::{CallId, ToolCallDelta};

use super::{Composing, ComposingCall};

fn fragment(name: Option<&str>, arguments: &str) -> ToolCallDelta {
    ToolCallDelta::new(
        0,
        name.map(CallId::new),
        name.map(str::to_owned),
        Some(arguments.to_owned()),
    )
}

fn feed(fragments: &[&str]) -> Composing {
    let mut composing = Composing::default();
    for fragment in fragments {
        composing.merge(&ToolCallDelta::new(
            0,
            None,
            None,
            Some((*fragment).to_owned()),
        ));
    }
    composing
}

#[test]
fn the_arguments_arrive_in_fragments_of_their_own() {
    let mut composing = Composing::default();
    composing.merge(&ToolCallDelta::new(
        0,
        Some(CallId::new("call_1")),
        Some("bash".to_owned()),
        Some(String::new()),
    ));
    composing.merge(&ToolCallDelta::new(
        0,
        None,
        None,
        Some(r#"{"command":"ls"}"#.to_owned()),
    ));
    assert_eq!(composing.command().as_deref(), Some("ls"));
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
    assert_eq!(composing.call.command().as_deref(), Some("ls"));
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

/// A description that has opened but says nothing yet is a sentence still on
/// its way, not an empty head.
#[test]
fn an_empty_description_is_not_a_description() {
    let open = feed(&[r#"{"command":"ls","description":""#]);
    assert_eq!(open.description(), None);
    let blank = feed(&[r#"{"command":"ls","description":" "}"#]);
    assert_eq!(blank.description(), None);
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
    assert_eq!(composing.call.command().as_deref(), Some("ls"));
    assert_eq!(composing.said().as_deref(), Some("command"));
}

/// A character past the basic plane is two escapes that only mean anything
/// together, and the model writes them one after the other: a filename with an
/// emoji in it would lose half the character and draw the broken half.
#[test]
fn a_character_outside_the_basic_plane_is_read_from_both_of_its_escapes() {
    assert_eq!(
        feed(&[r#"{"command":"ls \ud83d\ude80.txt"}"#])
            .command()
            .as_deref(),
        Some("ls \u{1f680}.txt")
    );
    // Half of the pair is not the character, and drawing the half the model has
    // said so far would put a box in the middle of a filename.
    assert_eq!(
        feed(&[r#"{"command":"ls \ud83d"#]).command().as_deref(),
        Some("ls ")
    );
}

#[test]
fn nothing_is_drawn_before_the_key_arrives() {
    assert_eq!(feed(&[""]).command(), None);
    assert_eq!(feed(&[r#"{"comm"#]).command(), None);
    assert_eq!(feed(&[r#"{"command""#]).command(), None);
    assert_eq!(feed(&[r#"{"command":"#]).command(), None);
    assert_eq!(feed(&[r#"{"command": "#]).command(), None);
}

/// The command is drawn the moment its opening quote lands, and it grows with
/// each fragment after that, because that is the whole wait being shown.
#[test]
fn a_half_written_command_is_drawn_as_far_as_it_got() {
    assert_eq!(feed(&[r#"{"command":""#]).command().as_deref(), Some(""));
    assert_eq!(
        feed(&[r#"{"command":"ls -"#, "la /tmp"])
            .command()
            .as_deref(),
        Some("ls -la /tmp")
    );
    assert_eq!(
        feed(&[r#"{"command":"ls"}"#]).command().as_deref(),
        Some("ls")
    );
}

#[test]
fn escapes_are_unwrapped_including_one_that_is_still_being_written() {
    assert_eq!(
        feed(&[r#"{"command":"printf \"a\\b\"\n"#])
            .command()
            .as_deref(),
        Some("printf \"a\\b\"\n")
    );
    assert_eq!(
        feed(&[r#"{"command":"a\tb"}"#]).command().as_deref(),
        Some("a\tb")
    );
    // A `\u` without its four digits is a character that has not arrived: it
    // is dropped rather than drawn as the letter `u`.
    assert_eq!(
        feed(&[r#"{"command":"a\u00"#]).command().as_deref(),
        Some("a")
    );
    assert_eq!(
        feed(&[r#"{"command":"a\u00e9b"}"#]).command().as_deref(),
        Some("aéb")
    );
    // A trailing backslash is likewise a byte still on its way.
    assert_eq!(feed(&[r#"{"command":"a\"#]).command().as_deref(), Some("a"));
}

#[test]
fn arguments_that_are_not_a_bash_command_are_not_drawn() {
    assert_eq!(feed(&[r#"{"path":"/tmp"}"#]).command(), None);
    assert_eq!(feed(&[r#"{"command":7}"#]).command(), None);
    assert_eq!(feed(&[r#"{"description":"command"}"#]).command(), None);
}

/// A `description` that says `command` comes before the key being looked for,
/// so the search cannot stop at the first match it finds anywhere.
#[test]
fn a_growing_command_keeps_up_with_its_own_escapes() {
    let whole = r#"{"command":"echo hi","description":"Says <hi>"}"#;
    assert_eq!(feed(&[whole]).command().as_deref(), Some("echo hi"));
}
