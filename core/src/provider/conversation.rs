//! What the encoders of `messages`, `responses`, `generate_content`, and `interactions`
//! share in writing a conversation: the walk over its messages, the matching of each tool
//! result to its call, and the small rules that are the same on all of them.
//!
//! Their frozen versions write through it, so where the APIs differ is a parameter or
//! stays in the encoder, and the golden corpora hold every version to its bytes.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{AssistantBlock, ContentPart, Error, Message, ModelRequest, Result};

use super::run_together;

/// What opens a developer message where it is sent as user text. Without this line the
/// model would take it for the person's.
const DEVELOPER_PREFIX: &str =
    "The following message comes from Servo, the program running this session, not from the user.";

/// A developer message as the user text that stands in for it.
pub(super) fn developer_text(content: &str) -> String {
    format!("{DEVELOPER_PREFIX}\n\n{content}")
}

/// How an API writes a conversation, one kind of message at a time.
pub(super) trait Writer {
    /// A reply, which is the message at `index`.
    fn reply(&mut self, index: usize, blocks: &[AssistantBlock]);
    /// What a person said, or what came from outside.
    fn user(&mut self, content: &[ContentPart]) -> Result<()>;
    fn developer(&mut self, content: &str);
    /// What agents answered.
    fn report(&mut self, content: &str);
    fn result(&mut self, call_id: &str, content: &[ContentPart], is_error: bool) -> Result<()>;
}

/// Give `writer` each message of `req` in order.
pub(super) fn walk(req: &ModelRequest, writer: &mut impl Writer) -> Result<()> {
    for (index, message) in req.messages.iter().enumerate() {
        match message {
            Message::Assistant { blocks, .. } => writer.reply(index, blocks),
            // No API here has a field for who of several people spoke.
            Message::User { content, .. } => writer.user(content)?,
            // The lines Servo puts around the words are one text with them.
            Message::Outside { content, .. } => writer.user(&run_together(content))?,
            Message::Developer { content } => writer.developer(content),
            Message::Report { content } => writer.report(content),
            Message::Tool {
                tool_call_id,
                content,
                is_error,
                ..
            } => writer.result(tool_call_id.as_str(), content, *is_error)?,
            _ => {
                return Err(Error::Invalid(
                    "this kind of message is not supported by this encoder".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

/// How an API names a call.
#[derive(Clone, Copy)]
pub(super) struct IdRule {
    /// The ID a call is written under: the one it had, as the API takes it, with `suffix`
    /// on it, which is empty for the first call of that ID.
    pub(super) call: fn(id: &str, suffix: &str) -> String,
    /// The ID of a result that answers no call of the newest reply.
    pub(super) orphan: fn(id: &str) -> String,
}

/// The calls written so far, so that each has an ID of its own and each result finds
/// its call.
pub(super) struct Calls {
    rule: IdRule,
    /// Every call ID already written. An API refuses one it has seen or cannot tell which
    /// call a result answers, and other endpoints reuse theirs from reply to reply.
    used: BTreeSet<String>,
    /// The newest reply's calls as they were written, by the ID they had.
    open: BTreeMap<String, VecDeque<Answered>>,
}

/// The call a result answers, as it was written.
pub(super) struct Answered {
    pub(super) id: String,
    /// `None` for a result that answers no call of the newest reply.
    pub(super) name: Option<String>,
}

impl Calls {
    pub(super) fn new(rule: IdRule) -> Self {
        Self {
            rule,
            used: BTreeSet::new(),
            open: BTreeMap::new(),
        }
    }

    /// Start a reply. Results answer the calls of the newest one only.
    pub(super) fn new_reply(&mut self) {
        self.open.clear();
    }

    /// The ID to write the call `id` to the tool `name` under.
    pub(super) fn write(&mut self, id: &str, name: &str) -> String {
        let mut written = (self.rule.call)(id, "");
        let mut copy = 2;
        while !self.used.insert(written.clone()) {
            written = (self.rule.call)(id, &format!("_{copy}"));
            copy += 1;
        }
        self.open
            .entry(id.to_owned())
            .or_default()
            .push_back(Answered {
                id: written.clone(),
                name: Some(name.to_owned()),
            });
        written
    }

    /// The call that the next result with the ID `id` answers.
    pub(super) fn answer(&mut self, id: &str) -> Answered {
        self.open
            .get_mut(id)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Answered {
                id: (self.rule.orphan)(id),
                name: None,
            })
    }
}

/// Remove `key` and return its value, where `null` is the same as absent.
pub(super) fn take_set(map: &mut Map<String, Value>, key: &str) -> Option<Value> {
    map.remove(key).filter(|value| !value.is_null())
}

/// Take the object at `key`, which the endpoint's `extra_body` may have set, empty when
/// there is none.
pub(super) fn take_object(map: &mut Map<String, Value>, key: &str) -> Result<Map<String, Value>> {
    match take_set(map, key) {
        Some(Value::Object(object)) => Ok(object),
        None => Ok(Map::new()),
        Some(_) => Err(Error::Invalid(format!(
            "{key} must be an object; fix it in the endpoint's extra_body"
        ))),
    }
}

/// `text` in the characters an API allows in a name or an ID, cut to `max`, and `_` when
/// that leaves nothing.
pub(super) fn wire_name(text: &str, max: usize) -> String {
    let name: String = text
        .chars()
        .take(max)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        "_".to_owned()
    } else {
        name
    }
}

/// A call's arguments as the object an API requires. What the model wrote may be no such
/// thing, and refusing it here would end the session at that call.
pub(super) fn object_arguments(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str(raw) {
        Ok(Value::Object(arguments)) => Value::Object(arguments),
        _ => json!({ "invalid_arguments": raw }),
    }
}

#[cfg(test)]
mod tests;
