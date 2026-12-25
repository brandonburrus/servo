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
use tokio::time::timeout;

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
        let sources = app::sources_at(None, ProjectConfigPolicy::UserOnly, overrides)?;
        let tui = LoadedConfig::read(&sources)?.tui();
        style::adopt(&tui.theme);
        let mode = Mode::Human {
            quiet: !progress,
            commands: tui.bash_verbosity,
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
        for event in &moment.waiting {
            self.tell_need(event);
        }
        let waited = loop {
            tokio::select! {
                biased;
                Some(item) = events.next() => self.take(item),
                waited = &mut waited => break waited,
            }
        };
        // The last events can have come between the two looks.
        while let Ok(Some(item)) = timeout(Duration::ZERO, events.next()).await {
            self.take(item);
        }
        Ok(waited)
    }

    fn take(&self, item: StreamItem) {
        let StreamItem::Event { event, .. } = item else {
            return;
        };
        if self.progress {
            // It is a view, and cannot fail.
            let _ = self.sink.write((*event).clone());
        }
        self.tell_need(&event);
    }

    /// Say that the session needs its owner, if `event` does.
    fn tell_need(&self, event: &Event) {
        let Some(need) = need(event) else {
            return;
        };
        // Behind what the session did before it asked.
        self.sink.settle();
        let id = &self.id;
        let need = need.line();
        eprintln!("{}", style::stderr(format_args!("{need} (session {id})")));
        eprintln!(
            "{}",
            style::hint(format_args!("servo session resume {id} opens it"))
        );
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
            eprintln!("{line}");
        }
        Ok(ending.exit_code)
    }

    /// Why the session cannot be waited for.
    fn unreached(&self, error: &Error) -> Fail {
        let hint = format!("servo session resume {} opens it", self.id);
        Fail::read(error.message(), &hint)
    }
}

/// What `event` needs the owner for. Each question is asked with one event. The keychain has
/// none of its own, and is only announced.
fn need(event: &Event) -> Option<OwnerNeed> {
    match &event.payload {
        EventPayload::ApprovalRequested { .. } | EventPayload::PermissionRequested { .. } => {
            Some(OwnerNeed::Permission)
        }
        EventPayload::QuestionRequested { .. } => Some(OwnerNeed::Question),
        EventPayload::Transient(TransientPayload::Attention {
            kind: AttentionKind::NeedsYou,
            line,
            ..
        }) if line == OwnerNeed::Keychain.line() => Some(OwnerNeed::Keychain),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
