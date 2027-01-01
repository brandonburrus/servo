//! The reviewer of the permission mode `auto`: which model it is, and what it is told.
//!
//! The questions and what their answers come to are a plugin's
//! ([`servo_agent_plugin_sdk::Reviewer`]). Whether a line is reviewed, and what happens to one
//! that is flagged, is the session's (`core/src/session/review.rs`). The contract is
//! `spec/tech/auto-permissions.md`.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{
    Contributions, Error, OwnerRefusal, PolicyEntry, RegisteredUndoCheck, Result, ReviewContext,
    Reviewer, ReviewerReport, Said, SessionId, Speaker,
};

use crate::backup::NO_PRICE;
use crate::config::{AutoConfig, Cutoff, ResolvedModel, ReviewPolicy, ReviewerModel};
use crate::decision::{Judges, Standby};
use crate::permissions::{Flag, Who};
use crate::provider::ConfiguredProviders;

pub(crate) mod seen;

/// What chose the reviewer of a run that a command of another session started.
const INHERITED: &str = "the session that started this run";

/// Where a session gets its reviewer when its mode becomes `auto`.
#[derive(Clone)]
pub struct ReviewSource {
    providers: ConfiguredProviders,
    reviewer: Option<Arc<dyn Reviewer>>,
    /// Who can say that a change could be taken back.
    undo_checks: Arc<[RegisteredUndoCheck]>,
    /// A limit on cost is set, so what a review costs has to be known.
    limits_cost: bool,
}

impl fmt::Debug for ReviewSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReviewSource")
            .field("providers", &self.providers)
            .field("reviewer", &self.reviewer.is_some())
            .finish()
    }
}

/// A reviewer that can be asked.
pub(crate) struct Reviewing {
    pub(crate) judges: Judges,
    pub(crate) reviewer: Arc<dyn Reviewer>,
    pub(crate) undo_checks: Arc<[RegisteredUndoCheck]>,
    /// The setting that chose the model.
    pub(crate) chosen_by: String,
    pub(crate) auto: AutoConfig,
}

impl fmt::Debug for Reviewing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reviewing")
            .field("judges", &self.judges)
            .field("chosen_by", &self.chosen_by)
            .finish_non_exhaustive()
    }
}

impl ReviewSource {
    /// The model that `providers`' config chooses, asked by the reviewer that
    /// `contributions` hold.
    #[must_use]
    pub fn new(
        providers: ConfiguredProviders,
        contributions: &Contributions,
        limits_cost: bool,
    ) -> Self {
        let reviewer = contributions.reviewers().first();
        Self {
            providers,
            reviewer: reviewer.map(|reviewer| reviewer.item_arc()),
            undo_checks: contributions.undo_checks().into(),
            limits_cost,
        }
    }

    /// The model that would review, as `provider/model`, or what keeps it from that, such as
    /// a key that is missing. It may read the secret store.
    pub fn check(&self) -> Result<String> {
        let judge = self.start(None)?.judges.in_use();
        Ok(format!("{}/{}", judge.choice.provider, judge.choice.model))
    }

    /// Get the reviewer ready, its key included, or say what is missing. It may read
    /// the secret store.
    pub(crate) fn start(&self, parent: Option<&InheritedReview>) -> Result<Reviewing> {
        let Some(reviewer) = self.reviewer.clone() else {
            return Err(Error::Invalid(
                "the permission mode auto needs a reviewer, and no enabled plugin has one; \
                 enable the reviewer plugin"
                    .to_owned(),
            ));
        };
        let config = self.providers.config();
        let auto = self.policy(parent);
        let (model, cutoff) = match parent {
            Some(parent) => (parent.reviewer(), parent.flag_above.and_then(Cutoff::new)),
            None => (
                config.reviewer.clone().ok_or_else(|| {
                    Error::Invalid(
                        "only a project file names a model, which may not review commands; set \
                         model.permissions in ~/.servo/config.json"
                            .to_owned(),
                    )
                })?,
                None,
            ),
        };
        let model = self.affordable(model);
        let role = &model.chosen_by;
        let named = format!("{}/{}", model.model.provider, model.model.id);
        if !self.counts_cost(&model.model) {
            return Err(Error::Invalid(format!(
                "a cost limit is set, and {named}, which {role} chose to review commands, has no \
                 known price; set providers.{}.models.\"{}\".pricing, or remove the limit",
                model.model.provider, model.model.id
            )));
        }
        let judge = self.providers.judge(&model, cutoff).map_err(|error| {
            Error::Invalid(format!(
                "{named}, which {role} chose to review commands, cannot be used: {}",
                match error {
                    Error::Invalid(problem) => problem,
                    other => other.to_string(),
                }
            ))
        })?;
        Ok(Reviewing {
            judges: Judges::new(judge, self.standbys(&model))
                .on_a_guess(model.stands_in_for.is_some()),
            reviewer,
            undo_checks: Arc::clone(&self.undo_checks),
            chosen_by: model.chosen_by,
            auto,
        })
    }

    /// Whether the reviewer needs only the stored key that the session's own model needs
    /// too, which is read with the first message and says there when it is missing.
    pub(crate) fn shares_a_stored_key(&self) -> bool {
        let config = self.providers.config();
        let Some(reviewer) = config.reviewer.clone() else {
            return false;
        };
        let reviewer = self.affordable(reviewer);
        self.reviewer.is_some()
            && self.counts_cost(&reviewer.model)
            && reviewer.model.provider == config.model.provider
            && self.providers.key_is_stored(&reviewer)
    }

    /// `reviewer`, or the model that Servo's choice stands in for when a cost limit is set
    /// and only that one has a price.
    fn affordable(&self, reviewer: ReviewerModel) -> ReviewerModel {
        match reviewer.stands_in_for {
            Some(main) if !self.counts_cost(&reviewer.model) => ReviewerModel {
                model: main,
                chosen_by: reviewer.chosen_by,
                stands_in_for: None,
            },
            _ => reviewer,
        }
    }

    /// The backups of `model`, each made ready when it is needed. After those of a model
    /// that Servo chose come the one it stands in for, and the backups of that.
    fn standbys(&self, model: &ReviewerModel) -> Vec<Standby> {
        let config = self.providers.config();
        let backups_of = |model: &ResolvedModel| config.backups.of(&model.provider, &model.id);
        let main = model.stands_in_for.iter();
        let main = main.flat_map(|main| std::iter::once(main).chain(backups_of(main)));
        backups_of(&model.model)
            .iter()
            .chain(main)
            .map(|backup| {
                let source = self.clone();
                let named = format!("{}/{}", backup.provider, backup.id);
                let backup = ReviewerModel {
                    model: backup.clone(),
                    chosen_by: model.chosen_by.clone(),
                    stands_in_for: None,
                };
                Standby {
                    name: named,
                    judge: Arc::new(move || {
                        if !source.counts_cost(&backup.model) {
                            return Err(Error::Invalid(NO_PRICE.to_owned()));
                        }
                        source.providers.judge(&backup, None)
                    }),
                }
            })
            .collect()
    }

    /// Whether what `model` costs can be counted, or need not be.
    fn counts_cost(&self, model: &ResolvedModel) -> bool {
        let prices = self.providers.config().price_table();
        !self.limits_cost || prices.get(&model.provider, &model.id).is_some()
    }

    /// The reviewer as the owner is shown it, found without asking for a key.
    pub(crate) fn describe(&self, parent: Option<&InheritedReview>) -> Option<ReviewerReport> {
        let config = self.providers.config();
        let mut report = ReviewerReport::default();
        let reviewer = match parent {
            Some(parent) => parent.reviewer(),
            None => config.reviewer.clone()?,
        };
        let ReviewerModel {
            model, chosen_by, ..
        } = self.affordable(reviewer);
        report.model = format!("{}/{}", model.provider, model.id);
        report.chosen_by = chosen_by;
        if self.reviewer.is_none() {
            report.problem = Some("no enabled plugin has a reviewer".to_owned());
        }
        if self.providers.decides(&model) {
            let (cutoff, set) = config.flag_above(&model);
            let handed = parent.and_then(|parent| parent.flag_above);
            report.flag_above = Some(handed.unwrap_or(cutoff.get()).to_string());
            report.flag_above_set = set || handed.is_some();
        }
        let auto = self.policy(parent);
        report.context = auto.context;
        let shown = |entries: Vec<ReviewPolicy>| {
            entries
                .into_iter()
                .map(|entry| PolicyEntry::new(entry.text, entry.source))
                .collect()
        };
        report.allow = shown(auto.allow);
        report.flag = shown(auto.flag);
        Some(report)
    }

    /// What the reviews go by: the policy of the session above, with what this
    /// project adds.
    fn policy(&self, parent: Option<&InheritedReview>) -> AutoConfig {
        let own = self.providers.config().permissions.auto.clone();
        let Some(parent) = parent else { return own };
        let mut auto = parent.auto();
        for entry in own.flag.into_iter().filter(|entry| entry.from_project) {
            if !auto.flag.iter().any(|known| known.text == entry.text) {
                auto.flag.push(entry);
            }
        }
        auto
    }

    /// What a nested run is told about the reviewer, without getting it ready.
    pub(crate) fn hand_on(&self, parent: Option<&InheritedReview>) -> Option<InheritedReview> {
        if let Some(parent) = parent {
            return Some(parent.clone());
        }
        let config = self.providers.config();
        let reviewer = self.affordable(config.reviewer.clone()?);
        let model = &reviewer.model;
        let (cutoff, set) = config.flag_above(model);
        let entries = |entries: &[ReviewPolicy]| entries.iter().map(InheritedPolicy::of).collect();
        Some(InheritedReview {
            provider: model.provider.clone(),
            model: model.id.clone(),
            stands_in_for: reviewer.stands_in_for.as_ref().map(|main| main.id.clone()),
            flag_above: set.then(|| cutoff.get()),
            context: config.permissions.auto.context,
            allow: entries(&config.permissions.auto.allow),
            flag: entries(&config.permissions.auto.flag),
            said: Vec::new(),
            flags: Vec::new(),
            refused: Vec::new(),
        })
    }
}

/// How the calling session of a nested run reviews commands, and what its reviews go
/// by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct InheritedReview {
    provider: String,
    model: String,
    /// The model of the same provider that Servo chose `model` in the place of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stands_in_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flag_above: Option<f64>,
    context: ReviewContext,
    #[serde(default)]
    allow: Vec<InheritedPolicy>,
    #[serde(default)]
    flag: Vec<InheritedPolicy>,
    #[serde(default)]
    said: Vec<InheritedSaid>,
    #[serde(default)]
    flags: Vec<InheritedFlag>,
    #[serde(default)]
    refused: Vec<InheritedRefusal>,
}

/// The cutoff in it is never NaN.
impl Eq for InheritedReview {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct InheritedPolicy {
    text: String,
    source: Option<String>,
    from_project: bool,
}

impl InheritedPolicy {
    fn of(entry: &ReviewPolicy) -> Self {
        Self {
            text: entry.text.clone(),
            source: entry.source.clone(),
            from_project: entry.from_project,
        }
    }

    fn read(&self) -> ReviewPolicy {
        ReviewPolicy {
            text: self.text.clone(),
            source: self.source.clone(),
            from_project: self.from_project,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct InheritedSaid {
    /// The owner said it, and otherwise a model did.
    by_owner: bool,
    /// They did it with a button or command, and the words are Servo's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_action: bool,
    text: String,
    question: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct InheritedFlag {
    line: String,
    kinds: Vec<String>,
    reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct InheritedRefusal {
    line: String,
    reason: Option<String>,
}

impl InheritedReview {
    fn reviewer(&self) -> ReviewerModel {
        let of_provider = |id: &String| ResolvedModel {
            provider: self.provider.clone(),
            id: id.clone(),
        };
        ReviewerModel {
            model: of_provider(&self.model),
            chosen_by: INHERITED.to_owned(),
            stands_in_for: self.stands_in_for.as_ref().map(of_provider),
        }
    }

    fn auto(&self) -> AutoConfig {
        AutoConfig {
            context: self.context,
            allow: self.allow.iter().map(InheritedPolicy::read).collect(),
            flag: self.flag.iter().map(InheritedPolicy::read).collect(),
        }
    }

    /// The same, with what the calling session heard and flagged.
    pub(crate) fn with_history(
        mut self,
        said: &[Said],
        flags: &[Flag],
        refused: &[OwnerRefusal],
    ) -> Self {
        self.said = said
            .iter()
            .map(|said| InheritedSaid {
                by_owner: said.by != Speaker::Model,
                by_action: said.by == Speaker::OwnerAction,
                text: said.text.clone(),
                question: said.question.clone(),
            })
            .collect();
        self.flags = flags
            .iter()
            .map(|flag| InheritedFlag {
                line: flag.line.clone(),
                kinds: flag.kinds.clone(),
                reason: flag.reason.clone(),
            })
            .collect();
        self.refused = refused
            .iter()
            .map(|refused| InheritedRefusal {
                line: refused.line.clone(),
                reason: refused.reason.clone(),
            })
            .collect();
        self
    }

    pub(crate) fn said(&self) -> Vec<Said> {
        self.said
            .iter()
            .map(|said| match (&said.question, said.by_owner) {
                (Some(question), true) => Said::answer(question, &said.text),
                (_, true) if said.by_action => Said::new(Speaker::OwnerAction, &said.text),
                (_, true) => Said::new(Speaker::Owner, &said.text),
                (_, false) => Said::new(Speaker::Model, &said.text),
            })
            .collect()
    }

    pub(crate) fn flags(&self) -> Vec<Flag> {
        self.flags
            .iter()
            .map(|flag| Flag {
                who: Who {
                    session: SessionId::from("the session above"),
                    reply: None,
                },
                line: flag.line.clone(),
                kinds: flag.kinds.clone(),
                reason: flag.reason.clone(),
            })
            .collect()
    }

    pub(crate) fn refused(&self) -> Vec<OwnerRefusal> {
        self.refused
            .iter()
            .map(|refused| OwnerRefusal::new(&refused.line, refused.reason.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests;
