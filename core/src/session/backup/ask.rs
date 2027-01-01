//! Asking the owner before the session goes on with a backup model.

use servo_agent_plugin_sdk::{QuestionReply, QuestionRequest};

use super::super::owner::asking::{Asked, ask};
use super::*;

const STOP: &str = "Stop";

/// What the owner wants done about a provider that is down.
pub(super) enum Wanted {
    Switch,
    KeepTrying,
    /// End the turn with the error, and with why nobody was asked, when nobody was.
    Stop(Option<&'static str>),
    Interrupted,
}

impl Session {
    /// Ask whether to go on with `backup` after `error`, when the config wants that.
    ///
    /// An agent has nobody at it, so what it asks goes to the owner of the session above
    /// it and is recorded there, as its permission questions are.
    pub(super) async fn ask_before_backup(
        &self,
        backup: &ResolvedModel,
        error: &Error,
        cancel: &CancellationToken,
    ) -> Wanted {
        let providers = self.settings.providers.as_ref();
        if !providers.is_some_and(|providers| providers.asks_before_backup()) {
            return Wanted::Switch;
        }
        let agent = self.place.agent.as_ref();
        let desk = match agent {
            Some(_) => self.permissions.desk(),
            None => Some(self.desk()).filter(Desk::attended),
        };
        let Some(desk) = desk else {
            return Wanted::Stop(Some(UNATTENDED));
        };
        let now = self.model_choice();
        let switch = format!("Switch to {}/{}", backup.provider, backup.id);
        let keep = format!("Keep trying {}/{}", now.provider, now.model);
        let who = agent.map_or_else(String::new, |agent| {
            format!("Agent {} ({}): ", agent.id, agent.label)
        });
        let outage = outage(error);
        let asked = format!(
            "{who}{} {}. Go on with a backup model?",
            now.provider,
            outage.outage()
        );
        let request = QuestionRequest::new(desk.redaction.redact_text(&asked))
            .with_title("Backup model")
            .with_choices(vec![switch.clone(), keep.clone(), STOP.to_owned()], false)
            .validate();
        let Ok(request) = request else {
            return Wanted::Stop(None);
        };
        // An agent that waits for the owner works on nothing meanwhile.
        if let Some(seat) = &self.place.seat {
            seat.release();
        }
        let call_id = CallId::new(desk.ids.next("backup"));
        let answer = tokio::select! {
            biased;
            () = cancel.cancelled() => return Wanted::Interrupted,
            answer = ask(&desk.owner, &desk.emitter, &desk.ids, &call_id, request) => answer,
        };
        if let Some(seat) = &self.place.seat {
            tokio::select! {
                biased;
                () = seat.take(Turnstile::Returning) => {}
                () = cancel.cancelled() => return Wanted::Interrupted,
            }
        }
        let chosen = match answer {
            Asked::Answered(QuestionReply::AnsweredChoices { choices, .. }) => choices,
            Asked::Unattended => return Wanted::Stop(Some(UNATTENDED)),
            Asked::Answered(_) | Asked::Declined | Asked::Cancelled(_) => Vec::new(),
        };
        match chosen.first() {
            Some(chosen) if *chosen == switch => Wanted::Switch,
            Some(chosen) if *chosen == keep => Wanted::KeepTrying,
            _ => Wanted::Stop(None),
        }
    }
}

const UNATTENDED: &str =
    "No backup model was tried: model.backup_switch is \"ask\", and nobody was there to ask";
