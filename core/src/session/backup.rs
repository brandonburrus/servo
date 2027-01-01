//! Going on with a backup model when the provider of the one in use is down.
//!
//! The contract is `spec/tech/provider-setup.md#backup-models`.

use servo_agent_plugin_sdk::{ErrorKind, ModelChangeReason, ModelRef};

use super::model_round::{ModelRound, Sent};
use super::*;
use crate::backup::{NO_PRICE, no_backup_worked, too_small, with_note};

mod ask;
use ask::Wanted;

/// Why the session asks another model.
pub(super) enum Cause {
    /// The owner chose it.
    Owner,
    /// The model it leaves failed this way.
    Backup(ErrorKind),
}

/// A round that failed with nothing said, so that another model can start it over.
struct Failure {
    error: Error,
    sent: Sent,
}

impl Session {
    /// Ask the model for one round, and go on with a backup when it cannot be reached.
    ///
    /// A round starts over from the beginning on another model, request hooks included:
    /// the effort, the options, and the price of a request are those of its model.
    pub(super) async fn ask_model(
        &mut self,
        turn_id: &TurnId,
        cancel: &CancellationToken,
        opening: bool,
    ) -> Round {
        let round = ModelRound::new(self, turn_id, self.settings.retry);
        match round.run(cancel, opening).await {
            Round::Failed {
                error,
                said,
                sent: Some(sent),
            } if error.is_retryable() && said.is_empty() => {
                let first = Failure { error, sent };
                self.after_failure(turn_id, cancel, opening, first).await
            }
            round => self.recorded(round),
        }
    }

    /// Go on after the model in use could not be reached: with a backup, with the same one
    /// again, or not at all, as the config and the owner want.
    async fn after_failure(
        &mut self,
        turn_id: &TurnId,
        cancel: &CancellationToken,
        opening: bool,
        mut failed: Failure,
    ) -> Round {
        while let Some(next) = self.other_models().first() {
            match self.ask_before_backup(next, &failed.error, cancel).await {
                Wanted::Switch => {
                    return self.go_on_elsewhere(turn_id, cancel, opening, failed).await;
                }
                Wanted::Interrupted => return interrupted(&failed),
                Wanted::Stop(why) => {
                    if let Some(why) = why {
                        failed.error = with_note(failed.error, why);
                    }
                    break;
                }
                Wanted::KeepTrying => {}
            }
            self.close_failed(&failed);
            let round = ModelRound::new(self, turn_id, self.settings.retry);
            match round.run(cancel, opening).await {
                Round::Failed {
                    error,
                    said,
                    sent: Some(sent),
                } if error.is_retryable() && said.is_empty() => failed = Failure { error, sent },
                round => return self.recorded(round),
            }
        }
        self.recorded(Round::Failed {
            error: failed.error,
            said: Reply::default(),
            sent: Some(failed.sent),
        })
    }

    /// Try the backups in order. When none works, the session is on the model it was on,
    /// and the turn ends with what was wrong with that one.
    async fn go_on_elsewhere(
        &mut self,
        turn_id: &TurnId,
        cancel: &CancellationToken,
        opening: bool,
        first: Failure,
    ) -> Round {
        let started = (
            Arc::clone(&self.provider),
            self.model_choice(),
            self.settings.reasoning.clone(),
            Vec::new(),
        );
        let started_effort = self.settings.reasoning_effort.clone();
        let mut last = Failure {
            error: first.error.clone(),
            sent: first.sent.clone(),
        };
        let mut unusable = Vec::new();
        for model in self.other_models() {
            let named = format!("{}/{}", model.provider, model.id);
            match self.switch_to_backup(&model, &last, cancel).await {
                Ok(()) => {}
                Err(_) if cancel.is_cancelled() => {
                    return interrupted(&last);
                }
                Err(_) if self.emitter.failure().is_some() => break,
                Err(why) => {
                    self.emitter.commit(CommittedPayload::ModelBackupSkipped {
                        provider: model.provider,
                        model: model.id,
                        reason: why.clone(),
                    });
                    unusable.push(format!("{named}: {why}"));
                    continue;
                }
            }
            let round = ModelRound::new(self, turn_id, self.settings.retry.of_backup());
            match round.run(cancel, opening).await {
                Round::Failed { error, said, sent }
                    if said.is_empty() && self.emitter.failure().is_none() =>
                {
                    let why = self.redaction.redact_error(error.clone());
                    unusable.push(format!("{named}: {why}"));
                    let sent = sent.unwrap_or_else(|| Sent {
                        // Nothing went out, so there is no request of its own to name.
                        closed: true,
                        ..last.sent.clone()
                    });
                    last = Failure { error, sent };
                }
                round => return self.recorded(round),
            }
        }
        if self.model_choice() != started.1 {
            let back = self.prepared_switch(started, started_effort, false);
            // No hook is asked: it is where the session was, and it has to be somewhere.
            let cause = Cause::Backup(outage(&last.error));
            if let Err(error) = self.commit_switch(back, &cause) {
                return Round::Failed {
                    error,
                    said: Reply::default(),
                    sent: None,
                };
            }
        }
        let error = match unusable.as_slice() {
            [] => first.error,
            unusable => no_backup_worked(first.error, unusable),
        };
        self.recorded(Round::Failed {
            error,
            said: Reply::default(),
            // The failure is that of the last request, whichever model it went to: the
            // ones before it are closed.
            sent: Some(Sent {
                closed: false,
                ..last.sent
            }),
        })
    }

    /// `round` with its failure in the log, when it is one of a request that was sent.
    fn recorded(&self, round: Round) -> Round {
        match round {
            Round::Failed {
                error,
                said,
                sent: Some(sent),
            } => Round::Failed {
                error: self.record_model_failure(error, &sent),
                said,
                sent: None,
            },
            round => round,
        }
    }

    /// The models to try when the one in use fails, in order: the main one first when it
    /// is another, then the main one's backups.
    fn other_models(&self) -> Vec<ResolvedModel> {
        let Some(providers) = &self.settings.providers else {
            return Vec::new();
        };
        let now = self.model_choice();
        let main = self.main_model.clone().unwrap_or_else(|| now.clone());
        let mut others: Vec<ResolvedModel> = Vec::new();
        let first = ResolvedModel {
            provider: main.provider.clone(),
            id: main.model.clone(),
        };
        for model in std::iter::once(first).chain(providers.backups(&main)) {
            let in_use = model.provider == now.provider && model.id == now.model;
            if !in_use && !others.contains(&model) {
                others.push(model);
            }
        }
        others
    }

    /// Put the session on `model`, or say why it could not go on with it.
    async fn switch_to_backup(
        &mut self,
        model: &ResolvedModel,
        failed: &Failure,
        cancel: &CancellationToken,
    ) -> std::result::Result<(), String> {
        let providers = self.settings.providers.clone();
        let providers = providers.ok_or("this session has no other providers")?;
        // The main model as the owner's own switch found it.
        let returning = self.is_main(model);
        let resolved = if returning {
            providers.resolve_with_redaction(&format!("{}/{}", model.provider, model.id))
        } else {
            providers.resolve_backup(model)
        }
        .map_err(|error| self.told(error))?;
        let (provider, choice, profile, _) = &resolved;
        self.check_backup(choice, profile)?;
        // Before anything is said of a switch: a key can be missing or locked away.
        match prepare_unless_cancelled(provider.as_ref(), cancel).await {
            Some(ready) => ready.map_err(|error| self.told(error))?,
            None => return Err("interrupted".to_owned()),
        }
        let effort = if returning {
            let key = (choice.provider.clone(), choice.model.clone());
            self.reasoning.remembered(&key).cloned()
        } else {
            self.effective_effort()
                .filter(|_| profile.knows_efforts())
                .cloned()
        };
        let effort = effort.filter(|effort| {
            profile.supports(effort) && provider.accepts_reasoning_effort(effort).is_ok()
        });
        if effort.is_none() {
            profile
                .check_default(&choice.provider, &choice.model)
                .map_err(|(problem, _)| problem)?;
        }
        let prepared = self.prepared_switch(resolved, effort, false);
        let cause = Cause::Backup(outage(&failed.error));
        let hooks = self.ask_switch_hooks(&prepared, Some(cancel)).await;
        let hooks = hooks.map_err(|error| self.told(error))?;
        self.close_failed(failed);
        let committed = self.commit_switch(prepared, &cause);
        committed.map_err(|error| self.told(error))?;
        self.tell_switch_hooks(hooks, Some(cancel)).await;
        Ok(())
    }

    /// Why a backup was passed over, as the owner may read it.
    fn told(&self, error: Error) -> String {
        match self.redaction.redact_error(error) {
            Error::Invalid(problem) | Error::Other(problem) => problem,
            other => other.to_string(),
        }
    }

    fn is_main(&self, model: &ResolvedModel) -> bool {
        self.main_model
            .as_ref()
            .is_some_and(|main| main.provider == model.provider && main.model == model.id)
    }

    /// Refuse a backup that could not do the work this session has for it.
    fn check_backup(
        &self,
        choice: &ModelChoice,
        profile: &ReasoningProfile,
    ) -> std::result::Result<(), String> {
        let messages = self.context_policy.view(&self.context_snapshot());
        let unread = messages.iter().find_map(|message| match message {
            Message::User { content, .. }
            | Message::Outside { content, .. }
            | Message::Tool { content, .. } => content
                .iter()
                .filter_map(attachment_of)
                .find(|(part, _)| !profile.accepts(*part)),
            _ => None,
        });
        if let Some((part, _)) = unread {
            return Err(format!(
                "it does not take {} input, which this conversation holds",
                part.as_str()
            ));
        }
        if let Some(why) = too_small(profile.context_window, self.conversation_tokens()) {
            return Err(why);
        }
        let model = ModelRef::new(&choice.provider, &choice.model);
        let session = &self.settings.session_id;
        if !self.place.tree.counts_cost(session, &model) {
            return Err(NO_PRICE.to_owned());
        }
        Ok(())
    }

    /// Close the request that failed, now that another model answers it.
    fn close_failed(&self, failed: &Failure) {
        if failed.sent.closed {
            return;
        }
        let error = self.redaction.redact_error(failed.error.clone());
        self.emitter.commit(CommittedPayload::ModelRetry {
            req_id: failed.sent.req_id.clone(),
            attempt: failed.sent.attempts,
            max_attempts: None,
            error_kind: error_kind(&error),
            status: error.status(),
            retry_in_ms: 0,
            message: Some(error.to_string()),
        });
    }
}

/// How a turn ends that is interrupted after `last` failed.
fn interrupted(last: &Failure) -> Round {
    Round::Interrupted(Reply {
        req_id: last.sent.req_id.clone(),
        ..Reply::default()
    })
}

/// The record of a switch for `cause`, from the model `from`.
pub(super) fn changed(choice: &ModelChoice, cause: &Cause, from: &ModelChoice) -> CommittedPayload {
    let (reason, from, error_kind) = match cause {
        Cause::Owner => (ModelChangeReason::Owner, None, None),
        Cause::Backup(kind) => (
            ModelChangeReason::Backup,
            Some(ModelRef::new(&from.provider, &from.model)),
            Some(kind.clone()),
        ),
    };
    CommittedPayload::ModelChanged {
        provider: choice.provider.clone(),
        model: choice.model.clone(),
        api: choice.api.clone(),
        reason,
        from,
        error_kind,
    }
}

/// What kind of failure `error` is, read from its status where the provider did not say.
fn outage(error: &Error) -> ErrorKind {
    let kind = error_kind(error);
    if kind.as_str() != ErrorKind::HTTP_STATUS {
        return kind;
    }
    ErrorKind::new(match error.status() {
        Some(429) => ErrorKind::RATE_LIMIT,
        Some(503 | 529) => ErrorKind::OVERLOADED,
        Some(408) => ErrorKind::TIMEOUT,
        Some(500..) => ErrorKind::SERVER,
        _ => ErrorKind::HTTP_STATUS,
    })
}
