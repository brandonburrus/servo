//! Per-model reasoning memory and the selector a surface reads it through.

use super::*;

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
    pub(super) fn from_events(events: &[servo_agent_sdk::Event]) -> Self {
        let mut memory = Self::new();
        let mut current: Option<ModelKey> = None;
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
                    provider, model, ..
                } => {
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
            });
            records.push(CommittedPayload::ReasoningChanged {
                reasoning_effort: settings.reasoning_effort.clone(),
            });
        }
        records
    }
}
