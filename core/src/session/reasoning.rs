//! Per-model reasoning memory and the selector a surface reads it through.

use super::*;

/// What a resume does to the reasoning effort.
pub(super) struct ResumedEffort {
    /// The level the resumed session runs with.
    pub(super) retained: Option<ReasoningEffort>,
    /// The override `session.resumed` states again, when this run's differs from
    /// what the log says.
    pub(super) restated: Option<ReasoningEffort>,
    /// Whether `reasoning.changed` has to follow it.
    pub(super) changed: bool,
}

/// What a session remembers about reasoning effort across model switches.
pub(super) struct ReasoningMemory {
    /// The explicit reasoning effort remembered for each provider/model, set
    /// through `/effort` and restored when the session switches back to it.
    by_model: BTreeMap<ModelKey, ReasoningEffort>,
    /// The `api` of each model a level was chosen on before the first message,
    /// which the `model.changed` recording that choice has to name.
    api_by_model: BTreeMap<ModelKey, String>,
    /// The reasoning selector a surface installed, so a change is visible through
    /// the handle that surface drives.
    selector: Option<ReasoningSelector>,
}

impl ReasoningMemory {
    pub(super) fn new() -> Self {
        Self {
            by_model: BTreeMap::new(),
            api_by_model: BTreeMap::new(),
            selector: None,
        }
    }

    /// Rebuild the remembered levels from a session log.
    pub(super) fn from_events(events: &[servo_agent_plugin_sdk::Event]) -> Self {
        let mut memory = Self::new();
        let mut current: Option<ModelKey> = None;
        // Whether a level changes because a backup was switched to, which happens before
        // that model's first request. Nobody chose it.
        let mut carried = false;
        for event in events {
            match &event.payload {
                EventPayload::SessionCreated {
                    provider,
                    model,
                    reasoning_effort,
                    ..
                } => {
                    let key = (provider.clone(), model.clone());
                    if let Some(effort) = reasoning_effort {
                        memory.by_model.insert(key.clone(), effort.clone());
                    }
                    current = Some(key);
                }
                EventPayload::SessionResumed {
                    provider,
                    model,
                    reasoning_effort,
                    ..
                } => {
                    let (mut current_provider, mut current_model) =
                        current.clone().unwrap_or_default();
                    if let Some(provider) = provider {
                        current_provider.clone_from(provider);
                    }
                    if let Some(model) = model {
                        current_model.clone_from(model);
                    }
                    let key = (current_provider, current_model);
                    if let Some(effort) = reasoning_effort {
                        memory.by_model.insert(key.clone(), effort.clone());
                    }
                    current = Some(key);
                }
                EventPayload::ModelChanged {
                    provider,
                    model,
                    reason,
                    ..
                } => {
                    carried = !reason.is_owner();
                    current = Some((provider.clone(), model.clone()));
                }
                EventPayload::SessionReloaded {
                    reasoning_effort_cleared: true,
                    ..
                } => {
                    if let Some(key) = &current {
                        memory.by_model.remove(key);
                    }
                }
                EventPayload::ModelRequest { .. } | EventPayload::TurnFinished { .. } => {
                    carried = false;
                }
                EventPayload::ReasoningChanged { .. } if carried => {}
                EventPayload::ReasoningChanged { reasoning_effort } => {
                    if let Some(key) = current.clone() {
                        match reasoning_effort {
                            Some(effort) => {
                                memory.by_model.insert(key, effort.clone());
                            }
                            None => {
                                memory.by_model.remove(&key);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        memory
    }

    /// Settle the level a resumed session runs with, from the flag it was given,
    /// what the log remembers for its model, and what the log `recorded` last.
    pub(super) fn resume(
        &mut self,
        settings: &mut SessionSettings,
        recorded: Option<&ReasoningEffort>,
    ) -> ResumedEffort {
        let current_key = (settings.provider.clone(), settings.model.clone());
        let flag_effort = settings
            .reasoning_effort
            .clone()
            .filter(|effort| settings.reasoning.supports(effort));
        // The target's own memory, never the last recorded override: a process
        // that died between `model.changed` and `reasoning.changed` leaves the
        // previous model's level as the recorded one.
        let retained = flag_effort.clone().or_else(|| {
            self.remembered(&current_key)
                .cloned()
                .filter(|effort| settings.reasoning.supports(effort))
        });
        // A flag is recorded against the model it was given for, even when it
        // matches the level the log last recorded for another one.
        let restated = flag_effort
            .clone()
            .filter(|flag| recorded != Some(flag) || self.remembered(&current_key) != Some(flag));
        let withdrawn = retained.is_none() && self.contains(&current_key);
        let after_resume = restated.clone().or_else(|| recorded.cloned());
        settings.reasoning_effort = retained.clone();
        self.remember(current_key, settings.api.clone(), &retained);
        let changed = retained != after_resume || withdrawn;
        ResumedEffort {
            retained,
            restated,
            changed,
        }
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.by_model.is_empty()
    }

    #[cfg(test)]
    pub(super) fn into_map(self) -> BTreeMap<ModelKey, ReasoningEffort> {
        self.by_model
    }

    pub(super) fn insert(&mut self, key: ModelKey, api: String, effort: ReasoningEffort) {
        self.api_by_model.insert(key.clone(), api);
        self.by_model.insert(key, effort);
    }

    pub(super) fn remembered(&self, key: &ModelKey) -> Option<&ReasoningEffort> {
        self.by_model.get(key)
    }

    /// Every level that was chosen, by the `provider/model` it was chosen for.
    pub(super) fn by_name(&self) -> BTreeMap<String, ReasoningEffort> {
        self.by_model
            .iter()
            .map(|((provider, model), effort)| (format!("{provider}/{model}"), effort.clone()))
            .collect()
    }

    pub(super) fn contains(&self, key: &ModelKey) -> bool {
        self.by_model.contains_key(key)
    }

    pub(super) fn remove(&mut self, key: &ModelKey) {
        self.by_model.remove(key);
    }

    pub(super) fn remember(
        &mut self,
        key: ModelKey,
        api: String,
        effort: &Option<ReasoningEffort>,
    ) {
        match effort {
            Some(effort) => self.insert(key, api, effort.clone()),
            None => self.remove(&key),
        }
    }

    pub(super) fn selector(&self) -> Option<&ReasoningSelector> {
        self.selector.as_ref()
    }

    pub(super) fn set_selector(&mut self, selector: Option<ReasoningSelector>) {
        self.selector = selector;
    }

    /// The reasoning selector a session uses now, or a detached one.
    pub(super) fn shared_selector(&self, info: ReasoningInfo) -> ReasoningSelector {
        self.selector
            .clone()
            .unwrap_or_else(|| ReasoningSelector::new(info))
    }

    /// What the first commit writes about remembered levels on other models.
    pub(super) fn records(
        &self,
        settings: &SessionSettings,
        current: &ModelKey,
    ) -> Vec<CommittedPayload> {
        let mut records = Vec::new();
        for (key, effort) in &self.by_model {
            let Some(api) = self.api_by_model.get(key).filter(|_| *key != *current) else {
                continue;
            };
            records.push(CommittedPayload::ModelChanged {
                provider: key.0.clone(),
                model: key.1.clone(),
                api: api.clone(),
                reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
                from: None,
                error_kind: None,
            });
            records.push(CommittedPayload::ReasoningChanged {
                reasoning_effort: Some(effort.clone()),
            });
        }
        if !records.is_empty() {
            records.push(CommittedPayload::ModelChanged {
                provider: current.0.clone(),
                model: current.1.clone(),
                api: settings.api.clone(),
                reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
                from: None,
                error_kind: None,
            });
            records.push(CommittedPayload::ReasoningChanged {
                reasoning_effort: settings.reasoning_effort.clone(),
            });
        }
        records
    }
}
