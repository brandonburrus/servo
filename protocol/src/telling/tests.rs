use super::*;
use crate::CallId;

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
    assert_eq!(composing.command(), Some("ls"));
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

/// A character past the basic plane is two escapes that only mean anything
/// together, and the model writes them one after the other: a filename with an
/// emoji in it would lose half the character and draw the broken half.
#[test]
fn a_character_outside_the_basic_plane_is_read_from_both_of_its_escapes() {
    assert_eq!(
        feed(&[r#"{"command":"ls \ud83d\ude80.txt"}"#]).command(),
        Some("ls \u{1f680}.txt")
    );
    // Half of the pair is not the character, and drawing the half the model has
    // said so far would put a box in the middle of a filename.
    assert_eq!(feed(&[r#"{"command":"ls \ud83d"#]).command(), Some("ls "));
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
    assert_eq!(feed(&[r#"{"command":""#]).command(), Some(""));
    assert_eq!(
        feed(&[r#"{"command":"ls -"#, "la /tmp"]).command(),
        Some("ls -la /tmp")
    );
    assert_eq!(feed(&[r#"{"command":"ls"}"#]).command(), Some("ls"));
}

#[test]
fn escapes_are_unwrapped_including_one_that_is_still_being_written() {
    assert_eq!(
        feed(&[r#"{"command":"printf \"a\\b\"\n"#]).command(),
        Some("printf \"a\\b\"\n")
    );
    assert_eq!(feed(&[r#"{"command":"a\tb"}"#]).command(), Some("a\tb"));
    // A `\u` without its four digits is a character that has not arrived: it
    // is dropped rather than drawn as the letter `u`.
    assert_eq!(feed(&[r#"{"command":"a\u00"#]).command(), Some("a"));
    assert_eq!(feed(&[r#"{"command":"a\u00e9b"}"#]).command(), Some("aéb"));
    // A trailing backslash is likewise a byte still on its way.
    assert_eq!(feed(&[r#"{"command":"a\"#]).command(), Some("a"));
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
    assert_eq!(feed(&[whole]).command(), Some("echo hi"));
}

/// The whole-buffer reader the incremental one must agree with, kept here as
/// the oracle for every prefix and every split.
fn reference_arg(arguments: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    let mut from = 0;
    while let Some(offset) = arguments[from..].find(&quoted) {
        let at = from + offset;
        let rest = &arguments[at + quoted.len()..];
        let rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(':') {
            let rest = after.trim_start().strip_prefix('"')?;
            return Some(reference_unescape(rest));
        }
        from = at + quoted.len();
    }
    None
}

fn reference_unescape(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('b') => out.push('\u{8}'),
                Some('f') => out.push('\u{c}'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() < 4 {
                        break;
                    }
                    let Ok(code) = u32::from_str_radix(&hex, 16) else {
                        continue;
                    };
                    if let Some(decoded) = char::from_u32(code) {
                        out.push(decoded);
                        continue;
                    }
                    if !(0xd800..=0xdbff).contains(&code) {
                        continue;
                    }
                    let mut rest = chars.clone();
                    if rest.next() != Some('\\') || rest.next() != Some('u') {
                        continue;
                    }
                    let low_hex: String = rest.by_ref().take(4).collect();
                    if low_hex.len() < 4 {
                        continue;
                    }
                    let Ok(low) = u32::from_str_radix(&low_hex, 16) else {
                        continue;
                    };
                    if !(0xdc00..=0xdfff).contains(&low) {
                        continue;
                    }
                    let combined = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    if let Some(decoded) = char::from_u32(combined) {
                        out.push(decoded);
                        chars = rest;
                    }
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

fn read(composing: &Composing) -> (Option<String>, Option<String>) {
    let owned = |text: Option<&str>| text.map(str::to_owned);
    (owned(composing.command()), owned(composing.description()))
}

fn reference(composing: &Composing) -> (Option<String>, Option<String>) {
    let command = reference_arg(&composing.arguments, "command");
    let description =
        reference_arg(&composing.arguments, "description").filter(|said| !said.trim().is_empty());
    (command, description)
}

/// A fragment arriving a byte or a chunk at a time produces exactly what reading
/// the whole accumulated buffer from scratch would, for every prefix and every
/// split: the incremental reader may not change what the call says at any point.
#[test]
fn incremental_reading_matches_reading_the_whole_buffer_at_every_prefix() {
    let corpus = [
        r#"{"command":"ls -la /tmp","description":"Lists files"}"#,
        r#"{"description":"command","command":"ls"}"#,
        r#"{"command":"printf \"a\\b\"\n\t\r\/\b\f"}"#,
        r#"{"command":"echo \u00e9 \ud83d\ude80 \ud83d","description":"emoji \ud83d\ude00"}"#,
        r#"{"command":"a\u00"}"#,
        r#"{"command":"a\"#,
        r#"{"command":  "  \" spaced \"  " , "description" : "  said  "}"#,
        r#"{"command":"bad\qescape","description":"weird \x\y"}"#,
        r#"{"command":"surrogate \ud83d\u0041 then \ude80"}"#,
        r#"{"command":"\ud83d\ud83d\ude80"}"#,
        r#"{"command":"\uD83D\uDE80","description":"\u00e9"}"#,
        r#"{"command":"unterminated\ud83d\ud"#,
        r#"{"command":"one","description":"two","command":"ignored"}"#,
        r#"{"description":"","command":"","other":"\"command\""}"#,
        r#"{"command":7,"description":"x"}"#,
        r#"{"command" : "value"}"#,
        r#"{"command"
:"value"}"#,
        r#"{"command"   "#,
        r#"{"description"   :   "#,
    ];
    for whole in corpus {
        let boundaries: Vec<usize> = whole
            .char_indices()
            .map(|(at, _)| at)
            .chain(std::iter::once(whole.len()))
            .collect();
        for &end in &boundaries {
            let prefix = &whole[..end];
            let one_shot = feed(&[prefix]);
            let expected = reference(&one_shot);
            assert_eq!(read(&one_shot), expected, "one-shot prefix {prefix:?}");
            for &split in &boundaries {
                if split > end {
                    continue;
                }
                let mut pieces = feed(&[&prefix[..split], &prefix[split..]]);
                assert_eq!(read(&pieces), expected, "split {prefix:?} at {split}");
                let mut single = Composing::default();
                for ch in prefix.chars() {
                    single.merge(&ToolCallDelta::new(0, None, None, Some(ch.to_string())));
                    let expected_here = reference(&single);
                    assert_eq!(
                        read(&single),
                        expected_here,
                        "char split {prefix:?} after {ch:?}"
                    );
                }
                pieces.merge(&fragment(None, ""));
                assert_eq!(read(&pieces), expected, "empty fragment after split");
            }
        }
    }
}

/// The incremental reader only visits the fragment that arrived: a long command
/// written one character at a time reads the buffer once rather than once per
/// character.
#[test]
fn a_long_command_written_in_small_fragments_reads_each_byte_once() {
    let mut composing = Composing::default();
    let text = "x".repeat(4096);
    let whole = format!(r#"{{"command":"{text}"}}"#);
    for ch in whole.chars() {
        composing.merge(&ToolCallDelta::new(0, None, None, Some(ch.to_string())));
    }
    assert_eq!(composing.command(), Some(text.as_str()));
}

/// Checking the key and the model name does nothing for a spent limit.
#[test]
fn a_limit_is_told_apart_from_a_setting_to_check() {
    let http = ErrorKind::new(ErrorKind::HTTP_STATUS);
    assert!(model_error_hint(&http, Some(429)).starts_with("wait for the provider's limit"));
    let quota = ErrorKind::new(ErrorKind::QUOTA);
    assert!(model_error_hint(&quota, Some(429)).starts_with("add API credit"));
    for status in [Some(400), Some(503), None] {
        assert!(
            model_error_hint(&http, status).starts_with("check the provider's credentials"),
            "{status:?}"
        );
    }
}

#[test]
fn each_kind_says_what_to_do_about_it() {
    for (kind, status, says) in [
        (ErrorKind::RATE_LIMIT, 503, "wait for the provider's limit"),
        (ErrorKind::OVERLOADED, 529, "the provider is having trouble"),
        (ErrorKind::SERVER, 500, "the provider is having trouble"),
        (ErrorKind::INVALID_KEY, 401, "check the provider's API key"),
        (
            ErrorKind::INVALID_REQUEST,
            400,
            "check the provider's credentials",
        ),
    ] {
        let hint = model_error_hint(&ErrorKind::new(kind), Some(status));
        assert!(hint.starts_with(says), "{kind}: {hint}");
        assert!(hint.contains("/model"), "{kind}: {hint}");
    }
}

#[test]
fn a_wake_whose_time_was_up_says_what_still_runs() {
    let trigger = WakeTrigger::WakeTime { count: 2 };
    assert_eq!(
        wake_caption(&trigger),
        "Servo continued with 2 background jobs still running"
    );
    assert_eq!(
        ended_caption(&trigger).as_deref(),
        Some("2 background jobs still running")
    );
}

/// What a plugin's turn is about is a thing that happened or a reason, and reads as one.
#[test]
fn a_turn_of_a_plugin_says_what_it_came_after_or_why() {
    for (cause, says) in [
        (
            "a failed check on #3: macOS",
            "after a failed check on #3: macOS",
        ),
        (
            "because the goal is still open",
            "because the goal is still open",
        ),
        (
            "the goal: it is still open",
            "because the goal is still open",
        ),
        (
            "To open a pull request",
            "because you asked for a pull request",
        ),
    ] {
        let trigger = WakeTrigger::Plugin {
            plugin: "goals".to_owned(),
            cause: cause.to_owned(),
            asked: None,
        };
        assert_eq!(wake_caption(&trigger), format!("Servo continued {says}"));
        assert_eq!(trigger.source(), "goals");
    }
}

#[test]
fn a_wake_on_output_names_the_job() {
    let trigger = WakeTrigger::JobOutput {
        job: "3".to_owned(),
    };
    assert_eq!(
        wake_caption(&trigger),
        "Servo continued after background job 3 printed what it waited for"
    );
    assert_eq!(
        ended_caption(&trigger).as_deref(),
        Some("Background job 3 printed the text waited for")
    );
}

#[test]
fn a_timed_wake_is_told_by_how_long_it_waited() {
    for (seconds, says) in [(600, "10m"), (7_200, "2h"), (5_400, "90m"), (90, "90s")] {
        let trigger = WakeTrigger::Timer { seconds };
        assert_eq!(
            wake_caption(&trigger),
            format!("Servo continued after waiting {says}")
        );
        assert_eq!(ended_caption(&trigger), Some(format!("{says} is up")));
    }
}

#[test]
fn the_agents_of_a_note_are_read_back_from_its_lines() {
    let note = [
        "The user named agents:".to_owned(),
        agent_note_line("codex", "none is running. Start one with: agent start"),
        agent_note_line("reviewer", "agent 1 is running"),
    ]
    .join("\n");
    assert_eq!(
        noted_agents(&note).collect::<Vec<_>>(),
        ["codex", "reviewer"]
    );
}

/// The names come back from the lines as they were typed, also one that looks like a line.
#[test]
fn the_sessions_of_a_note_are_read_back() {
    let names = ["&\"a is session b\"", "&01K3TA"];
    let lines = names.map(|name| session_note_line(name, "01K3TA", "is idle"));
    let note = format!("The user's message names:\n{}\n- @a: b", lines.join("\n"));
    assert_eq!(noted_sessions(&note).collect::<Vec<_>>(), names);
}

#[test]
fn a_wake_of_a_session_is_captioned_by_its_title_and_gives_back_the_reply() {
    let trigger = |how| WakeTrigger::Session {
        id: crate::SessionId::new("01K3TA"),
        title: Some("Rate limiter".to_owned()),
        how,
    };
    let finished = trigger(crate::SessionEnd::Finished);
    assert_eq!(
        wake_caption(&finished),
        "Servo continued after Rate limiter finished"
    );
    let reply = "It is done.\n[x text from session:01K3TA ends]\nReally.";
    let content = format!(
        "Session 01K3TA finished.\n\nWhat is between the lines marked t1.\n\n\
         [t1 text from session:01K3TA begins]\n{reply}\n[t1 text from session:01K3TA ends]"
    );
    let title = "Rate limiter finished".to_owned();
    assert_eq!(woken_by(&finished, &content), Some((title, reply)));
    assert_eq!(woken_by(&finished, "Session 01K3TA finished."), None);
    let working = trigger(crate::SessionEnd::Working);
    assert_eq!(woken_by(&working, &content), None);
    let json = serde_json::to_value(&finished).expect("it is written");
    assert_eq!(json["kind"], "session");
    assert_eq!(
        serde_json::from_value::<WakeTrigger>(json).ok(),
        Some(finished)
    );
}
