//! The workflow that a run starts, in place of a task for a model.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{RunInput, RunItem, RunWorkflow};

/// What opens and closes the name of a field of the item in a value.
const OPENS: &str = "{{";
const CLOSES: &str = "}}";

/// The fields of an item, as a value names them.
const FIELDS: &str = "{{item.title}}, {{item.text}}, {{item.url}}, and {{item.id}}";

/// A workflow with its inputs, as the file has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Flow {
    pub(crate) name: String,
    pub(crate) inputs: Vec<(String, Vec<String>)>,
}

impl Flow {
    /// Read the settings `workflow` and `inputs` from `front`, for an automation that finds
    /// items when it `has_items`.
    pub(crate) fn read(
        front: &mut Map<String, Value>,
        has_items: bool,
    ) -> Result<Option<Self>, String> {
        let name = super::text_of(front, "workflow")?;
        let inputs = front.remove("inputs");
        let Some(name) = name else {
            return match inputs {
                Some(_) => Err("inputs is only for a workflow".to_owned()),
                None => Ok(None),
            };
        };
        let inputs = match inputs {
            None => Map::new(),
            Some(Value::Object(inputs)) => inputs,
            Some(_) => {
                return Err("inputs must be names with their values, as in \
                            `inputs: { url: \"{{item.url}}\" }`"
                    .to_owned());
            }
        };
        let mut read = Vec::new();
        for (name, value) in inputs {
            let values = match value {
                // One empty value is how a workflow is given an empty list.
                Value::Array(entries) if entries.is_empty() => Some(vec![String::new()]),
                Value::Array(entries) => entries
                    .iter()
                    .map(|entry| written(entry, true))
                    .collect::<Option<_>>(),
                other => written(&other, false).map(|value| vec![value]),
            }
            .ok_or_else(|| {
                format!(
                    "inputs: {name} must be a text, a number, true or false, or a list. Put \
                         quotes around a value that has {OPENS} in it"
                )
            })?;
            for value in &values {
                let (_, from_item) = filled(value, &|_| Some(String::new()))
                    .map_err(|why| format!("inputs: {name} {why}"))?;
                if from_item && !has_items {
                    return Err(format!(
                        "inputs: {name} is filled by what a check finds, and nothing under on \
                         looks for something"
                    ));
                }
            }
            read.push((name, values));
        }
        Ok(Some(Self { name, inputs: read }))
    }

    /// The workflow for a run that is for `item`.
    ///
    /// # Errors
    ///
    /// When the item does not have what an input is filled with.
    pub(crate) fn of(&self, item: Option<&RunItem>) -> Result<RunWorkflow, String> {
        let field = |name: &str| {
            let item = item?;
            let field = match name {
                "title" => Some(&item.title),
                "id" => Some(&item.id),
                "text" => item.text.as_ref(),
                "url" => item.url.as_ref(),
                _ => None,
            };
            field.cloned()
        };
        self.with(&field).map_err(|(name, why)| match item {
            Some(_) => format!("the input {name} {why}"),
            None => format!(
                "the input {name} is filled by what a check finds, and this run is for nothing \
                 that one found"
            ),
        })
    }

    /// The same before there is an item.
    pub(crate) fn outlook(&self) -> RunWorkflow {
        // Every field that it names is known since it was read.
        let field = |name: &str| Some(format!("{OPENS}item.{name}{CLOSES}"));
        let made = self.with(&field);
        made.unwrap_or_else(|_| RunWorkflow::new(self.name.as_str(), Vec::new()))
    }

    fn with(
        &self,
        field: &dyn Fn(&str) -> Option<String>,
    ) -> Result<RunWorkflow, (String, String)> {
        let mut inputs = Vec::new();
        for (name, values) in &self.inputs {
            let mut from_item = false;
            let mut full = Vec::new();
            for value in values {
                let (value, has) = filled(value, field).map_err(|why| (name.clone(), why))?;
                from_item |= has;
                full.push(value);
            }
            inputs.push(RunInput::new(name.as_str(), full).with_from_item(from_item));
        }
        Ok(RunWorkflow::new(self.name.as_str(), inputs))
    }

    /// The inputs as the file has them, in one line.
    pub(crate) fn given(&self) -> String {
        let each = self.inputs.iter();
        let each = each.map(|(name, values)| format!("{name} = {}", values.join(", ")));
        each.collect::<Vec<_>>().join("; ")
    }
}

/// A value as a workflow is given it. An entry of a list can have fields.
fn written(value: &Value, is_entry: bool) -> Option<String> {
    Some(match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(yes) => if *yes { "yes" } else { "no" }.to_owned(),
        Value::Object(_) if is_entry => value.to_string(),
        _ => return None,
    })
}

/// `value` with what `field` has for each one of the item that it names, and whether it names
/// any. An error goes on from the name of the input.
fn filled(value: &str, field: &dyn Fn(&str) -> Option<String>) -> Result<(String, bool), String> {
    let mut full = String::new();
    let mut rest = value;
    let mut has = false;
    while let Some((before, after)) = rest.split_once(OPENS) {
        let known = after.split_once(CLOSES).and_then(|(name, after)| {
            let name = name.trim().strip_prefix("item.")?;
            let is_one = ["title", "text", "url", "id"].contains(&name);
            is_one.then_some((name, after))
        });
        let Some((name, after)) = known else {
            return Err(format!("can only be filled with {FIELDS}"));
        };
        let found = field(name)
            .ok_or_else(|| format!("needs the {name} of what was found, which has none"))?;
        full.push_str(before);
        full.push_str(&found);
        (rest, has) = (after, true);
    }
    full.push_str(rest);
    Ok((full, has))
}
