//! Putting a reply on the clipboard of the machine the person is sitting at.
//!
//! Two ways reach it. The machine's own tool (`pbcopy`, `wl-copy`, `xclip`) can say
//! whether it worked, and is the way when the surface runs where the person is. A
//! terminal's OSC 52 escape reaches the clipboard of whatever terminal draws the
//! screen, which is the only way through `ssh`, and says nothing back: a terminal
//! that does not allow it ignores it, so the surface can only report that it asked.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use servo_agent_sdk::Message;
use tokio::io::AsyncWriteExt;

/// How long a clipboard tool has to finish. A tool that forks to keep serving the
/// selection returns at once; one that does not is not worth waiting on.
const TOOL_PATIENCE: Duration = Duration::from_secs(5);

/// The most base64 a terminal is trusted to take in one write. Terminals cap what
/// they accept at around this, and one that is over it drops the whole sequence
/// rather than part of it.
const OSC52_LIMIT: usize = 100_000;

/// Where the surface is running, as far as reaching a clipboard cares.
pub(crate) struct Surroundings<'a> {
    pub(crate) macos: bool,
    /// Whether the surface is the far end of an `ssh` session, where a clipboard
    /// tool would fill the clipboard of the wrong machine.
    pub(crate) ssh: bool,
    pub(crate) wayland: bool,
    pub(crate) x11: bool,
    /// Whether a program of this name is on the path.
    pub(crate) has: &'a dyn Fn(&str) -> bool,
}

impl Surroundings<'_> {
    /// Look at the environment this process is in.
    pub(crate) fn read(has: &dyn Fn(&str) -> bool) -> Surroundings<'_> {
        let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Surroundings {
            macos: cfg!(target_os = "macos"),
            ssh: set("SSH_CONNECTION") || set("SSH_TTY"),
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            has,
        }
    }
}

/// How a reply gets to the clipboard.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// Pipe it to this program.
    Tool {
        program: &'static str,
        args: &'static [&'static str],
    },
    /// Ask the terminal with an OSC 52 escape.
    Terminal,
}

/// The way to the clipboard from here.
pub(crate) fn route(here: &Surroundings<'_>) -> Route {
    if here.ssh {
        return Route::Terminal;
    }
    let tools: [(bool, &'static str, &'static [&'static str]); 3] = [
        (here.macos, "pbcopy", &[]),
        (here.wayland, "wl-copy", &[]),
        (here.x11, "xclip", &["-selection", "clipboard"]),
    ];
    tools
        .into_iter()
        .find(|(applies, program, _)| *applies && (here.has)(program))
        .map_or(Route::Terminal, |(_, program, args)| Route::Tool {
            program,
            args,
        })
}

/// What a copy did, for the line that says so.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Copied {
    Tool(&'static str),
    Terminal,
}

/// Whether `name` is an executable file in a directory of the path.
pub(crate) fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| executable(&dir.join(name)))
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Copy `text`, by the way [`route`] chooses, and say what was done.
///
/// A tool that fails is an error and not a reason to try the other way: the
/// person's clipboard tool refusing is something to be told, and an escape sent to
/// a terminal on top of it would be a second copy nobody asked for.
pub(crate) async fn copy(text: &str) -> Result<Copied, String> {
    let route = route(&Surroundings::read(&on_path));
    match route {
        Route::Tool { program, args } => {
            pipe(program, args, text, TOOL_PATIENCE).await?;
            Ok(Copied::Tool(program))
        }
        Route::Terminal => {
            let sequence = osc52(text)?;
            send(&sequence)
                .map_err(|error| format!("the terminal could not be written to: {error}"))?;
            Ok(Copied::Terminal)
        }
    }
}

/// Pipe `text` to `program` and wait up to `patience` for it to finish.
///
/// What the tool printed on its error output is not kept while it runs, and is read
/// for a line of explanation only when it failed: one that forks to keep serving the
/// selection leaves a child holding a pipe, and waiting on it would wait for as long
/// as that child lives.
async fn pipe(program: &str, args: &[&str], text: &str, patience: Duration) -> Result<(), String> {
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("`{program}` could not start: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|error| format!("`{program}` did not take the text: {error}"))?;
    }
    let mut stderr = child.stderr.take();
    match tokio::time::timeout(patience, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => {
            let why = explanation(stderr.as_mut()).await;
            Err(format!("`{program}` exited with {status}{why}"))
        }
        Ok(Err(error)) => Err(format!("`{program}` could not be waited for: {error}")),
        Err(_) => Err(format!(
            "`{program}` did not finish within {} seconds",
            patience.as_secs().max(1)
        )),
    }
}

/// The first line of what a tool that failed said, as `: line`, or nothing.
async fn explanation(stderr: Option<&mut tokio::process::ChildStderr>) -> String {
    use tokio::io::AsyncReadExt;
    let Some(stderr) = stderr else {
        return String::new();
    };
    let mut said = vec![0u8; 512];
    let read = tokio::time::timeout(Duration::from_millis(200), stderr.read(&mut said)).await;
    let Ok(Ok(count)) = read else {
        return String::new();
    };
    let line = String::from_utf8_lossy(&said[..count]);
    let line = servo_agent_sdk::without_escapes(&line);
    line.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map_or_else(String::new, |line| format!(": {line}"))
}

/// The escape that asks a terminal to put `text` on its clipboard.
fn osc52(text: &str) -> Result<String, String> {
    let encoded = STANDARD.encode(text);
    if encoded.len() > OSC52_LIMIT {
        return Err(format!(
            "the reply is {} KiB, more than a terminal takes in one clipboard write",
            text.len().div_ceil(1024)
        ));
    }
    Ok(format!("\u{1b}]52;c;{encoded}\u{7}"))
}

/// Write `sequence` to the terminal, between frames: the loop draws and runs a
/// command on one thread, so nothing is half drawn while this goes out.
fn send(sequence: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    out.write_all(sequence.as_bytes())?;
    out.flush()
}

/// `text` as plain words: what a terminal or an editor would act on when it is
/// pasted left out, and how many characters that was.
///
/// The screen already shows a reply without them (it draws no control character
/// and no link target), so a copy that kept them would paste something the
/// person never saw. Line breaks and tabs stay, and so does every word.
pub(crate) fn plain(text: &str) -> (String, usize) {
    let kept: String = servo_agent_sdk::without_escapes(text)
        .chars()
        // Text that reads right to left in the middle of a line, or hides what
        // follows it, is a control of the text that draws nothing of its own.
        .filter(|ch| !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect();
    let left_out = text.chars().count() - kept.chars().count();
    (kept, left_out)
}

/// The text of the reply `back` replies from the newest, counting from one.
///
/// A reply is what the model said last in a turn, so a turn that wrote a few words
/// before a command and the answer after it has one reply, the answer. A turn ends
/// where the next user message begins, which a message the person steered in
/// partway through also does.
pub(crate) fn reply(messages: &[Message], back: usize) -> Result<String, String> {
    let mut replies: Vec<&str> = Vec::new();
    let mut last: Option<&str> = None;
    for message in messages {
        match message {
            Message::User { .. } => replies.extend(last.take()),
            Message::Assistant { content, .. } if !content.trim().is_empty() => {
                last = Some(content);
            }
            Message::Assistant { .. } | Message::Tool { .. } => {}
        }
    }
    replies.extend(last);
    match replies
        .len()
        .checked_sub(back)
        .and_then(|at| replies.get(at))
    {
        Some(text) => Ok((*text).to_owned()),
        None if replies.is_empty() => Err("there is no reply to copy yet".to_owned()),
        None => Err(format!(
            "there {} only {} to copy",
            if replies.len() == 1 { "is" } else { "are" },
            match replies.len() {
                1 => "1 reply".to_owned(),
                count => format!("{count} replies"),
            }
        )),
    }
}

#[cfg(test)]
mod tests {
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

    fn turn(user: &str, said: &[&str]) -> Vec<Message> {
        let mut messages = vec![Message::user(user)];
        messages.extend(said.iter().map(|text| Message::assistant(*text)));
        messages
    }

    /// A reply is the last thing the model said in a turn, counted back from the
    /// newest one.
    #[test]
    fn a_reply_is_the_last_words_of_a_turn() {
        let mut messages = turn("one", &["first words", "the first answer"]);
        messages.extend(turn("two", &["the second answer"]));
        messages.extend(turn("three", &["", "the third answer", "  "]));
        assert_eq!(reply(&messages, 1), Ok("the third answer".to_owned()));
        assert_eq!(reply(&messages, 2), Ok("the second answer".to_owned()));
        assert_eq!(reply(&messages, 3), Ok("the first answer".to_owned()));
    }

    #[test]
    fn a_reply_that_is_not_there_says_how_many_are() {
        assert_eq!(
            reply(&[], 1),
            Err("there is no reply to copy yet".to_owned())
        );
        let only = turn("one", &["answer"]);
        assert_eq!(
            reply(&only, 2),
            Err("there is only 1 reply to copy".to_owned())
        );
        let mut two = only;
        two.extend(turn("two", &["again"]));
        assert_eq!(
            reply(&two, 3),
            Err("there are only 2 replies to copy".to_owned())
        );
        assert_eq!(
            reply(&two, 0),
            Err("there are only 2 replies to copy".to_owned())
        );
        let mut silent = turn("one", &["answer"]);
        silent.extend(turn("two", &[]));
        assert_eq!(
            reply(&silent, 1),
            Ok("answer".to_owned()),
            "a turn that said nothing is not a reply"
        );
    }

    /// Markdown is copied as the model wrote it, fences and all, not as it was drawn.
    #[test]
    fn the_text_is_the_raw_markdown() {
        let raw = "## Plan\n\n```rust\nfn main() {}\n```\n";
        assert_eq!(reply(&turn("q", &[raw]), 1), Ok(raw.to_owned()));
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
        std::fs::write(&script, format!("#!/bin/sh\ncat > '{}'\n", out.display()))
            .expect("a script");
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

        let error = pipe("/nonexistent/clipboard-tool", &[], "x", patience)
            .await
            .expect_err("a tool that is not there");
        assert!(error.contains("could not start"), "{error}");

        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").expect("a script");
        let error = pipe(program, &[], "x", Duration::from_millis(300))
            .await
            .expect_err("a tool that never finishes");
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
        let (kept, left_out) =
            plain("a\u{1b}[31mred\u{1b}[0m\u{1b}]0;title\u{7}b\rc\u{202e}d\u{7}");
        assert_eq!(kept, "aredbcd");
        assert_eq!(left_out, 22, "29 characters in, 7 words out");
        assert_eq!(plain(""), (String::new(), 0));
        assert_eq!(
            plain("héllo → wörld ✓").1,
            0,
            "other scripts and symbols are words"
        );
    }
}
