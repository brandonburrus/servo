//! What a session does for a plugin, rather than for a person or for the model.
//!
//! A plugin that sees to something in the background holds no way to drive its session. It
//! has this much of it: one more turn, a question to the owner, and a hold on the session.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use serde_json::{Map, Value};
use servo_agent_sdk::{
    CallId, ContentPart, Error, OwnTurn, OwnerNews, QuestionReply, QuestionRequest, Result,
    StayOpen, TurnId, WakeTrigger,
};
use tokio::sync::mpsc;

use super::{Call, Counted, Idle, off_the_runtime};
use crate::background::Background;
use crate::events::Emitter;
use crate::outside::{check_outside_name, fenced};
use crate::plugins::RedactionBoundary;
use crate::sealed::Sealed;
use crate::session::{Approvals, Ids, OwnerAsked as Asked, SessionRefresher, ask_owner};

/// Shared by a session and the handles of whatever runs inside it. It works from the moment
/// the session is driven.
#[derive(Clone, Default)]
pub(crate) struct OwnWork {
    wired: Sealed<OnceLock<Wired>>,
    /// How many hold the session open.
    held: Arc<AtomicUsize>,
    /// How many of a plugin's questions wait for the owner.
    asking: Arc<AtomicUsize>,
}

/// The parts of a driven session that it works with.
pub(super) struct Wired {
    pub(super) calls: mpsc::WeakUnboundedSender<Call>,
    pub(super) idle: Arc<Idle>,
    pub(super) ids: Ids,
    pub(super) owner: Weak<Approvals>,
    /// The jobs and agents of the session.
    pub(super) background: Weak<Background>,
    pub(super) refresher: Option<Weak<dyn SessionRefresher>>,
}

impl fmt::Debug for OwnWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnWork")
            .field("held", &self.is_held())
            .finish_non_exhaustive()
    }
}

impl OwnWork {
    /// Have it reach the session that is driven through the calls of `wired`.
    pub(super) fn wire(&self, wired: Wired) {
        let _ = self.wired.set(wired);
    }

    /// Whether something holds the session open.
    pub(crate) fn is_held(&self) -> bool {
        self.held.load(Ordering::Acquire) > 0
    }

    /// Whether a plugin waits for the owner's answer.
    pub(crate) fn is_asking(&self) -> bool {
        self.asking.load(Ordering::Acquire) > 0
    }

    /// See [`SessionOps::goes_on`](servo_agent_sdk::SessionOps::goes_on).
    pub(crate) fn goes_on(&self) -> bool {
        let more = |wired: &Wired| {
            let background = wired.background.upgrade();
            // The turns are counted last: whatever starts one counts it before it stops
            // being waited for.
            background.is_some_and(|background| background.has_more_to_say())
                || wired.idle.at_work().turns > 1
        };
        self.is_held() || self.is_asking() || self.wired.get().is_some_and(more)
    }

    pub(crate) fn stay_open(&self) -> Option<StayOpen> {
        self.wired.get()?;
        Some(StayOpen::counted(&self.held))
    }

    pub(crate) fn tell_owner(&self, news: OwnerNews) {
        if let Some(owner) = self.wired.get().and_then(|wired| wired.owner.upgrade()) {
            owner.news(news);
        }
    }

    /// What `act` gives, done while the session can not come to its end, or `None` once that
    /// has. It runs with the count of turns locked, so it must not take a lock that anything
    /// holds while it starts a turn.
    pub(crate) fn while_open<T>(&self, act: impl FnOnce() -> T) -> Option<T> {
        match self.wired.get() {
            Some(wired) => wired.idle.while_open(act),
            None => Some(act()),
        }
    }

    /// Queue `turn` behind whatever waits already.
    pub(crate) fn start(&self, turn: OwnTurn, redaction: &RedactionBoundary) -> Result<TurnId> {
        let mut input = turn.text;
        for (from, text) in turn.outside {
            check_outside_name(&from)?;
            input.push_str("\n\n");
            for part in fenced(&from, Vec::new(), text) {
                if let ContentPart::Text { text } = part {
                    input.push_str(&text);
                }
            }
        }
        let trigger = WakeTrigger::Plugin {
            plugin: turn.plugin,
            cause: redaction.redact_text(&turn.cause),
        };
        let Wired {
            calls, idle, ids, ..
        } = self.wired()?;
        // Counted before it is sent, so nobody is told in between that nothing runs.
        let count = Counted::if_open(idle).ok_or_else(over)?;
        let turn = TurnId::from(ids.next("turn"));
        let call = Call::OwnTurn {
            turn: turn.clone(),
            input,
            trigger,
            count,
        };
        if calls
            .upgrade()
            .is_none_or(|calls| calls.send(call).is_err())
        {
            return Err(over());
        }
        Ok(turn)
    }

    /// Have the session reload its config once it is idle, before the next turn.
    pub(crate) fn apply_config(&self) -> Result<()> {
        let calls = self.wired()?.calls.upgrade().ok_or_else(over)?;
        calls.send(Call::Apply { reply: None }).map_err(|_| over())
    }

    /// Put `question` to the owner, and wait for what becomes of it. `None` when nobody is there
    /// to answer, as in a headless run.
    pub(crate) async fn ask(
        &self,
        question: QuestionRequest,
        emitter: &Emitter,
        redaction: &RedactionBoundary,
    ) -> Result<Option<QuestionReply>> {
        let Wired { ids, owner, .. } = self.wired()?;
        let owner = owner.upgrade().ok_or_else(over)?;
        let mut question = question.validate()?;
        if question.look.secret {
            return Err(Error::Invalid(
                "only a command can ask the user for a secret".to_owned(),
            ));
        }
        if !owner.asks_now() {
            return Ok(None);
        }
        question.question = redaction.redact_text(&question.question);
        question.title = question.title.map(|title| redaction.redact_text(&title));
        let look = &mut question.look;
        look.warning = look.warning.take().map(|said| redaction.redact_text(&said));
        for text in look.texts_mut() {
            *text = redaction.redact_text(text);
        }
        let _asking = StayOpen::counted(&self.asking);
        // It belongs to no call, and its record has to name one.
        question.look.is_beside = true;
        let call_id = CallId::from(ids.next("call"));
        match ask_owner(&owner, emitter, ids, &call_id, question).await {
            Asked::Answered(reply) => Ok(Some(reply)),
            Asked::Declined => Ok(Some(QuestionReply::Declined)),
            Asked::Unattended => Ok(None),
            Asked::Cancelled(why) => Err(Error::Other(why)),
        }
    }

    /// See [`SessionOps::plugin_settings`](servo_agent_sdk::SessionOps::plugin_settings).
    pub(crate) async fn plugin_settings(&self, plugin: &str) -> Result<Map<String, Value>> {
        let (refresher, plugin) = (self.refresher()?, plugin.to_owned());
        off_the_runtime(move || refresher.plugin_settings(&plugin)).await
    }

    /// Write `settings`, and have the session read the config again when its turn is over.
    pub(crate) async fn save_plugin_settings(
        &self,
        plugin: &str,
        settings: Vec<(Vec<String>, Value)>,
    ) -> Result<PathBuf> {
        let (refresher, plugin) = (self.refresher()?, plugin.to_owned());
        let calls = self.wired()?.calls.upgrade().ok_or_else(over)?;
        let written =
            off_the_runtime(move || refresher.save_plugin_settings(&plugin, &settings)).await?;
        let _ = calls.send(Call::Apply { reply: None });
        Ok(written)
    }

    fn refresher(&self) -> Result<Arc<dyn SessionRefresher>> {
        let refresher = self.wired()?.refresher.as_ref().and_then(Weak::upgrade);
        refresher
            .ok_or_else(|| Error::Other("this session cannot read its config again".to_owned()))
    }

    fn wired(&self) -> Result<&Wired> {
        self.wired
            .get()
            .ok_or_else(|| Error::Other("the session is still opening".to_owned()))
    }
}

fn over() -> Error {
    Error::Other("the session is no longer running".to_owned())
}

#[cfg(test)]
mod tests;
