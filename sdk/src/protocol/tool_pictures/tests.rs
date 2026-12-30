use std::collections::BTreeSet;

use super::*;
use crate::protocol::{BlobRef, CallId};

fn request(messages: Vec<Message>) -> ModelRequest {
    ModelRequest::new(
        String::new(),
        messages,
        Vec::new(),
        serde_json::Map::new(),
        None,
        false,
        crate::Media::default(),
    )
}

fn text(text: &str) -> ContentPart {
    ContentPart::Text {
        text: text.to_owned(),
    }
}

fn picture(name: &str) -> ContentPart {
    ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new(format!("sha256:{name}")),
        name: Some(name.to_owned()),
    }
}

fn result(call: &str, content: Vec<ContentPart>) -> Message {
    Message::tool(CallId::from(call), content, false)
}

fn reply() -> Message {
    Message::Assistant {
        blocks: Vec::new(),
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    }
}

#[test]
fn a_request_with_only_text_in_its_results_stays_as_it_is() {
    let request = request(vec![reply(), result("a", vec![text("done")])]);
    assert!(matches!(
        request.with_pictures_after_results(),
        Cow::Borrowed(_)
    ));
}

#[test]
fn pictures_follow_all_results_of_their_reply_and_thinking_stays_with_its_reply() {
    let request = ModelRequest {
        messages: vec![
            reply(),
            result("a", vec![text("one"), picture("1")]),
            result("b", vec![text("two"), picture("2")]),
            reply(),
            result("c", vec![text("three")]),
        ],
        replay_thinking: BTreeSet::from([0, 3]),
        ..request(Vec::new())
    };
    let moved = request.with_pictures_after_results();
    assert_eq!(
        moved.messages,
        [
            reply(),
            result("a", vec![text("one")]),
            result("b", vec![text("two")]),
            Message::User {
                content: vec![picture("1"), picture("2"), text(LABEL)],
                name: None,
            },
            reply(),
            result("c", vec![text("three")]),
        ]
    );
    assert_eq!(moved.replay_thinking, BTreeSet::from([0, 4]));
}
