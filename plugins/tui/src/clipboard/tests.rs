use super::*;

fn here<'a>(
    macos: bool,
    ssh: bool,
    wayland: bool,
    x11: bool,
    has: &'a dyn Fn(&str) -> bool,
) -> Surroundings<'a> {
    Surroundings {
        macos,
        ssh,
        wayland,
        x11,
        has,
    }
}

/// The machine's own tool is the way where there is one for the display in
/// front of the person, and the terminal is the way where there is not.
#[test]
fn the_route_is_the_tool_for_the_display_in_front_of_the_person() {
    let all = |_: &str| true;
    let none = |_: &str| false;
    assert_eq!(
        route(&here(true, false, false, false, &all)),
        Route::Tool {
            program: "pbcopy",
            args: &[]
        }
    );
    assert_eq!(
        route(&here(false, false, true, true, &all)),
        Route::Tool {
            program: "wl-copy",
            args: &[]
        },
        "a Wayland session before the X server it also has"
    );
    assert_eq!(
        route(&here(false, false, false, true, &all)),
        Route::Tool {
            program: "xclip",
            args: &["-selection", "clipboard"]
        }
    );
    assert_eq!(
        route(&here(false, false, true, true, &|name: &str| name == "xclip")),
        Route::Tool {
            program: "xclip",
            args: &["-selection", "clipboard"]
        },
        "the first tool that is installed"
    );
    assert_eq!(
        route(&here(true, false, false, false, &none)),
        Route::Terminal
    );
    assert_eq!(
        route(&here(false, false, false, false, &all)),
        Route::Terminal
    );
}

/// Over `ssh` a tool on this machine would fill this machine's clipboard,
/// which is not the one the person is at.
#[test]
fn over_ssh_the_terminal_is_the_way_whatever_is_installed() {
    let all = |_: &str| true;
    assert_eq!(route(&here(true, true, true, true, &all)), Route::Terminal);
}

#[test]
fn the_escape_carries_the_text_in_base64() {
    assert_eq!(osc52("hello"), Ok("\u{1b}]52;c;aGVsbG8=\u{7}".to_owned()));
    assert_eq!(osc52(""), Ok("\u{1b}]52;c;\u{7}".to_owned()));
    let error = osc52(&"x".repeat(80_000)).expect_err("too large for one write");
    assert!(error.contains("79 KiB"), "{error}");
    assert!(osc52(&"x".repeat(70_000)).is_ok());
}

fn started() -> EventPayload {
    EventPayload::TurnStarted {
        turn_id: servo_agent_sdk::TurnId::from("turn"),
    }
}

fn said_in_turn(text: &str) -> EventPayload {
    EventPayload::ModelResponse {
        req_id: servo_agent_sdk::ReqId::from("req"),
        msg_id: servo_agent_sdk::MsgId::from("msg"),
        blocks: {
            let mut blocks: Vec<servo_agent_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_sdk::AssistantBlock::Reasoning {
                    text: reasoning,
                    opaque: None,
                });
            }
            let text = text.to_owned();
            if !text.is_empty() {
                blocks.push(servo_agent_sdk::AssistantBlock::Text { text });
            }
            blocks.extend(
                (Vec::<servo_agent_sdk::ToolCall>::new())
                    .into_iter()
                    .map(servo_agent_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        thought_ms: None,
        finish_reason: servo_agent_sdk::FinishReason::new(servo_agent_sdk::FinishReason::STOP),
        usage: servo_agent_sdk::Usage::default(),
        latency_ms: 1,
        reply_blob: Some(servo_agent_sdk::BlobRef::new("sha256:raw")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

/// One turn of the log: its start, and what the model said in each round.
fn turn(said: &[&str]) -> Vec<EventPayload> {
    let mut events = vec![started()];
    events.extend(said.iter().map(|text| said_in_turn(text)));
    events
}

/// A reply is the last thing the model said in a turn, counted back from the
/// newest one.
#[test]
fn a_reply_is_the_last_words_of_a_turn() {
    let mut events = turn(&["first words", "the first answer"]);
    events.extend(turn(&["the second answer"]));
    events.extend(turn(&["", "the third answer", "  "]));
    let said = replies(&events);
    assert_eq!(reply(&said, 1), Ok("the third answer".to_owned()));
    assert_eq!(reply(&said, 2), Ok("the second answer".to_owned()));
    assert_eq!(reply(&said, 3), Ok("the first answer".to_owned()));
}

/// A line the person steered into a turn is part of that turn: the words the
/// model said before it are not a reply of their own.
#[test]
fn a_steered_message_stays_inside_its_turn() {
    let mut events = turn(&["the first answer"]);
    events.extend(turn(&["words before a steer"]));
    // The steered message is a user message and no new turn; the model answers
    // it in the same turn.
    events.push(EventPayload::UserMessage {
        msg_id: servo_agent_sdk::MsgId::from("steer"),
        content: vec![servo_agent_sdk::ContentPart::Text {
            text: "also this".to_owned(),
        }],
        steered: true,
    });
    events.push(said_in_turn("the answer after the steer"));
    let said = replies(&events);
    assert_eq!(said, ["the first answer", "the answer after the steer"]);
    assert_eq!(reply(&said, 2), Ok("the first answer".to_owned()));
}

#[test]
fn a_reply_that_is_not_there_says_how_many_are() {
    assert_eq!(
        reply(&[], 1),
        Err("there is no reply to copy yet".to_owned())
    );
    let only = replies(&turn(&["answer"]));
    assert_eq!(
        reply(&only, 2),
        Err("there is only 1 reply to copy".to_owned())
    );
    let mut events = turn(&["answer"]);
    events.extend(turn(&["again"]));
    let two = replies(&events);
    assert_eq!(
        reply(&two, 3),
        Err("there are only 2 replies to copy".to_owned())
    );
    assert_eq!(
        reply(&two, 0),
        Err("there are only 2 replies to copy".to_owned())
    );
    let mut events = turn(&["answer"]);
    events.extend(turn(&[]));
    assert_eq!(
        reply(&replies(&events), 1),
        Ok("answer".to_owned()),
        "a turn that said nothing is not a reply"
    );
}

/// Markdown is copied as the model wrote it, fences and all, not as it was drawn.
#[test]
fn the_text_is_the_raw_markdown() {
    let raw = "## Plan\n\n```rust\nfn main() {}\n```\n";
    assert_eq!(reply(&replies(&turn(&[raw])), 1), Ok(raw.to_owned()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_tool_is_piped_the_text_and_its_failure_is_reported() {
    // Plenty: the production limit is for a person waiting, and a test under
    // load is not one.
    let patience = Duration::from_secs(60);
    let dir = tempfile::tempdir().expect("a directory");
    let out = dir.path().join("copied");
    let script = dir.path().join("tool");
    std::fs::write(&script, format!("#!/bin/sh\ncat > '{}'\n", out.display())).expect("a script");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    let program = script.to_str().expect("utf-8");
    pipe(program, &[], "the reply\nwith lines", patience)
        .await
        .expect("copied");
    assert_eq!(
        std::fs::read_to_string(&out).expect("what it read"),
        "the reply\nwith lines"
    );

    std::fs::write(
        &script,
        "#!/bin/sh\necho 'cannot open display' >&2\nexit 3\n",
    )
    .expect("a script");
    let error = pipe(program, &[], "x", patience)
        .await
        .expect_err("a tool that fails");
    assert!(
        error.contains("exited with") && error.contains('3'),
        "{error}"
    );
    assert!(
        error.ends_with(": cannot open display"),
        "what the tool said comes with it: {error}"
    );
    std::fs::write(&script, "#!/bin/sh\nexit 4\n").expect("a script");
    let error = pipe(program, &[], "x", patience)
        .await
        .expect_err("a tool that fails quietly");
    assert!(error.ends_with("exit status: 4"), "{error}");

    // A tool that exits before it reads the text breaks the pipe under a write
    // too big for the pipe to hold. Whether a small one does is a race, so this
    // is the case that holds the two outcomes apart: the tool failed, and that
    // is what is reported; the tool succeeded without reading, and that is.
    let large = "x".repeat(4 * 1024 * 1024);
    std::fs::write(
        &script,
        "#!/bin/sh\necho 'cannot open display' >&2\nexit 3\n",
    )
    .expect("a script");
    let error = pipe(program, &[], &large, patience)
        .await
        .expect_err("a tool that fails before reading");
    assert!(
        error.contains("exited with") && error.ends_with(": cannot open display"),
        "the exit, not the broken pipe: {error}"
    );
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("a script");
    let error = pipe(program, &[], &large, patience)
        .await
        .expect_err("a tool that succeeds without reading");
    assert!(error.contains("did not take the text"), "{error}");

    let error = pipe("/nonexistent/clipboard-tool", &[], "x", patience)
        .await
        .expect_err("a tool that is not there");
    assert!(error.contains("could not start"), "{error}");

    // `exec`, so the kill that ends the tool ends the sleep and not only the shell
    // around it, which would otherwise run on for its 30 seconds.
    std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").expect("a script");
    let error = pipe(program, &[], "x", Duration::from_millis(300))
        .await
        .expect_err("a tool that never finishes");
    assert!(error.contains("did not finish"), "{error}");

    // One that never reads a reply larger than the pipe holds is waited on for
    // the same time, not for as long as it lives.
    let big = "x".repeat(4 * 1024 * 1024);
    let error = tokio::time::timeout(
        Duration::from_secs(20),
        pipe(program, &[], &big, Duration::from_millis(300)),
    )
    .await
    .expect("the write is under the deadline too")
    .expect_err("a tool that never reads");
    assert!(error.contains("did not finish"), "{error}");
}

/// A reply is copied as the words the screen showed: what a terminal or an
/// editor would act on is left out and counted, and nothing else is.
#[test]
fn a_copy_leaves_out_what_a_terminal_would_act_on() {
    assert_eq!(
        plain("plain\nwords\twith a tab"),
        ("plain\nwords\twith a tab".to_owned(), 0)
    );
    let (kept, left_out) = plain("a\u{1b}[31mred\u{1b}[0m\u{1b}]0;title\u{7}b\rc\u{202e}d\u{7}");
    assert_eq!(kept, "aredbcd");
    assert_eq!(left_out, 22, "29 characters in, 7 words out");
    assert_eq!(plain(""), (String::new(), 0));
    assert_eq!(
        plain("héllo → wörld ✓").1,
        0,
        "other scripts and symbols are words"
    );
}
