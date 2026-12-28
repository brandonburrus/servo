use serde_json::{Value, json};

use super::*;

fn of(parts: Value) -> Message {
    message(serde_json::from_value(parts).expect("they are parts of a message"))
}

#[test]
fn text_alone_can_be_a_command() {
    let message = of(json!([{"type": "text", "text": "/help "}, {"type": "text", "text": "me"}]));
    assert!(message.is_plain);
    assert_eq!(message.text, "/help me");
    assert_eq!(message.typed, None);
}

#[test]
fn a_link_is_the_path_that_it_names() {
    let link = |uri: &str| {
        of(json!([
            {"type": "text", "text": "Look at "},
            {"type": "resource_link", "name": "a", "uri": uri},
        ]))
    };
    let message = link("file:///tmp/a%20b.rs#L3:9");
    assert_eq!(message.text, "Look at /tmp/a b.rs#L3:9");
    assert_eq!(message.typed.as_deref(), Some("Look at "));
    assert!(!message.is_plain);
    assert_eq!(link("file://localhost/a%2").text, "Look at /a%2");
    assert_eq!(link("file:///a%ff").text, "Look at /a%ff");
    assert_eq!(link("file:///a#").text, "Look at /a");
    assert_eq!(
        link("https://example.com/x").text,
        "Look at https://example.com/x"
    );
}

#[test]
fn the_text_of_a_file_comes_after_what_was_written() {
    let message = of(json!([
        {"type": "text", "text": "Explain "},
        {"type": "resource", "resource": {"uri": "file:///a.rs", "text": "fn a() {}\n"}},
        {"type": "text", "text": " please"},
    ]));
    let wanted = "Explain /a.rs please\n\n/a.rs:\n```\nfn a() {}\n```";
    assert_eq!(message.text, wanted);
    assert_eq!(message.typed.as_deref(), Some("Explain  please"));
}

#[test]
fn images_have_names_and_the_rest_is_left_out() {
    let message = of(json!([
        {"type": "image", "data": "AAAA", "mimeType": "image/png"},
        {"type": "image", "data": "BBBB", "mimeType": "image/jpeg", "uri": "file:///x/cat.jpg"},
        {"type": "image", "data": "CCCC", "mimeType": "image/webp", "uri": "zed://pasted"},
        {"type": "audio", "data": "DDDD", "mimeType": "audio/wav"},
        {"type": "resource", "resource": {"uri": "file:///a.bin", "blob": "EEEE"}},
    ]));
    let names: Vec<&str> = message.images.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(names, ["image-1.png", "cat.jpg", "image-3.webp"]);
    assert_eq!(message.images[1].data_b64, "BBBB");
    assert_eq!(message.left_out.len(), 2, "{:?}", message.left_out);
    assert_eq!(message.left_out[1], "/a.bin is not text");
    assert_eq!(message.text, "");
}
