//! `/reflect here`: the owner has the session that they are in read at once.
//!
//! It is read by the rules that a round has, but it need not have rested, and it works while
//! reflection is off. The owner goes on meanwhile, and the conversation says what came of it.

use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    FrontendServices, NoticeKind, PastSession, Result, SessionCtx, SessionHandle, SessionId,
    SessionOps,
};
use tokio::time::sleep;

use crate::kept::Pass;
use crate::pass::{Hub, NotRead, Reflection};
use crate::{outside, page, review};

/// How long until it is looked again whether another pass is over.
const AGAIN: Duration = Duration::from_secs(1);

const READS: &str = "Reading this session. You can keep working, and the result shows up here";
const READS_ALREADY: &str = "This session is being read already";
const NOT_ONE: &str = "This session can't be read. It has no message yet, it is not saved, or it \
     belongs to an agent or an automation";
const OF_OURS: &str = "This session is about a suggestion of reflection, which does not learn from \
     those";
const NOTHING: &str = "There is nothing in this session to learn from yet";
const NOTHING_NEW: &str = "Nothing happened in this session since it was last read";
const NO_LESSON: &str = "This session was read, and there was nothing to learn from it";

/// Whether `past` is a session that reflection opened for a suggestion. It would learn from
/// the talk about its own.
pub(crate) fn is_ours(past: &PastSession) -> bool {
    let ours = [review::PURPOSE, outside::PURPOSE];
    past.purpose.as_deref().is_some_and(|it| ours.contains(&it))
}

/// The session is being read because its owner asked, until this is dropped.
struct Asked {
    hub: Arc<Hub>,
    session: SessionId,
}

impl Asked {
    /// `None` while it is being read already.
    fn new(hub: &Arc<Hub>, session: SessionId) -> Option<Self> {
        let is_new = hub.lock().asked.insert(session.clone());
        is_new.then(|| Self {
            hub: Arc::clone(hub),
            session,
        })
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.hub.lock().asked.remove(&self.session);
    }
}

async fn this(session: &dyn SessionOps) -> Result<Option<PastSession>> {
    let sessions = session.past_sessions()?.list().await?;
    Ok(sessions.into_iter().find(|past| past.is_this))
}

/// Start to read the session that `session` is.
pub(crate) async fn run(
    reflection: &Arc<Reflection>,
    services: &dyn FrontendServices,
    session: &dyn SessionHandle,
) {
    let tell = |text: &str| services.notice(NoticeKind::Feedback, &session.redact_text(text));
    let past = match this(session).await {
        Ok(Some(past)) => past,
        Ok(None) => return tell(NOT_ONE),
        Err(why) => return tell(&format!("This session was not read: {why}")),
    };
    if is_ours(&past) {
        return tell(OF_OURS);
    }
    let ctx = session.plugin_ctx(crate::ID);
    let Some((ctx, session)) = ctx.and_then(|ctx| ctx.session().map(|it| (ctx, it))) else {
        return tell(NOT_ONE);
    };
    let Some(asked) = Asked::new(&reflection.hub, past.id) else {
        return tell(READS_ALREADY);
    };
    services.done();
    tell(READS);
    let reflection = Arc::clone(reflection);
    tokio::spawn(async move {
        let said = reflection.here(session.as_ref(), &ctx).await;
        drop(asked);
        if let Some(said) = said {
            ctx.notice(NoticeKind::Feedback, &said);
        }
    });
}

impl Reflection {
    /// Read the session that `session` is. Says what came of it, or `None` when it was left
    /// before its turn came.
    async fn here(&self, session: &dyn SessionOps, ctx: &SessionCtx) -> Option<String> {
        let not_read =
            |why: &dyn std::fmt::Display| Some(format!("This session was not read: {why}"));
        let _held = loop {
            match self.kept.lock() {
                Ok(Some(held)) => break held,
                Ok(None) => sleep(AGAIN).await,
                Err(why) => return not_read(&why),
            }
            if ctx.session_ending() {
                return None;
            }
        };
        // It can have gone on while another one was read.
        let past = match this(session).await {
            Ok(past) => past?,
            Err(why) => return not_read(&why),
        };
        let store = self.memories.get();
        let was_asked = match self.read(store.as_deref(), session, &past).await {
            Ok(was_asked) => was_asked,
            Err(why @ NotRead::Limit) => {
                return not_read(&format!("{why}. /reflect setup changes the limit"));
            }
            Err(why @ NotRead::NoPrice(_)) => {
                return not_read(&format!("{why}. /reflect setup can name another model"));
            }
            Err(why) => return not_read(&why),
        };
        let about = match self.kept.about(&past.id) {
            Ok(about) => about,
            Err(why) => return not_read(&why),
        };
        if about.tries > 0 {
            return not_read(&NotRead::NoUse);
        }
        Some(match about.passes.last() {
            None => NOTHING.to_owned(),
            Some(_) if !was_asked => NOTHING_NEW.to_owned(),
            Some(pass) => {
                self.tell(pass, ctx).await;
                came_of(pass)
            }
        })
    }

    /// The owner hears of what `pass` suggested now, so that no later session says it is new.
    async fn tell(&self, pass: &Pass, ctx: &SessionCtx) {
        if pass.offered.is_empty() || ctx.session_ending() {
            return;
        }
        let told = self.kept.change_suggestions(&self.project, |there| {
            for one in there.iter_mut() {
                one.told |= pass.offered.iter().any(|offered| offered.id == one.id);
            }
        });
        // At worst they hear of it twice.
        let _ = told.await;
    }
}

fn came_of(pass: &Pass) -> String {
    match page::kept_count(pass) {
        Some(kept) => format!("This session was read: {kept}. Look through it with /reflect"),
        None => NO_LESSON.to_owned(),
    }
}

#[cfg(test)]
mod tests;
