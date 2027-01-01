//! Putting a reply on the clipboard of the machine the person is sitting at.
//!
//! Two ways reach it. The machine's own tool (`pbcopy`, `wl-copy`, `xclip`) can say
//! whether it worked, and is the way when the surface runs where the person is. A
//! terminal's OSC 52 escape reaches the clipboard of whatever terminal draws the
//! screen, which is the only way through `ssh`, and says nothing back: a terminal
//! that does not allow it ignores it, so the surface can only report that it asked.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use servo_agent_plugin_sdk::helpers::program::{self, Missing};
use servo_agent_plugin_sdk::{
    Error, Event, EventPayload, Message, SessionHandle, WatchFrom, Watched,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::app::{LONG_PAGE, PAGE};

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

/// Whether there is a program `name` that no command of a session can have put there.
pub(crate) fn on_path(name: &str) -> bool {
    found(name).is_ok()
}

/// Where the program `name` is, or why there is none to run.
pub(crate) fn found(name: &str) -> Result<PathBuf, Missing> {
    program::find(name, &work())
}

/// A command that runs the program `name`, which finds others where this one was found.
pub(crate) fn command(name: &str) -> Result<Command, Missing> {
    program::command(name, &work()).map(Command::from)
}

/// The folder whose programs are not taken.
fn work() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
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
            let tool = command(program).map_err(|missing| missing.to_string())?;
            pipe(program, tool, args, text, TOOL_PATIENCE).await?;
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

/// Copy `text` with this machine's own clipboard tool, which says whether it worked. `false`
/// when there is none, or this is the far end of an `ssh` session.
pub async fn copy_with_a_tool(text: &str) -> bool {
    match route(&Surroundings::read(&on_path)) {
        Route::Tool { program, args } => match command(program) {
            Ok(tool) => pipe(program, tool, args, text, TOOL_PATIENCE).await.is_ok(),
            Err(_) => false,
        },
        Route::Terminal => false,
    }
}

/// Pipe `text` to `tool`, which runs `program`, and wait up to `patience` for it to finish.
///
/// What the tool printed on its error output is not kept while it runs, and is read
/// for a line of explanation only when it failed: one that forks to keep serving the
/// selection leaves a child holding a pipe, and waiting on it would wait for as long
/// as that child lives.
async fn pipe(
    program: &str,
    mut tool: Command,
    args: &[&str],
    text: &str,
    patience: Duration,
) -> Result<(), String> {
    let mut child = tool
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("{program} could not start: {error}"))?;
    let mut stderr = child.stderr.take();
    // One deadline for the whole exchange: a tool that stops reading a reply larger
    // than the pipe holds would otherwise wait on the write for as long as it lives.
    let exchange = async {
        let mut unread = None;
        if let Some(mut stdin) = child.stdin.take()
            && let Err(error) = stdin.write_all(text.as_bytes()).await
        {
            if error.kind() != std::io::ErrorKind::BrokenPipe {
                return Err(format!("{program} did not take the text: {error}"));
            }
            // A tool that fails fast has exited before the text is written, and
            // whether it has is a race: the broken pipe is only the symptom, and
            // its exit status and what it said explain it, so they are what is
            // reported when it did not succeed.
            unread = Some(error);
        }
        let status = child
            .wait()
            .await
            .map_err(|error| format!("{program} could not be waited for: {error}"))?;
        Ok((status, unread))
    };
    match tokio::time::timeout(patience, exchange).await {
        Ok(Ok((status, None))) if status.success() => Ok(()),
        Ok(Ok((status, Some(error)))) if status.success() => {
            Err(format!("{program} did not take the text: {error}"))
        }
        Ok(Ok((status, _))) => {
            let why = explanation(stderr.as_mut()).await;
            Err(format!("{program} exited with {status}{why}"))
        }
        Ok(Err(problem)) => Err(problem),
        Err(_) => Err(format!(
            "{program} did not finish within {} seconds",
            patience.as_secs().max(1)
        )),
    }
}

/// The first line of what a tool that failed said, as `: line`, or nothing.
pub(crate) async fn explanation(stderr: Option<&mut tokio::process::ChildStderr>) -> String {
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
    let line = servo_agent_plugin_sdk::display_safe(&line);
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
    let kept = servo_agent_plugin_sdk::display_safe(text).into_owned();
    let left_out = text.chars().count() - kept.chars().count();
    (kept, left_out)
}

/// The reply `back` replies from the newest of `session`, counting from one.
///
/// A reply is what the model said last in a turn, so a turn that wrote a few words
/// before a command and the answer after it has one reply, the answer. A turn begins
/// where the log says so: a message the person steered into it is part of it, which the
/// transcript does not tell apart. The log is read from its end, and only as far back as
/// the reply is.
pub(crate) async fn reply(session: &dyn SessionHandle, back: usize) -> Result<String, Error> {
    let Watched { moment, .. } = session.watch(WatchFrom::Newest(PAGE)).await?;
    let mut page = moment.page;
    let mut found = 0;
    // Whether the reply of the turn that is being read was found already.
    let mut answered = false;
    loop {
        for event in page.events.iter().rev() {
            match &event.payload {
                EventPayload::TurnStarted { .. } => answered = false,
                EventPayload::ModelResponse { blocks, .. } if !answered => {
                    let text = Message::assistant_blocks(blocks.clone()).text();
                    if text.trim().is_empty() {
                        continue;
                    }
                    answered = true;
                    found += 1;
                    if found == back {
                        return Ok(text);
                    }
                }
                _ => {}
            }
        }
        let first = page.events.first().and_then(Event::seq);
        let Some(before) = first.filter(|_| page.more) else {
            return Err(Error::Invalid(match found {
                0 => "there is no reply to copy yet".to_owned(),
                1 => "there is only 1 reply to copy".to_owned(),
                found => format!("there are only {found} replies to copy"),
            }));
        };
        page = session.history(before, LONG_PAGE).await?;
    }
}

#[cfg(test)]
mod tests;
