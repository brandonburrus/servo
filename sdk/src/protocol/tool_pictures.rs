//! Pictures in a tool's result, for an API whose results are only text.

use std::borrow::Cow;

use super::message::{ContentPart, Message, ModelRequest};

const LABEL: &str = "[Servo: this came with the output of your last commands, not from the user]";

impl ModelRequest {
    /// This request for an API that takes only text as a tool's result: what else a result
    /// holds is in a user message of its own, right after the results of that reply.
    #[must_use]
    pub fn with_pictures_after_results(&self) -> Cow<'_, Self> {
        let has_more = |message: &Message| matches!(message, Message::Tool { content, .. } if content.iter().any(is_no_text));
        if !self.messages.iter().any(has_more) {
            return Cow::Borrowed(self);
        }
        let mut request = self.clone();
        request.messages.clear();
        request.replay_thinking.clear();
        let mut after = Vec::new();
        for (index, message) in self.messages.iter().enumerate() {
            if !matches!(message, Message::Tool { .. }) {
                request.put_after_results(&mut after);
            }
            if self.replay_thinking.contains(&index) {
                request.replay_thinking.insert(request.messages.len());
            }
            let mut message = message.clone();
            if let Message::Tool { content, .. } = &mut message {
                after.extend(content.extract_if(.., |part| is_no_text(part)));
            }
            request.messages.push(message);
        }
        request.put_after_results(&mut after);
        Cow::Owned(request)
    }

    fn put_after_results(&mut self, after: &mut Vec<ContentPart>) {
        if after.is_empty() {
            return;
        }
        let mut content = std::mem::take(after);
        // Last, because a cache marker can only be on text.
        content.push(ContentPart::Text {
            text: LABEL.to_owned(),
        });
        self.messages.push(Message::User {
            content,
            name: None,
        });
    }
}

fn is_no_text(part: &ContentPart) -> bool {
    !matches!(part, ContentPart::Text { .. })
}

#[cfg(test)]
mod tests;
