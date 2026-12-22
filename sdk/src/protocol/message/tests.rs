use super::*;

#[test]
fn assistant_tool_calls_round_trip() {
    let message = Message::Assistant {
        blocks: vec![
            AssistantBlock::text("checking"),
            AssistantBlock::tool_call(ToolCall::new(
                CallId::from("call_1"),
                "bash".to_owned(),
                r#"{"command":"ls"}"#.to_owned(),
            )),
        ],
    };
    let json = serde_json::to_value(&message).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "role": "assistant",
            "blocks": [
                { "type": "text", "text": "checking" },
                {
                    "type": "tool_call",
                    "call_id": "call_1",
                    "name": "bash",
                    "arguments_raw": "{\"command\":\"ls\"}"
                }
            ]
        })
    );
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), message);
}

/// A text-only assistant message carries just its text block.
#[test]
fn assistant_without_tool_calls_has_only_a_text_block() {
    let json = serde_json::to_value(Message::assistant("done")).unwrap();
    assert_eq!(
        json["blocks"],
        serde_json::json!([{ "type": "text", "text": "done" }])
    );
}

#[test]
fn user_message_wraps_text_in_content_parts() {
    let json = serde_json::to_value(Message::user("hi")).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "role": "user",
            "content": [{"type": "text", "text": "hi"}]
        })
    );
}

#[test]
fn developer_message_round_trips_as_its_own_role() {
    let message = Message::developer("a job settled");
    let json = serde_json::to_value(&message).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "role": "developer",
            "content": "a job settled"
        })
    );
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), message);
}

/// Params are the only open-ended field in a request, so their order must
/// come from the map itself rather than insertion order.
#[test]
fn request_params_serialize_sorted() {
    let mut params = Map::new();
    params.insert("temperature".to_owned(), Value::from(0.2));
    params.insert("effort".to_owned(), Value::from("high"));
    let request = ModelRequest {
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params,
        reasoning_effort: None,
        cache_markers: false,
        media: Media::default(),
    };
    let body = serde_json::to_string(&request).unwrap();
    let effort = body.find("effort").unwrap();
    let temperature = body.find("temperature").unwrap();
    assert!(effort < temperature, "{body}");
}

#[test]
fn finish_reason_is_an_open_string() {
    assert!(FinishReason::new(FinishReason::LENGTH).is_length());
    assert!(!FinishReason::new(FinishReason::TOOL_CALLS).is_length());
    assert!(!FinishReason::new(FinishReason::STOP).is_unenumerated());
    assert!(!FinishReason::new(FinishReason::LENGTH).is_unenumerated());
    assert!(!FinishReason::new(FinishReason::TOOL_CALLS).is_unenumerated());
    assert!(!FinishReason::new(FinishReason::ERROR).is_unenumerated());
    assert!(FinishReason::new("content_filter").is_unenumerated());
    assert!(FinishReason::new("something_new").is_unenumerated());
    assert_eq!(
        serde_json::to_value(FinishReason::new("content_filter")).unwrap(),
        serde_json::json!("content_filter")
    );
}

#[test]
fn deltas_round_trip() {
    let delta = ModelDelta::ToolCall {
        index: 0,
        id: Some(CallId::from("call_1")),
        name: Some("bash".to_owned()),
        arguments: None,
        opaque: None,
    };
    let json = serde_json::to_value(&delta).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "tool_call",
            "index": 0,
            "id": "call_1",
            "name": "bash"
        })
    );
    assert_eq!(serde_json::from_value::<ModelDelta>(json).unwrap(), delta);
}

#[test]
fn reasoning_delta_is_its_own_kind() {
    let delta = ModelDelta::Reasoning {
        text: "weighing it".to_owned(),
        opaque: None,
    };
    let json = serde_json::to_value(&delta).unwrap();
    assert_eq!(
        json,
        serde_json::json!({ "type": "reasoning", "text": "weighing it" })
    );
    assert_eq!(serde_json::from_value::<ModelDelta>(json).unwrap(), delta);
}

#[test]
fn reasoning_effort_trims_and_rejects_bad_tokens() {
    let effort = ReasoningEffort::parse("  high\t").unwrap();
    assert_eq!(effort.as_str(), "high");
    assert_eq!(effort.to_string(), "high");
    assert_eq!("low".parse::<ReasoningEffort>().unwrap().as_str(), "low");
    assert!(ReasoningEffort::parse("").is_err());
    assert!(ReasoningEffort::parse("   ").is_err());
    assert!(ReasoningEffort::parse("very high").is_err());
    assert!(ReasoningEffort::parse("high\n").unwrap().as_str() == "high");
    assert!(ReasoningEffort::parse("hi\u{0007}gh").is_err());
    let json = serde_json::to_value(&effort).unwrap();
    assert_eq!(json, serde_json::json!("high"));
    assert_eq!(
        serde_json::from_value::<ReasoningEffort>(json).unwrap(),
        effort
    );
    assert!(serde_json::from_value::<ReasoningEffort>(serde_json::json!("")).is_err());
}

/// A reply from before the field existed reads back with no write count, and
/// one that reports none serializes without the key, so every stored reply and
/// its blob hash are exactly what they were.
#[test]
fn usage_omits_unreported_cache_counts_and_keeps_a_reported_zero() {
    let silent = Usage {
        input_tokens: 7,
        output_tokens: 2,
        ..Usage::default()
    };
    let json = serde_json::to_value(silent).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"input_tokens": 7, "output_tokens": 2})
    );
    assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), silent);

    let zeroed = Usage {
        cached_tokens: Some(0),
        cache_write_tokens: Some(0),
        ..silent
    };
    let json = serde_json::to_value(zeroed).unwrap();
    assert_eq!(json["cached_tokens"], 0);
    assert_eq!(json["cache_write_tokens"], 0);
    assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), zeroed);
}

/// A request that asks for no markers serializes exactly as it did before the
/// field existed, and a record from before it reads as asking for none.
#[test]
fn cache_markers_are_absent_when_off_and_default_to_off() {
    let mut request = ModelRequest {
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: None,
        cache_markers: false,
        media: Media::default(),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert!(json.get("cache_markers").is_none(), "{json}");
    assert!(
        !serde_json::from_value::<ModelRequest>(json)
            .unwrap()
            .cache_markers
    );

    request.cache_markers = true;
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["cache_markers"], true);
    assert_eq!(
        serde_json::from_value::<ModelRequest>(json).unwrap(),
        request
    );
}

#[test]
fn request_effort_is_optional_and_round_trips() {
    let mut request = ModelRequest {
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
        cache_markers: false,
        media: Media::default(),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["reasoning_effort"], "high");
    assert_eq!(
        serde_json::from_value::<ModelRequest>(json).unwrap(),
        request
    );
    request.reasoning_effort = None;
    let json = serde_json::to_value(&request).unwrap();
    assert!(json.get("reasoning_effort").is_none());
}

/// A thought is recorded on the message it preceded, and a message without
/// one keeps the bytes it had.
#[test]
fn assistant_reasoning_round_trips_and_is_omitted_when_absent() {
    let thought = Message::Assistant {
        blocks: vec![
            AssistantBlock::reasoning("weighing it", None),
            AssistantBlock::text("done"),
        ],
    };
    let json = serde_json::to_value(&thought).unwrap();
    assert_eq!(json["blocks"][0]["type"], "reasoning");
    assert_eq!(json["blocks"][0]["text"], "weighing it");
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), thought);

    let plain = serde_json::to_value(Message::assistant("done")).unwrap();
    assert_eq!(plain["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(Message::assistant("done").reasoning(), None);
    assert_eq!(thought.reasoning().as_deref(), Some("weighing it"));
}

fn image(name: Option<&str>) -> ContentPart {
    ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new("sha256:abc"),
        name: name.map(str::to_owned),
    }
}

#[test]
fn an_image_part_round_trips_with_its_name() {
    let part = image(Some("shot.png"));
    let json = serde_json::to_value(&part).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "image",
            "media_type": "image/png",
            "blob": "sha256:abc",
            "name": "shot.png"
        })
    );
    assert_eq!(serde_json::from_value::<ContentPart>(json).unwrap(), part);
}

/// A log written before attachments shipped holds the image form with no
/// name, and it must keep reading and keep its bytes when written again.
#[test]
fn an_image_part_without_a_name_reads_and_writes_the_original_shape() {
    let legacy = serde_json::json!({
        "type": "image",
        "media_type": "image/png",
        "blob": "sha256:abc"
    });
    let part = serde_json::from_value::<ContentPart>(legacy.clone()).unwrap();
    assert_eq!(part, image(None));
    assert_eq!(serde_json::to_value(&part).unwrap(), legacy);
}

#[test]
fn a_document_part_round_trips_and_needs_its_name() {
    let part = ContentPart::Document {
        media_type: "application/pdf".to_owned(),
        blob: BlobRef::new("sha256:def"),
        name: "spec.pdf".to_owned(),
    };
    let json = serde_json::to_value(&part).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "document",
            "media_type": "application/pdf",
            "blob": "sha256:def",
            "name": "spec.pdf"
        })
    );
    assert_eq!(serde_json::from_value::<ContentPart>(json).unwrap(), part);

    let nameless = serde_json::json!({
        "type": "document",
        "media_type": "application/pdf",
        "blob": "sha256:def"
    });
    assert!(serde_json::from_value::<ContentPart>(nameless).is_err());
}

#[test]
fn message_text_skips_attachments() {
    let message = Message::User {
        content: vec![
            image(None),
            ContentPart::Document {
                media_type: "application/pdf".to_owned(),
                blob: BlobRef::new("sha256:def"),
                name: "spec.pdf".to_owned(),
            },
            ContentPart::Text {
                text: "look".to_owned(),
            },
        ],
    };
    assert_eq!(message.text(), "look");
}

/// The bytes ride beside the messages and never into the record a hook, the
/// log, or a stored request sees.
#[test]
fn request_media_is_never_serialized() {
    let mut media = Media::default();
    media.insert(BlobRef::new("sha256:abc"), vec![1u8, 2, 3]);
    let request = ModelRequest {
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: None,
        cache_markers: false,
        media,
    };
    let json = serde_json::to_value(&request).unwrap();
    assert!(json.get("media").is_none(), "{json}");
    let back = serde_json::from_value::<ModelRequest>(json).unwrap();
    assert!(back.media.is_empty());
}

#[test]
fn media_hands_back_what_it_holds_and_nothing_else() {
    let mut media = Media::default();
    assert!(media.is_empty());
    media.insert(BlobRef::new("sha256:abc"), vec![9u8, 8]);
    assert_eq!(media.len(), 1);
    assert_eq!(media.get(&BlobRef::new("sha256:abc")), Some(&[9u8, 8][..]));
    assert_eq!(media.get(&BlobRef::new("sha256:other")), None);
}

#[test]
fn media_debug_prints_sizes_not_bytes() {
    let mut media = Media::default();
    media.insert(BlobRef::new("sha256:abc"), vec![0xAAu8; 5]);
    let printed = format!("{media:?}");
    assert!(printed.contains("sha256:abc"), "{printed}");
    assert!(printed.contains('5'), "{printed}");
    assert!(!printed.contains("170"), "{printed}");
    assert!(
        !printed.contains("0xAA") && !printed.contains("AA"),
        "{printed}"
    );
}
