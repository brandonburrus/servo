//! Every text of a message that the model gets, redacted in one place.

use serde_json::Value;

use super::{MARKER, redact_tool_call_arguments, without_notices};
use crate::{
    AssistantBlock, ContentPart, Message, ModelRequest, ReasoningBlock, Redactor, TextBlock,
    ToolCall,
};

/// A redactor over the values that are known, for whole messages and requests. Each method
/// changes what it is given in place, and says whether it did.
#[derive(Clone, Copy)]
pub struct Scrub<'a> {
    redactor: &'a dyn Redactor,
    known: &'a [String],
}

impl std::fmt::Debug for Scrub<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scrub")
            .field("redactor", &self.redactor.id())
            .field("known", &self.known.len())
            .finish()
    }
}

impl<'a> Scrub<'a> {
    #[must_use]
    pub fn new(redactor: &'a dyn Redactor, known: &'a [String]) -> Self {
        Self { redactor, known }
    }

    /// Redact a plain string in place, returning whether anything matched.
    pub fn text(&self, text: &mut String) -> bool {
        if text.is_empty() {
            return false;
        }
        let redaction = self.redactor.redact(text, self.known);
        if redaction.count == 0 {
            return false;
        }
        *text = redaction.text;
        true
    }

    /// Redact the blocks of one kind of prose, each on its own and as the one
    /// string a reader sees.
    ///
    /// Neither pass covers the other: a provider that numbers its blocks can
    /// split a secret across two, and joining them can hide a match that a
    /// block shows alone. Each block keeps its own result when those results,
    /// run together, say what redacting the run says. A secret found only in
    /// the run leaves it, redacted, in the first block. When both passes found
    /// something and they disagree, no rewrite is known to be clean, so the run
    /// is withheld. Blocks keep their places and their provider data.
    pub fn run_together(&self, mut blocks: Vec<&mut String>) -> bool {
        if blocks.len() < 2 {
            return blocks.pop().is_some_and(|block| self.text(block));
        }
        let mut whole: String = blocks.iter().map(|block| block.as_str()).collect();
        let joined = self.matches(&mut whole);
        let mut each: Vec<String> = blocks.iter().map(|block| (**block).clone()).collect();
        let found: usize = each.iter_mut().map(|block| self.matches(block)).sum();
        if joined == 0 && found == 0 {
            return false;
        }
        let apart = each.concat();
        let agreed = joined == 0
            || (self.matches(&mut apart.clone()) == 0
                && without_notices(&apart) == without_notices(&whole));
        if !agreed {
            each = vec![String::new(); blocks.len()];
            each[0] = if found == 0 { whole } else { MARKER.to_owned() };
        }
        for (block, redacted) in blocks.into_iter().zip(each) {
            *block = redacted;
        }
        true
    }

    /// Redact a string in place, returning how many matches there were.
    fn matches(&self, text: &mut String) -> usize {
        if text.is_empty() {
            return 0;
        }
        let redaction = self.redactor.redact(text, self.known);
        if redaction.count > 0 {
            *text = redaction.text;
        }
        redaction.count
    }

    /// Redact a name in place. It stays one line, so nothing says how much was taken out.
    pub fn name(&self, name: &mut String) -> bool {
        let changed = self.text(name);
        if changed {
            *name = without_notices(name);
        }
        changed
    }

    /// Redact an optional string in place.
    pub fn optional(&self, text: &mut Option<String>) -> bool {
        text.as_mut().is_some_and(|text| self.text(text))
    }

    /// Redact a JSON arguments document without changing keys, key order,
    /// formatting, or non-string values when the redactor can name exactly what
    /// changed. Malformed arguments fall back to plain text redaction.
    pub fn arguments(&self, raw: &mut String) -> bool {
        if raw.is_empty() {
            return false;
        }
        if let Some(redacted) = redact_tool_call_arguments(self.redactor, raw, self.known)
            && redacted != *raw
        {
            *raw = redacted;
            return true;
        }
        false
    }

    /// Redact the strings inside structured reasoning entries in place.
    ///
    /// The entries are the endpoint's own JSON and are echoed back to it, so
    /// only strings that matched change, object keys included: numbers and the
    /// shape of every entry stay as they arrived.
    pub fn details(&self, details: &mut Option<Vec<Value>>) -> bool {
        details
            .iter_mut()
            .flatten()
            .fold(false, |changed, entry| self.json_strings(entry) | changed)
    }

    pub fn json_strings(&self, value: &mut Value) -> bool {
        match value {
            Value::String(text) => self.text(text),
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |changed, item| self.json_strings(item) | changed),
            Value::Object(fields) => {
                let mut changed = false;
                // Rebuilt, because a key cannot be rewritten in place.
                for (mut key, mut field) in std::mem::take(fields) {
                    changed |= self.text(&mut key);
                    changed |= self.json_strings(&mut field);
                    // Two secrets redact to one placeholder, and neither entry
                    // may replace the other.
                    while fields.contains_key(&key) {
                        key.push('_');
                    }
                    fields.insert(key, field);
                }
                changed
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
        }
    }

    /// Redact a tool call's name and JSON arguments in place.
    pub fn tool_call(&self, call: &mut ToolCall) -> bool {
        let name = self.text(&mut call.name);
        let arguments = self.arguments(&mut call.arguments_raw);
        name || arguments
    }

    /// Redact a transcript message in place, returning whether anything changed.
    pub fn message(&self, message: &mut Message) -> bool {
        match message {
            Message::User { content, name } => {
                let mut changed = self.optional(name);
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= self.text(text);
                    }
                }
                changed
            }
            Message::Outside { content, from } => {
                let mut changed = self.name(from);
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= self.text(text);
                    }
                }
                changed
            }
            Message::Assistant {
                blocks,
                reasoning_details,
                name,
                ..
            } => {
                let mut changed = self.optional(name);
                changed |= self.details(reasoning_details);
                let (mut thoughts, mut words) = (Vec::new(), Vec::new());
                for block in blocks {
                    match block {
                        AssistantBlock::Text(TextBlock { text, .. }) => words.push(text),
                        AssistantBlock::Reasoning(ReasoningBlock { text, .. }) => {
                            thoughts.push(text);
                        }
                        AssistantBlock::ToolCall(call) => changed |= self.tool_call(call),
                    }
                }
                changed |= self.run_together(thoughts);
                changed |= self.run_together(words);
                changed
            }
            Message::Developer { content } | Message::Report { content } => self.text(content),
            Message::Tool { content, .. } => {
                let mut changed = false;
                for part in content {
                    if let ContentPart::Text { text } = part {
                        changed |= self.text(text);
                    }
                }
                changed
            }
        }
    }

    /// Redact the model-visible request in place: the system prompt, every
    /// message, and every tool call's arguments.
    pub fn request(&self, request: &mut ModelRequest) -> bool {
        let mut changed = self.text(&mut request.system_prompt);
        for message in &mut request.messages {
            changed |= self.message(message);
        }
        changed
    }
}
