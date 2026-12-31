//! `servo session wait <id>`: block until a session is finished, and exit as `servo run`
//! would have.

use std::pin::pin;
use std::time::Duration;

use futures::StreamExt as _;
use servo_agent_core::connection::{RemoteSession, Waited};
use servo_agent_core::{ConfigOverride, EventSink as _, LoadedConfig, ProjectConfigPolicy};
use servo_agent_sdk::{
    AttentionKind, Error, Event, EventPayload, OwnerNeed, SessionDriver as _, SessionId,
    StreamItem, TransientPayload, WatchFrom, Watched,
};
use tokio::time::{sleep, timeout};

use super::{fail, stopping, store};
use crate::args::{Fail, WaitArgs};
use crate::out::Out;
use crate::run::misfit_lines;
use crate::sink::{Mode, StreamSink};
use crate::table::printable_json;
use crate::{app, host, style};
use ending::Ending;

mod ending;

/// How long a host that is gone may take to be known as gone.
const MOMENT: Duration = Duration::from_secs(1);

/// How long a question can be open that the settings refuse at once. The session announces
/// only the others, but not again to somebody who comes later.
const SETTLES: Duration = Duration::from_millis(500);

/// Wait for the session `args` names, and say what it came to.
pub(crate) fn run(args: &WaitArgs, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let id = stopping::the_one(&args.id)?;
    let view = View::new(id.clone(), args.progress, args.json, overrides)?;
    let hosts = host::for_script()?;
    crate::driving_runtime()?.block_on(async {
        let waiting = async {
            let running = hosts.running(&id).await;
            match running.map_err(|error| view.unreached(&error))? {
                Some(session) => view.follow(&session).await,
                None => view.conclude(&Waited::Ended),
            }
        };
        let Some(limit) = args.timeout else {
            return waiting.await;
        };
        match timeout(limit, waiting).await {
            Ok(waited) => waited,
            Err(_) => view.give_up(limit),
        }
    })
}

/// What somebody who waits for the session `id` is told.
pub(super) struct View {
    id: SessionId,
    /// Whether what the session does is told as well.
    progress: bool,
    json: bool,
    sink: StreamSink,
}

impl View {
    /// Only the person's own config is read: the session can be of another project.
    pub(super) fn new(
        id: SessionId,
        progress: bool,
        json: bool,
        overrides: &[ConfigOverride],
    ) -> Result<Self, Fail> {
        let sources = app::sources_at(None, ProjectConfigPolicy::UserOnly, &overrides.into())?;
        let tui = LoadedConfig::read(&sources)?.tui();
        style::adopt(&tui.theme);
        let mode = Mode::Human {
            quiet: !progress,
            commands: tui.shown.commands,
        };
        Ok(Self {
            id,
            progress,
            json,
            // The answer is said once, when it is known to be the last.
            sink: StreamSink::new(mode, false, None, &tui.theme),
        })
    }

    /// Wait for `session` to be finished, and say what it came to.
    pub(super) async fn follow(&self, session: &RemoteSession) -> Result<u8, Fail> {
        let waited = self.watch(session).await;
        let waited = waited.map_err(|error| self.unreached(&error))?;
        // Nobody waits for it any more, whatever comes of this.
        let _ = session.leave().await;
        self.conclude(&waited)
    }

    async fn watch(&self, session: &RemoteSession) -> Result<Waited, Error> {
        let mut waited = pin!(session.until_finished());
        let Watched {
            moment, mut events, ..
        } = match session.watch(WatchFrom::Newest(1)).await {
            Ok(watched) => watched,
            // What a host that has just gone leaves unanswered.
            Err(error) => {
                return match timeout(MOMENT, waited).await {
                    Ok(waited) => Ok(waited),
                    Err(_) => Err(error),
                };
            }
        };
        let mut open: Vec<_> = moment.waiting.iter().filter_map(question).collect();
        let mut settled = pin!(sleep(SETTLES));
        let waited = loop {
            tokio::select! {
                biased;
                Some(item) = events.next() => self.take(item, &mut open),
                () = &mut settled, if !open.is_empty() => {
                    open.drain(..).for_each(|(_, need)| self.tell_need(need));
                }
                waited = &mut waited => break waited,
            }
        };
        // The last events can have come between the two looks.
        while let Ok(Some(item)) = timeout(Duration::ZERO, events.next()).await {
            self.take(item, &mut open);
        }
        Ok(waited)
    }

    /// Tell what `item` says. `open` are the questions from before this began to listen that
    /// nobody was told of yet.
    fn take(&self, item: StreamItem, open: &mut Vec<(String, OwnerNeed)>) {
        let StreamItem::Event { event, .. } = item else {
            return;
        };
        if self.progress {
            // It is a view, and cannot fail.
            let _ = self.sink.write((*event).clone());
        }
        if let Some(answered) = answered(&event) {
            open.retain(|(id, _)| id != answered);
        }
        if let Some(need) = announced(&event) {
            if let Some(at) = open.iter().position(|(_, open)| *open == need) {
                open.remove(at);
            }
            self.tell_need(need);
        }
    }

    /// Say that the session needs its owner.
    fn tell_need(&self, need: OwnerNeed) {
        // Behind what the session did before it asked.
        self.sink.settle();
        let id = &self.id;
        let need = need.line();
        style::say(style::stderr(format_args!("{need} (session {id})")));
        style::say(style::hint(format_args!(
            "servo session resume {id} opens it"
        )));
    }

    /// Say what the session came to, by its log.
    fn conclude(&self, waited: &Waited) -> Result<u8, Fail> {
        let log = store()?.0.committed(&self.id).map_err(fail)?;
        self.say(ending::of(&self.id, &log, waited))
    }

    fn give_up(&self, limit: Duration) -> Result<u8, Fail> {
        let after = match limit.as_secs() {
            1 => "1 second".to_owned(),
            seconds => format!("{seconds} seconds"),
        };
        let problem = format!("session {} was not finished after {after}", self.id);
        let lines = vec![
            style::error(problem),
            style::hint("it goes on; wait for it again, or give --timeout more seconds"),
        ];
        self.say(Ending {
            lines,
            ..Ending::timed_out()
        })
    }

    fn say(&self, ending: Ending) -> Result<u8, Fail> {
        let fits = ending.result.as_ref().map(|result| result.valid);
        if self.json {
            self.sink.settle();
            Out::stdout().line(ending.json(&self.id))?;
        } else if let Some(answer) = ending.answer {
            match fits {
                None => self.sink.answer(answer),
                Some(true) => Out::stdout().line(printable_json(answer.trim().to_owned()))?,
                // It is said with why it does not fit.
                Some(false) => {}
            }
        }
        self.sink.settle();
        let misfit = ending.result.iter();
        let misfit = misfit.flat_map(|result| misfit_lines(result, self.json));
        // What the progress has told of already is not told again.
        let failure = ending.failure.filter(|_| !self.sink.told());
        let failure = failure.into_iter().flat_map(|why| {
            let hint = format!("servo session resume {} goes on with it", self.id);
            [style::error(why), style::hint(hint)]
        });
        for line in misfit.chain(failure).chain(ending.lines) {
            style::say(line);
        }
        Ok(ending.exit_code)
    }

    /// Why the session cannot be waited for.
    fn unreached(&self, error: &Error) -> Fail {
        let hint = format!("servo session resume {} opens it", self.id);
        Fail::read(error.message(), &hint)
    }
}

/// What a session came to, for whoever started it and goes on by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Came {
    /// It did what it was to do, and answered this.
    Completed(Option<String>),
    Stopped,
    /// It failed, for this reason when it is known.
    Failed(Option<String>),
}

/// What `session` came to by its `log`, once a wait for it came to `waited`.
pub(crate) fn came_to(session: &SessionId, log: &[Event], waited: &Waited) -> Came {
    let ending = ending::of(session, log, waited);
    match ending.reason {
        "completed" => Came::Completed(ending.answer),
        "stopped" | "interrupted" => Came::Stopped,
        _ => Came::Failed(ending.failure),
    }
}

/// The question that `event` asks: its ID, and what it needs the owner for.
fn question(event: &Event) -> Option<(String, OwnerNeed)> {
    match &event.payload {
        EventPayload::ApprovalRequested { approval_id, .. } => {
            Some((approval_id.to_string(), OwnerNeed::Permission))
        }
        EventPayload::PermissionRequested { permission_id, .. } => {
            Some((permission_id.to_string(), OwnerNeed::Permission))
        }
        EventPayload::GrantRequested { grant_id, .. } => {
            Some((grant_id.to_string(), OwnerNeed::Permission))
        }
        EventPayload::QuestionRequested { question_id, .. } => {
            Some((question_id.to_string(), OwnerNeed::Question))
        }
        _ => None,
    }
}

/// The ID of the question that `event` ends.
fn answered(event: &Event) -> Option<&str> {
    match &event.payload {
        EventPayload::ApprovalResolved { approval_id, .. } => Some(approval_id.as_str()),
        EventPayload::PermissionResolved { permission_id, .. } => Some(permission_id.as_str()),
        EventPayload::GrantResolved { grant_id, .. } => Some(grant_id.as_str()),
        EventPayload::QuestionResolved { question_id, .. } => Some(question_id.as_str()),
        _ => None,
    }
}

/// What the session announces with `event` that it needs its owner for.
fn announced(event: &Event) -> Option<OwnerNeed> {
    let EventPayload::Transient(TransientPayload::Attention {
        kind: AttentionKind::NeedsYou,
        line,
        ..
    }) = &event.payload
    else {
        return None;
    };
    let needs = [
        OwnerNeed::Permission,
        OwnerNeed::Question,
        OwnerNeed::Keychain,
    ];
    needs.into_iter().find(|need| need.line() == line)
}

#[cfg(test)]
mod tests;
