//! What the screen shows of a session that no event says: its names, how full its context
//! is, what its title and status lines run, and what the last turn changed.
//!
//! All of it is asked for beside the loop, so a frame never waits, and only when something
//! happened that it may have changed with.

use std::path::Path;
use std::sync::Arc;

use futures::future::BoxFuture;
use servo_agent_sdk::protocol::{ContextInfo, TurnId};
use servo_agent_sdk::{
    ChangeView, ModelNames, RowValue, SessionHandle, SessionId, SessionSurfaces,
};

use crate::app::App;
use crate::figures::{self, Lines};
use crate::readout::script::{Ended, Scripts};
use crate::readout::{About, ContextUse, wants};

/// One thing that is asked for.
struct Asked<K, T> {
    /// What it was last asked for.
    of: Option<K>,
    out: Option<BoxFuture<'static, T>>,
}

impl<K, T> Default for Asked<K, T> {
    fn default() -> Self {
        Self {
            of: None,
            out: None,
        }
    }
}

impl<K: PartialEq, T> Asked<K, T> {
    /// Ask with `ask` for `of`, unless that was asked for. What is still out for another is
    /// dropped.
    fn follow(&mut self, of: K, ask: impl FnOnce() -> BoxFuture<'static, T>) {
        if self.of.as_ref() != Some(&of) {
            self.out = Some(ask());
            self.of = Some(of);
        }
    }

    /// The answer, which with nothing asked is never.
    async fn next(&mut self) -> T {
        let Some(out) = &mut self.out else {
            return std::future::pending().await;
        };
        let answer = out.await;
        self.out = None;
        answer
    }
}

/// What arrived.
pub(crate) enum News {
    Names(ModelNames),
    Context(Option<ContextUse>),
    /// What a turn changed.
    Turn(TurnId, Option<Lines>),
    Figures(figures::News),
    Printed(Ended),
}

/// What the loop waits on for the screen to keep up with its session.
#[derive(Default)]
pub(crate) struct Upkeep {
    session: Option<SessionId>,
    /// By which reading of the config they are of.
    names: Asked<u64, ModelNames>,
    /// By the replies so far and the model.
    context: Asked<(u64, String), Option<ContextUse>>,
    turn: Asked<TurnId, (TurnId, Option<Lines>)>,
    figures: figures::Watch,
    scripts: Scripts,
}

impl Upkeep {
    /// Ask for what may have changed. What was known of another session is dropped.
    pub(crate) fn follow(
        &mut self,
        app: &mut App,
        session: &Arc<dyn SessionHandle>,
        surfaces: Option<&Arc<dyn SessionSurfaces>>,
    ) {
        let id = session.id();
        if self.session.as_ref() != Some(&id) {
            self.session = Some(id);
            self.context = Asked::default();
            self.turn = Asked::default();
            // A page of a conversation that was resumed is not news of its turns.
            self.turn.of = app.ended_turn().cloned();
        }
        if let Some(surfaces) = surfaces {
            let folder = app.workspace.clone();
            self.names.follow(app.look.read, || {
                let surfaces = Arc::clone(surfaces);
                // It reads files, one of them large.
                let read = move || surfaces.model_names(Path::new(&folder));
                let read = tokio::task::spawn_blocking(read);
                Box::pin(async move { read.await.unwrap_or_default() })
            });
        }
        if wants(
            &app.look.rows,
            &[
                RowValue::ContextPercent,
                RowValue::ContextUsed,
                RowValue::ContextWindow,
            ],
        ) {
            let of = (app.beats.spent, app.model.clone());
            self.context.follow(of, || {
                let session = Arc::clone(session);
                Box::pin(async move { session.context().await.ok().map(|info| used(&info)) })
            });
        }
        if let Some(turn) = app.ended_turn().cloned() {
            self.turn.follow(turn.clone(), || {
                let session = Arc::clone(session);
                Box::pin(async move { (turn, changed(&*session).await) })
            });
        }
        self.figures.follow(app, session);
        self.scripts.follow(app);
    }

    /// The next answer. What is waited for is held here, so a `select` that drops this call
    /// loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        tokio::select! {
            names = self.names.next() => News::Names(names),
            context = self.context.next() => News::Context(context),
            (turn, lines) = self.turn.next() => News::Turn(turn, lines),
            figure = self.figures.next() => News::Figures(figure),
            ended = self.scripts.next() => News::Printed(ended),
        }
    }

    /// Take in an answer. Says whether the screen changes.
    pub(crate) fn heard(&mut self, app: &mut App, news: News) -> bool {
        match news {
            News::Names(names) => {
                let old = std::mem::replace(&mut app.names, names);
                old != app.names
            }
            News::Context(context) => std::mem::replace(&mut app.context, context) != app.context,
            News::Turn(turn, lines) => app.turn_changed(&turn, lines),
            News::Figures(figure) => figures::heard(app, figure),
            News::Printed(ended) => self.scripts.heard(app, ended),
        }
    }
}

/// What is known of how full the context is. An edit since the last request makes its count
/// one of another context.
fn used(info: &ContextInfo) -> ContextUse {
    ContextUse {
        used: info
            .last_input_tokens
            .filter(|_| info.edits.len() <= info.measured_edits),
        window: info.limit,
    }
}

/// The lines that the last turn changed.
async fn changed(session: &dyn SessionHandle) -> Option<Lines> {
    Lines::of(&session.changes(&ChangeView::Turn).await.ok()?)
}

/// Read what `session` says of itself into `app`, when a line shows it. Says whether it is
/// something else than before.
pub(crate) fn refresh_about(app: &mut App, session: &dyn SessionHandle) -> bool {
    let shown = |value| wants(&app.look.rows, &[value]);
    let about = About {
        title: shown(RowValue::Title)
            .then(|| session.title())
            .flatten()
            .map(|title| session.redact_text(&title)),
        session: shown(RowValue::Session).then(|| session.id().to_string()),
        sandboxed: shown(RowValue::Sandbox)
            .then(|| session.sandbox())
            .flatten()
            .map(|posture| posture.sandboxed),
    };
    std::mem::replace(&mut app.about, about) != app.about
}

#[cfg(test)]
mod tests;
