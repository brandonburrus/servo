//! The menus beside the editor's prompt field, and the commands it offers after a `/`.

use serde_json::Value;
use servo_agent_sdk::protocol::connection::{ModelState, Set, SlashState};
use servo_agent_sdk::{ModelOffers, PermissionMode, RpcError};

use crate::acp::{Choice, ChoiceGroup, Choices, Command, ConfigOption, Hint};
use servo_agent_sdk::protocol::connection::INVALID_PARAMS;

const MODEL: &str = "model";
const EFFORT: &str = "effort";
const MODE: &str = "mode";

/// The model's own choice of effort, which has no name in Servo.
const DEFAULT: &str = "default";

/// What the menus of a session show.
#[derive(Default)]
pub(crate) struct Menus {
    pub(crate) model: Option<ModelState>,
    pub(crate) mode: Option<PermissionMode>,
    pub(crate) offers: Option<ModelOffers>,
}

impl Menus {
    pub(crate) fn options(&self) -> Vec<ConfigOption> {
        let mut options = Vec::new();
        if let Some(model) = &self.model {
            options.push(ConfigOption {
                how: "select",
                id: MODEL,
                name: "Model",
                description: "The model that answers from the next message on",
                category: "model",
                current_value: model.name.clone(),
                options: self.models(&model.name),
            });
            let levels = &model.reasoning.supported;
            if !levels.is_empty() {
                let plain = |value: &str| Choice {
                    value: value.to_owned(),
                    name: value.to_owned(),
                    description: None,
                };
                let current = model.reasoning.effort.as_deref().unwrap_or(DEFAULT);
                let mut choices = vec![Choice {
                    description: Some("What the model does by itself".to_owned()),
                    ..plain(DEFAULT)
                }];
                choices.extend(levels.iter().map(|level| plain(level)));
                if !choices.iter().any(|choice| choice.value == current) {
                    choices.push(plain(current));
                }
                options.push(ConfigOption {
                    how: "select",
                    id: EFFORT,
                    name: "Effort",
                    description: "How much the model thinks before it answers",
                    category: "thought_level",
                    current_value: current.to_owned(),
                    options: Choices::Plain(choices),
                });
            }
        }
        if let Some(mode) = self.mode {
            let modes = PermissionMode::MODES.into_iter();
            options.push(ConfigOption {
                how: "select",
                id: MODE,
                name: "Permissions",
                description: "What happens to a command that no permission entry decides",
                category: "mode",
                current_value: mode.as_str().to_owned(),
                options: Choices::Plain(
                    modes
                        .map(|mode| Choice {
                            value: mode.as_str().to_owned(),
                            name: mode.as_str().to_owned(),
                            description: Some(about(mode).to_owned()),
                        })
                        .collect(),
                ),
            });
        }
        options
    }

    /// The models that the session can use, under their providers. The one in use is always
    /// among them.
    fn models(&self, current: &str) -> Choices {
        let providers = self.offers.iter().flat_map(|offers| &offers.providers);
        let mut groups: Vec<ChoiceGroup> = providers
            .map(|provider| ChoiceGroup {
                group: provider.name.clone(),
                name: provider.called().to_owned(),
                options: provider
                    .models
                    .iter()
                    .map(|model| (format!("{}/{}", provider.name, model.id), model))
                    .filter(|(name, model)| {
                        name == current || (model.unusable.is_none() && !model.decides)
                    })
                    .map(|(value, model)| Choice {
                        name: model.called().to_owned(),
                        description: (model.called() != model.id).then(|| value.clone()),
                        value,
                    })
                    .collect(),
            })
            .filter(|group| !group.options.is_empty())
            .collect();
        let mut offered = groups.iter().flat_map(|group| &group.options);
        if !offered.any(|choice| choice.value == current) {
            let (provider, model) = current.split_once('/').unwrap_or(("", current));
            let choice = Choice {
                value: current.to_owned(),
                name: model.to_owned(),
                description: None,
            };
            match groups.iter_mut().find(|group| group.group == provider) {
                Some(group) => group.options.insert(0, choice),
                None => groups.insert(
                    0,
                    ChoiceGroup {
                        group: provider.to_owned(),
                        name: provider.to_owned(),
                        options: vec![choice],
                    },
                ),
            }
        }
        match groups.len() {
            1 => Choices::Plain(groups.remove(0).options),
            _ => Choices::Grouped(groups),
        }
    }

    /// What choosing `value` in the menu `id` sets.
    pub(crate) fn set(&self, id: &str, value: &Value) -> Result<Set, RpcError> {
        let value = value.as_str().unwrap_or_default();
        let known = self.options().into_iter().find(|option| option.id == id);
        let offered = known.is_some_and(|option| match &option.options {
            Choices::Plain(choices) => choices.iter().any(|choice| choice.value == value),
            Choices::Grouped(groups) => {
                let mut choices = groups.iter().flat_map(|group| &group.options);
                choices.any(|choice| choice.value == value)
            }
        });
        let set = match id {
            _ if !offered => None,
            MODEL => Some(Set::Model(value.to_owned())),
            EFFORT => Some(Set::Effort((value != DEFAULT).then(|| value.to_owned()))),
            MODE => PermissionMode::parse(value).map(Set::Mode),
            _ => None,
        };
        set.ok_or_else(|| {
            let problem = format!("the session has no {id} {value:?} to choose");
            RpcError::with_code(INVALID_PARAMS, problem)
        })
    }

    /// Take what was set for what is, until the session says so itself.
    pub(crate) fn was_set(&mut self, set: Set) {
        match (set, &mut self.model) {
            (Set::Model(name), Some(model)) => model.name = name,
            (Set::Effort(effort), Some(model)) => model.reasoning.effort = effort,
            (Set::Mode(mode), _) => self.mode = Some(mode),
            _ => {}
        }
    }
}

fn about(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::All => "It runs",
        PermissionMode::Auto => "A model reviews it, and asks you about what it flags",
        PermissionMode::Manual => "You are asked",
        _ => "",
    }
}

/// The commands that work without a screen of their own.
pub(crate) fn commands(known: &[SlashState]) -> Vec<Command> {
    let offered = known.iter().filter(|command| !command.opens);
    offered
        .map(|command| Command {
            name: command.doc.name.clone(),
            description: command.doc.summary.clone(),
            input: (!command.doc.usage.is_empty()).then(|| Hint {
                hint: command.doc.usage.clone(),
            }),
        })
        .collect()
}

/// The command that `text` runs, and what is given to it. It can be one that takes a screen.
pub(crate) fn command_in<'a>(
    text: &'a str,
    known: &'a [SlashState],
) -> Option<(&'a SlashState, &'a str)> {
    let typed = text.trim().strip_prefix('/')?;
    let (name, args) = typed.split_once(char::is_whitespace).unwrap_or((typed, ""));
    let command = known.iter().find(|command| {
        command.doc.name == name || command.doc.aliases.iter().any(|alias| alias == name)
    })?;
    Some((command, args.trim()))
}

#[cfg(test)]
mod tests;
