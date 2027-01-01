//! Reading what the person attaches: for the field while they write ([`Reading`]), and the
//! files that a line names with `@` as it is sent.
//!
//! None of it runs on the thread that draws. A path can be on a disk that does not answer, so
//! each paste is read on a thread that nobody waits for, not even to leave.

use std::future::poll_fn;
use std::task::Poll;
use std::time::Duration;

use futures::FutureExt as _;
use servo_agent_plugin_sdk::{
    Attachment, Input, Machine, SessionHandle, Warning, display_safe, grouped, joined,
};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::Attended;
use super::command::{Job, Ran};
use super::placing::Outgoing;
use crate::app::App;
use crate::app::attaching::Wanted;
use crate::attach::clipboard::Tool;
use crate::attach::{Paths, Places, Reach, Read, Refused, named, without_room};
use crate::clipboard::{Surroundings, on_path};
use crate::input::ReadId;
use crate::mention::Mention;

/// What the surface says while it reads the files that a line names.
pub(super) const READING: &str = "Reading the files";

/// How long the keys are held for a disk to answer.
const BRIEF: Duration = Duration::from_millis(500);

/// What is being read for the field.
#[derive(Default)]
pub(crate) struct Reading {
    under_way: Vec<UnderWay>,
    /// How many images this terminal took from the clipboard.
    images: u64,
}

struct UnderWay {
    read: ReadId,
    came: oneshot::Receiver<Read>,
    how: How,
    since: Instant,
}

enum How {
    Paths,
    /// Only to find out whether there are such files. Nothing is said when there are.
    Probe,
    /// A task at the clipboard, which stops with this, and its tool with it.
    Clipboard {
        _task: JoinSet<()>,
    },
}

impl Reading {
    pub(crate) fn is_waiting(&self) -> bool {
        !self.under_way.is_empty()
    }

    /// Whether the next key is to wait for a moment: `Enter` was pressed on a line whose paths
    /// are still being looked at, and what is typed after it belongs to the next one. The
    /// clipboard can take long, and typing goes on meanwhile.
    pub(crate) fn holds_the_keys(&self, app: &App) -> bool {
        let is_brief = |one: &UnderWay| {
            !matches!(one.how, How::Clipboard { .. }) && one.since.elapsed() < BRIEF
        };
        app.has_a_key_waiting() && self.under_way.iter().any(is_brief)
    }

    /// The first that came, and what it came to, unless that is still to be read.
    pub(crate) async fn landed(&mut self) -> (ReadId, Option<Read>) {
        let (at, came) = poll_fn(|cx| {
            let mut all = self.under_way.iter_mut().enumerate();
            let first = all.find_map(|(at, one)| match one.came.poll_unpin(cx) {
                Poll::Ready(came) => Some((at, came)),
                Poll::Pending => None,
            });
            first.map_or(Poll::Pending, Poll::Ready)
        })
        .await;
        let one = self.under_way.remove(at);
        let came = match (one.how, came) {
            (How::Probe, Err(_)) => None,
            (How::Clipboard { .. }, Ok(came @ Read::Files(_))) => {
                self.images += 1;
                Some(came)
            }
            // One that ended without a word found nothing.
            (_, came) => Some(came.unwrap_or(Read::Nothing)),
        };
        (one.read, came)
    }

    fn paths(&mut self, read: ReadId, paths: Paths, places: Places) {
        self.beside(read, How::Paths, move || Some(paths.read(&places)));
    }

    /// Find out what the app was given before there is a session, as far as that can be.
    pub(crate) fn probe(&mut self, app: &mut App) {
        for (read, paths) in app.take_probes() {
            self.beside(read, How::Probe, move || {
                (!paths.may_be_read()).then_some(Read::Nothing)
            });
        }
    }

    /// Do `work` on a thread of its own. What it says is not heard once the line is gone.
    fn beside(
        &mut self,
        read: ReadId,
        how: How,
        work: impl FnOnce() -> Option<Read> + Send + 'static,
    ) {
        let (said, came) = oneshot::channel();
        // Without a thread the paste stays the text it is.
        let _ = std::thread::Builder::new()
            .name("servo-attach".to_owned())
            .spawn(move || {
                if let Some(came) = work() {
                    let _ = said.send(came);
                }
            });
        self.under_way.push(UnderWay {
            read,
            came,
            how,
            since: Instant::now(),
        });
    }

    fn clipboard(&mut self, read: ReadId, tool: Tool) {
        let (said, came) = oneshot::channel();
        let number = self.images + 1;
        let mut task = JoinSet::new();
        task.spawn(async move {
            let came = match tool.image(number).await {
                Ok(image) => Read::Files(vec![image]),
                Err(why) => Read::Refused(why),
            };
            let _ = said.send(came);
        });
        self.under_way.push(UnderWay {
            read,
            came,
            how: How::Clipboard { _task: task },
            since: Instant::now(),
        });
    }
}

/// Where `session` says that a file may be read from.
fn places(session: &dyn SessionHandle, machine: Option<&Machine>) -> Places {
    if let Some(machine) = machine {
        // A name that starts in the session's folder is none of this machine's.
        return Places {
            folder: None,
            denied: Some(machine.read_denied.clone()),
            home: std::env::home_dir(),
        };
    }
    Places {
        folder: session.cwd(),
        denied: session.read_denied(),
        home: std::env::home_dir(),
    }
}

/// What the files that a line names came to, each in its place.
pub(crate) type Named = Vec<Result<Attachment, Refused>>;

impl Attended<'_> {
    /// Begin to read what the app asked for, and stop what it does not want any more.
    pub(super) fn follow_reads(&mut self) {
        let mut app = self.shared.app();
        let wanted = app.take_reads();
        self.reading.under_way.retain(|one| app.wants(one.read));
        for (read, wanted) in wanted {
            match wanted {
                Wanted::Paths(paths) => {
                    let places = places(&**self.session, app.machine.as_deref());
                    self.reading.paths(read, paths, places);
                }
                Wanted::Clipboard => match Tool::choose(&Surroundings::read(&on_path)) {
                    Ok(tool) => self.reading.clipboard(read, tool),
                    // Nothing that waits for it goes after a refusal.
                    Err(why) => {
                        app.read_came(read, Read::Refused(why));
                        self.dirty = true;
                    }
                },
            }
        }
    }

    /// Send `outgoing` once the files at `mentions` in it were read, which are attached to it
    /// when they can be.
    pub(super) fn send_with(&mut self, outgoing: Outgoing, mentions: Vec<Mention>) {
        self.dirty = true;
        // Something else is at work, which the message does not wait for.
        if mentions.is_empty() || self.running.is_some() {
            return self.send_on(outgoing);
        }
        let read = mentions.clone();
        let machine = self.shared.app().machine.clone();
        self.begins(
            Job::Attach {
                outgoing: Some(outgoing),
                mentions,
            },
            None,
        );
        self.on_a_thread(
            |_| Ran::Attached(Vec::new()),
            |_, session| async move {
                let places = places(&*session, machine.as_deref());
                let read = read.iter().map(|mention| find(mention, &places));
                Ran::Attached(read.collect())
            },
        );
    }

    fn send_on(&mut self, outgoing: Outgoing) {
        if let Outgoing::Skills { input, .. } = &outgoing {
            self.shared.app().echoed(input);
        }
        match outgoing {
            // The session has a turn from here already, so it is where it belongs.
            Outgoing::Steer(_) | Outgoing::Again { .. } => self.send_now(outgoing),
            _ => self.send_placed(outgoing),
        }
    }

    /// Attach the files that were read for `outgoing`, say which could not be, and send it.
    pub(super) fn is_attached(
        &mut self,
        outgoing: Option<Outgoing>,
        mentions: &[Mention],
        read: Named,
    ) {
        let Some(mut outgoing) = outgoing else {
            return;
        };
        let carries = !matches!(outgoing, Outgoing::Skills { .. });
        if let Some(input) = outgoing.input() {
            let refused = attach(input, mentions, read, carries);
            let mut app = self.shared.app();
            for why in refused {
                app.warning(why.message, why.hint);
            }
        }
        self.send_on(outgoing);
    }
}

/// Attach the files that `input` names at `mentions` for `session`, and answer why any is not.
pub(crate) fn read_named(
    mut input: Input,
    mentions: &[Mention],
    session: &dyn SessionHandle,
    machine: Option<&Machine>,
) -> (Input, Vec<Warning>) {
    let places = places(session, machine);
    let read = mentions.iter().map(|mention| find(mention, &places));
    let read = read.collect();
    let refused = attach(&mut input, mentions, read, true);
    (input, refused)
}

/// Read the file that `mention` means: the first of its spellings that there is.
fn find(mention: &Mention, places: &Places) -> Result<Attachment, Refused> {
    let reach = match mention.typed_here {
        true => Reach::Anywhere,
        false => Reach::Folder,
    };
    let mut found = Err(Refused::Missing);
    for path in &mention.paths {
        found = named(path, places, reach);
        if found != Err(Refused::Missing) {
            break;
        }
    }
    found
}

/// Put on `input` the files that were `read` at `mentions` in it, and answer why any is not.
///
/// What is attached is not named to the session any more, which would read it as text. One
/// that is no file to attach still is, and so is one that is not there: the session says what
/// is wrong with it.
fn attach(input: &mut Input, mentions: &[Mention], read: Named, carries: bool) -> Vec<Warning> {
    let mut refused = Vec::new();
    for (mention, came) in mentions.iter().zip(read) {
        let why = match came {
            Err(Refused::Missing | Refused::NotOne) => continue,
            Err(why) => Some((why.said(), why.hint())),
            Ok(_) if !carries => Some((
                "a line that loads a skill cannot carry a file".to_owned(),
                "send the file in a message without the skill",
            )),
            Ok(file) => {
                let held: Vec<&Attachment> = input.attachments.iter().collect();
                let is_held = held.iter().any(|held| held.bytes() == file.bytes());
                match without_room(&held, std::slice::from_ref(&file)) {
                    Some(_) => Some((
                        crate::attach::over_the_line_as_a_reason(),
                        crate::attach::SEND_FIRST,
                    )),
                    None => {
                        if !is_held {
                            input.attachments.push(file);
                        }
                        None
                    }
                }
            }
        };
        if let Some((said, hint)) = why {
            let written = input.text.get(mention.range.clone()).unwrap_or_default();
            refused.push((format!("`{}`", display_safe(written)), (said, hint)));
        }
        input.expand.retain(|name| *name != mention.range);
    }
    grouped(refused)
        .into_iter()
        .map(|(files, (said, hint))| {
            let was = if files.len() == 1 { "was" } else { "were" };
            let files = joined(&files);
            Warning::new(format!("{files} {was} sent as typed: {said}"), hint)
        })
        .collect()
}

#[cfg(test)]
mod tests;
