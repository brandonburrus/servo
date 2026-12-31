use std::sync::Arc;

use super::*;
use crate::agents::fake::FakeTree;
use crate::app::log::Log;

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

/// A session with `log` behind it.
fn logged(log: &Log) -> Arc<FakeTree> {
    let session = FakeTree::of([]);
    session.has_logged(log.events.clone());
    session
}

async fn of(log: &Log, back: usize) -> Result<String, String> {
    let session = logged(log);
    let reply = reply(&*session, back).await;
    reply.map_err(|error| error.message().to_owned())
}

fn found(text: &str) -> Result<String, String> {
    Ok(text.to_owned())
}

/// A reply is the last thing the model said in a turn, counted back from the
/// newest one.
#[tokio::test]
async fn a_reply_is_the_last_words_of_a_turn() {
    let mut log = Log::default();
    log.turn("one")
        .reply(None, "first words", &["call"])
        .reply(None, "the first answer", &[]);
    log.turn("two").reply(None, "the second answer", &[]);
    log.turn("three")
        .reply(None, "", &["another"])
        .reply(None, "the third answer", &["third"])
        .reply(None, "  ", &[]);
    assert_eq!(of(&log, 1).await, found("the third answer"));
    assert_eq!(of(&log, 2).await, found("the second answer"));
    assert_eq!(of(&log, 3).await, found("the first answer"));
}

/// A line the person steered into a turn is part of that turn: the words the
/// model said before it are not a reply of their own.
#[tokio::test]
async fn a_steered_message_stays_inside_its_turn() {
    let mut log = Log::default();
    log.turn("one").reply(None, "the first answer", &[]);
    log.turn("two")
        .reply(None, "words before a steer", &[])
        .said("also this", true)
        .reply(None, "the answer after the steer", &[]);
    assert_eq!(of(&log, 1).await, found("the answer after the steer"));
    assert_eq!(of(&log, 2).await, found("the first answer"));
}

#[tokio::test]
async fn a_reply_that_is_not_there_says_how_many_are() {
    let mut log = Log::default();
    let none = Err("there is no reply to copy yet".to_owned());
    assert_eq!(of(&log, 1).await, none);
    log.turn("one").reply(None, "answer", &[]);
    let one = Err("there is only 1 reply to copy".to_owned());
    assert_eq!(of(&log, 2).await, one);
    log.turn("nothing is said in it");
    assert_eq!(of(&log, 1).await, found("answer"));
    assert_eq!(of(&log, 2).await, one);
    log.turn("two").reply(None, "again", &[]);
    let two = Err("there are only 2 replies to copy".to_owned());
    assert_eq!(of(&log, 3).await, two);
}

/// Markdown is copied as the model wrote it, fences and all, not as it was drawn.
#[tokio::test]
async fn the_text_is_the_raw_markdown() {
    let raw = "## Plan\n\n```rust\nfn main() {}\n```\n";
    let mut log = Log::default();
    log.turn("plan it").reply(None, raw, &[]);
    assert_eq!(of(&log, 1).await, found(raw));
}

/// The newest page begins in the middle of the turn that has the newest reply.
#[tokio::test]
async fn a_long_session_is_read_back_to_the_reply_and_no_further() {
    let mut log = Log::default();
    for turn in 0..5_000 {
        let words = format!("question {turn}");
        log.turn(&words)
            .reply(None, &format!("Answer {turn}."), &[]);
    }
    log.turn("at length").reply(None, "early words", &[]);
    for call in 0..PAGE {
        log.call(&format!("call {call}"), 0);
    }
    log.reply(None, "the end", &[]);

    let session = logged(&log);
    assert_eq!(reply(&*session, 1).await.unwrap(), "the end");
    assert_eq!(session.heard(), ["watch"]);
    assert_eq!(reply(&*session, 2).await.unwrap(), "Answer 4999.");
    assert_eq!(session.heard(), ["watch", "watch", "history"]);

    session.sits_on("history");
    session.answers("history", Err(Error::Other("the host is gone".into())));
    let failed = reply(&*session, 2).await.unwrap_err();
    assert_eq!(failed.message(), "the host is gone");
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
    pipe(
        program,
        Command::new(program),
        &[],
        "the reply\nwith lines",
        patience,
    )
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
    let error = pipe(program, Command::new(program), &[], "x", patience)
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
    let error = pipe(program, Command::new(program), &[], "x", patience)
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
    let error = pipe(program, Command::new(program), &[], &large, patience)
        .await
        .expect_err("a tool that fails before reading");
    assert!(
        error.contains("exited with") && error.ends_with(": cannot open display"),
        "the exit, not the broken pipe: {error}"
    );
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("a script");
    let error = pipe(program, Command::new(program), &[], &large, patience)
        .await
        .expect_err("a tool that succeeds without reading");
    assert!(error.contains("did not take the text"), "{error}");

    let error = pipe(
        "/nonexistent/clipboard-tool",
        Command::new("/nonexistent/clipboard-tool"),
        &[],
        "x",
        patience,
    )
    .await
    .expect_err("a tool that is not there");
    assert!(error.contains("could not start"), "{error}");

    // `exec`, so the kill that ends the tool ends the sleep and not only the shell
    // around it, which would otherwise run on for its 30 seconds.
    std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").expect("a script");
    let error = pipe(
        program,
        Command::new(program),
        &[],
        "x",
        Duration::from_millis(300),
    )
    .await
    .expect_err("a tool that never finishes");
    assert!(error.contains("did not finish"), "{error}");

    // One that never reads a reply larger than the pipe holds is waited on for
    // the same time, not for as long as it lives.
    let big = "x".repeat(4 * 1024 * 1024);
    let error = tokio::time::timeout(
        Duration::from_secs(20),
        pipe(
            program,
            Command::new(program),
            &[],
            &big,
            Duration::from_millis(300),
        ),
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
