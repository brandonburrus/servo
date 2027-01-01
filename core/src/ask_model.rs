//! Yes or no questions of the harness that belong to no session.

use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    Decider as _, Decision, DecisionRequest, Error, Result, cost_of_reply,
};

use crate::config::{ResolvedModel, ReviewerModel};
use crate::decision::{Asking, Judges, Standby};
use crate::metering::{Meter, Used};
use crate::provider::ConfiguredProviders;

/// How long all tries of one request may take, those of the backups included.
const PATIENCE: Duration = Duration::from_secs(90);

/// Trillionths of a dollar in a millionth.
const UNITS_PER_MICRO: u128 = 1_000_000;

/// The owner's model for small decisions: the one of `model.decision`, or else the summarizer.
#[derive(Clone, Debug)]
pub struct SmallModel {
    providers: ConfiguredProviders,
    model: ReviewerModel,
}

/// What a [`SmallModel`] answered, and what that used.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Asked {
    pub decision: Decision,
    /// In millionths of a US dollar. What has no known price is left out.
    pub cost_micros: u64,
    pub tokens: u64,
}

impl SmallModel {
    /// The one that the config of `providers` names.
    #[must_use]
    pub fn new(providers: ConfiguredProviders) -> Self {
        let roles = &providers.config().model_roles;
        // Nobody chose the default model for this.
        let (model, chosen_by) = match roles.decision == roles.default {
            true => (&roles.summarizer, "model.summarizer"),
            false => (&roles.decision, "model.decision"),
        };
        let model = ReviewerModel {
            model: model.clone(),
            chosen_by: chosen_by.to_owned(),
            stands_in_for: None,
        };
        Self { providers, model }
    }

    /// `provider/model`.
    #[must_use]
    pub fn name(&self) -> String {
        named(&self.model.model)
    }

    /// Ask `request`. What it used is kept for the reports, also when no answer came.
    pub async fn ask(&self, request: DecisionRequest) -> Result<Asked> {
        let (providers, model) = (self.providers.clone(), self.model.clone());
        // This may read the secret store.
        let judge = tokio::task::spawn_blocking(move || providers.judge(&model, None)).await;
        let judge = judge.map_err(|error| Error::Other(format!("it was not ready: {error}")))??;
        let used = Arc::new(Used::default());
        let (judges, redaction) = (
            Judges::new(judge, self.standbys()),
            self.providers.redaction(),
        );
        let answered = {
            let meter = Meter::alone(used.clone());
            let asking = Asking {
                judges: &judges,
                redaction: &redaction,
                meter: &meter,
                keep: None,
            };
            tokio::time::timeout(PATIENCE, asking.decide(request)).await
        };
        // A report that misses a request is no reason to go without its answer.
        let _ = used.keep(self.providers.home().as_deref());
        let decision = answered.unwrap_or_else(|_| {
            let limit = PATIENCE.as_secs();
            Err(Error::Timeout(format!(
                "there was no answer within {limit} s"
            )))
        })?;
        let prices = self.providers.config().price_table();
        let (mut units, mut tokens) = (0_u128, 0_u64);
        for request in used.requests() {
            let usage = request.usage.unwrap_or_default();
            let price = prices.get(&request.provider, &request.model);
            units += cost_of_reply(usage, request.cache_ttl, price.as_ref()).unwrap_or_default();
            tokens = tokens.saturating_add(usage.input_tokens + usage.output_tokens);
        }
        Ok(Asked {
            decision,
            cost_micros: u64::try_from(units.div_ceil(UNITS_PER_MICRO)).unwrap_or(u64::MAX),
            tokens,
        })
    }

    fn standbys(&self) -> Vec<Standby> {
        let main = &self.model.model;
        let backups = &self.providers.config().backups;
        let backups = backups.of(&main.provider, &main.id).iter();
        backups
            .map(|backup| {
                let providers = self.providers.clone();
                let model = ReviewerModel {
                    model: backup.clone(),
                    chosen_by: self.model.chosen_by.clone(),
                    stands_in_for: None,
                };
                Standby {
                    name: named(backup),
                    judge: Arc::new(move || providers.judge(&model, None)),
                }
            })
            .collect()
    }
}

fn named(model: &ResolvedModel) -> String {
    format!("{}/{}", model.provider, model.id)
}

#[cfg(test)]
mod tests;
