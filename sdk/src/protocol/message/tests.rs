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
        name: None,
        reasoning_details: None,
        reasoning_field: None,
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
        cache_ttl: None,
        shared_prompt: None,
        cache_key: None,
        max_output_tokens: None,
        replay_thinking: std::collections::BTreeSet::new(),
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params,
        reasoning_effort: None,
        cache_markers: false,
        media: Media::default(),
        dialect: Default::default(),
    };
    let body = serde_json::to_string(&request).unwrap();
    let effort = body.find("effort").unwrap();
    let temperature = body.find("temperature").unwrap();
    assert!(effort < temperature, "{body}");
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
    let delta = ModelDelta::Reasoning(ReasoningDelta::new("weighing it"));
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
        cache_ttl: None,
        shared_prompt: None,
        cache_key: None,
        max_output_tokens: None,
        replay_thinking: std::collections::BTreeSet::new(),
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: None,
        cache_markers: false,
        media: Media::default(),
        dialect: Default::default(),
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
        cache_ttl: None,
        shared_prompt: None,
        cache_key: None,
        max_output_tokens: None,
        replay_thinking: std::collections::BTreeSet::new(),
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
        cache_markers: false,
        media: Media::default(),
        dialect: Default::default(),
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
        name: None,
        reasoning_details: None,
        reasoning_field: None,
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
        name: None,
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
        cache_ttl: None,
        shared_prompt: None,
        cache_key: None,
        max_output_tokens: None,
        replay_thinking: std::collections::BTreeSet::new(),
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: None,
        cache_markers: false,
        media,
        dialect: Default::default(),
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

#[test]
fn usage_reasoning_tokens_are_omitted_unless_reported_and_a_zero_survives() {
    let silent = Usage {
        input_tokens: 7,
        output_tokens: 20,
        ..Usage::default()
    };
    let json = serde_json::to_value(silent).unwrap();
    assert!(json.get("reasoning_tokens").is_none(), "{json}");
    assert_eq!(
        serde_json::from_value::<Usage>(json)
            .unwrap()
            .reasoning_tokens,
        None
    );

    let reported = Usage {
        reasoning_tokens: Some(12),
        ..silent
    };
    let json = serde_json::to_value(reported).unwrap();
    assert_eq!(json["reasoning_tokens"], 12);
    assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), reported);

    let zeroed = Usage {
        reasoning_tokens: Some(0),
        ..silent
    };
    let json = serde_json::to_value(zeroed).unwrap();
    assert_eq!(json["reasoning_tokens"], 0);
    assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), zeroed);
}

#[test]
fn finish_reason_is_an_open_string() {
    assert!(FinishReason::new(FinishReason::LENGTH).is_length());
    assert!(!FinishReason::new(FinishReason::TOOL_CALLS).is_length());
    assert_eq!(
        serde_json::to_value(FinishReason::new("content_filter")).unwrap(),
        serde_json::json!("content_filter")
    );
}

#[test]
fn a_refusal_is_a_finish_reason_of_its_own() {
    assert!(FinishReason::new(FinishReason::REFUSAL).is_refusal());
    assert_eq!(FinishReason::REFUSAL, "refusal");
    assert!(!FinishReason::new(FinishReason::STOP).is_refusal());
    assert!(!FinishReason::new(FinishReason::LENGTH).is_refusal());
    assert!(!FinishReason::new("Refusal").is_refusal());
}

#[test]
fn a_user_name_round_trips_and_is_omitted_when_absent() {
    let named = Message::User {
        content: vec![ContentPart::Text {
            text: "hi".to_owned(),
        }],
        name: Some("ada".to_owned()),
    };
    let json = serde_json::to_value(&named).unwrap();
    assert_eq!(json["name"], "ada");
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), named);
    assert_eq!(named.name(), Some("ada"));

    let plain = serde_json::to_value(Message::user("hi")).unwrap();
    assert!(plain.get("name").is_none(), "{plain}");
    assert_eq!(Message::user("hi").name(), None);
}

#[test]
fn a_blank_name_reads_as_absent_and_a_tool_message_has_none() {
    let blank = Message::User {
        content: Vec::new(),
        name: Some("  \t".to_owned()),
    };
    assert_eq!(blank.name(), None);
    let blank = Message::Assistant {
        blocks: Vec::new(),
        reasoning_details: None,
        name: Some(String::new()),
        reasoning_field: None,
    };
    assert_eq!(blank.name(), None);
    let tool = Message::tool_text(CallId::from("call_1"), "ok");
    assert_eq!(tool.name(), None);
}

#[test]
fn assistant_name_and_reasoning_details_round_trip_and_are_omitted_when_absent() {
    let details = vec![serde_json::json!({"type": "reasoning.text", "text": "a", "index": 0})];
    let message = Message::Assistant {
        blocks: vec![
            AssistantBlock::reasoning("a", None),
            AssistantBlock::text("done"),
        ],
        reasoning_details: Some(details.clone()),
        name: Some("helper".to_owned()),
        reasoning_field: None,
    };
    let json = serde_json::to_value(&message).unwrap();
    assert_eq!(json["name"], "helper");
    assert_eq!(json["reasoning_details"], serde_json::json!(details));
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), message);
    assert_eq!(message.reasoning_details(), Some(&details[..]));

    let plain = serde_json::to_value(Message::assistant("done")).unwrap();
    assert!(plain.get("name").is_none(), "{plain}");
    assert!(plain.get("reasoning_details").is_none(), "{plain}");
    assert_eq!(Message::assistant("done").reasoning_details(), None);
    assert_eq!(Message::user("hi").reasoning_details(), None);
}

#[test]
fn an_audio_part_round_trips_needs_its_name_and_adds_no_text() {
    let part = ContentPart::Audio {
        media_type: "audio/wav".to_owned(),
        blob: BlobRef::new("sha256:aud"),
        name: "memo.wav".to_owned(),
    };
    let json = serde_json::to_value(&part).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "audio",
            "media_type": "audio/wav",
            "blob": "sha256:aud",
            "name": "memo.wav"
        })
    );
    assert_eq!(serde_json::from_value::<ContentPart>(json).unwrap(), part);

    let nameless = serde_json::json!({
        "type": "audio",
        "media_type": "audio/wav",
        "blob": "sha256:aud"
    });
    assert!(serde_json::from_value::<ContentPart>(nameless).is_err());

    let message = Message::User {
        content: vec![part],
        name: None,
    };
    assert_eq!(message.text(), "");
}

#[test]
fn served_by_omits_what_the_endpoint_did_not_say() {
    let served = ServedBy {
        model: Some("gpt-5-2025-08-07".to_owned()),
        system_fingerprint: None,
        service_tier: Some("default".to_owned()),
        routed: None,
    };
    let json = serde_json::to_value(&served).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"model": "gpt-5-2025-08-07", "service_tier": "default"})
    );
    assert_eq!(serde_json::from_value::<ServedBy>(json).unwrap(), served);
    assert_eq!(
        serde_json::to_value(ServedBy::default()).unwrap(),
        serde_json::json!({})
    );
}

#[test]
fn served_by_says_what_a_router_chose() {
    let routed = Routed::new("Fusion", vec!["small".to_owned(), "large".to_owned()]);
    let served = ServedBy::default().with_routed(Some(routed));
    let json = serde_json::to_value(&served).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"routed": {"router": "Fusion", "models": ["small", "large"]}})
    );
    assert_eq!(serde_json::from_value::<ServedBy>(json).unwrap(), served);
}

#[test]
fn a_served_delta_is_its_own_kind() {
    let delta = ModelDelta::Served(ServedBy {
        model: Some("m".to_owned()),
        system_fingerprint: Some("fp_1".to_owned()),
        service_tier: None,
        routed: None,
    });
    let json = serde_json::to_value(&delta).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "served", "model": "m", "system_fingerprint": "fp_1"})
    );
    assert_eq!(serde_json::from_value::<ModelDelta>(json).unwrap(), delta);
}

#[test]
fn a_reasoning_delta_keeps_its_details_only_when_it_has_them() {
    let details = vec![serde_json::json!({"type": "reasoning.text", "text": "a"})];
    let delta = ModelDelta::Reasoning(ReasoningDelta::new("a").with_details(Some(details.clone())));
    let json = serde_json::to_value(&delta).unwrap();
    assert_eq!(json["details"], serde_json::json!(details));
    assert_eq!(serde_json::from_value::<ModelDelta>(json).unwrap(), delta);

    let legacy = serde_json::json!({"type": "reasoning", "text": "a"});
    assert_eq!(
        serde_json::from_value::<ModelDelta>(legacy).unwrap(),
        ModelDelta::Reasoning(ReasoningDelta::new("a"))
    );
}

#[test]
fn the_default_dialect_is_what_the_encoder_always_sent() {
    let dialect = Dialect::default();
    assert!(dialect.is_default());
    assert_eq!(dialect.system_role, SystemRole::System);
    assert_eq!(dialect.reasoning_echo, ReasoningEcho::Undeclared);
    assert!(!dialect.strict_tools);
    assert!(
        !Dialect {
            system_role: SystemRole::Developer,
            ..Dialect::default()
        }
        .is_default()
    );
    for reasoning_echo in [ReasoningEcho::None, ReasoningEcho::ReasoningContent] {
        assert!(
            !Dialect {
                reasoning_echo,
                ..Dialect::default()
            }
            .is_default(),
            "{reasoning_echo:?}"
        );
    }
    assert!(
        !Dialect {
            strict_tools: true,
            ..Dialect::default()
        }
        .is_default()
    );
    assert!(
        !Dialect::default()
            .with_google_response_format(true)
            .is_default()
    );
}

#[test]
fn googles_response_format_is_written_only_when_it_is_used() {
    let older = Dialect::default().with_strict_tools(true);
    let json = serde_json::to_value(older).unwrap();
    assert_eq!(json.get("google_response_format"), None);
    assert_eq!(serde_json::from_value::<Dialect>(json).unwrap(), older);

    let newer = older.with_google_response_format(true);
    let json = serde_json::to_value(newer).unwrap();
    assert_eq!(json["google_response_format"], true);
    assert_eq!(serde_json::from_value::<Dialect>(json).unwrap(), newer);
}

#[test]
fn a_dialect_uses_snake_case_names_and_fills_in_what_is_missing() {
    let dialect = Dialect {
        system_role: SystemRole::Developer,
        reasoning_echo: ReasoningEcho::ReasoningDetails,
        strict_tools: true,
        google_response_format: false,
    };
    let json = serde_json::to_value(dialect).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "system_role": "developer",
            "reasoning_echo": "reasoning_details",
            "strict_tools": true
        })
    );
    assert_eq!(serde_json::from_value::<Dialect>(json).unwrap(), dialect);
    for (echo, name) in [
        (ReasoningEcho::Undeclared, "undeclared"),
        (ReasoningEcho::ReasoningContent, "reasoning_content"),
        (ReasoningEcho::Reasoning, "reasoning"),
        (ReasoningEcho::ReasoningDetails, "reasoning_details"),
        (ReasoningEcho::None, "none"),
    ] {
        assert_eq!(serde_json::to_value(echo).unwrap(), serde_json::json!(name));
    }
    assert_eq!(
        serde_json::from_value::<Dialect>(serde_json::json!({"system_role": "developer"}))
            .unwrap()
            .reasoning_echo,
        ReasoningEcho::Undeclared
    );
    assert!(serde_json::from_value::<SystemRole>(serde_json::json!("assistant")).is_err());
}

#[test]
fn a_request_skips_a_default_dialect_and_keeps_any_other() {
    let mut request = ModelRequest {
        cache_ttl: None,
        shared_prompt: None,
        cache_key: None,
        max_output_tokens: None,
        replay_thinking: std::collections::BTreeSet::new(),
        system_prompt: "sys".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        params: Map::new(),
        reasoning_effort: None,
        cache_markers: false,
        dialect: Dialect::default(),
        media: Media::default(),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert!(json.get("dialect").is_none(), "{json}");
    assert!(
        serde_json::from_value::<ModelRequest>(json)
            .unwrap()
            .dialect
            .is_default()
    );

    request.dialect.system_role = SystemRole::Developer;
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["dialect"]["system_role"], "developer");
    assert_eq!(
        serde_json::from_value::<ModelRequest>(json).unwrap(),
        request
    );
}

#[test]
fn a_tool_result_keeps_its_annotations_on_the_wire() {
    let json = serde_json::json!({
        "role": "tool",
        "tool_call_id": "call_1",
        "content": [{ "type": "text", "text": "out" }],
        "annotations": [{ "plugin": "p", "kind": "attached", "data": { "paths": ["a.md"] } }]
    });

    let message: Message = serde_json::from_value(json.clone()).unwrap();

    assert_eq!(serde_json::to_value(&message).unwrap(), json);
}

/// A tool message written before annotations existed, and one whose list is
/// empty or mistyped, read as carrying none and write no key.
#[test]
fn a_tool_result_without_annotations_reads_and_writes_none() {
    let plain = serde_json::json!({
        "role": "tool",
        "tool_call_id": "call_1",
        "content": [{ "type": "text", "text": "out" }]
    });
    for annotations in [
        None,
        Some(serde_json::json!([])),
        Some(serde_json::json!(7)),
    ] {
        let mut json = plain.clone();
        if let Some(annotations) = annotations {
            json["annotations"] = annotations;
        }
        let message: Message = serde_json::from_value(json).unwrap();
        assert_eq!(serde_json::to_value(&message).unwrap(), plain);
    }
}

#[test]
fn unused_block_fields_leave_the_written_form_as_it_was() {
    assert_eq!(
        serde_json::to_value(AssistantBlock::text("hi")).unwrap(),
        serde_json::json!({"type": "text", "text": "hi"})
    );
    assert_eq!(
        serde_json::to_value(ModelDelta::Text(TextDelta::new("hi"))).unwrap(),
        serde_json::json!({"type": "text", "text": "hi"})
    );
    assert_eq!(
        serde_json::to_value(ModelDelta::Reasoning(ReasoningDelta::new("hm"))).unwrap(),
        serde_json::json!({"type": "reasoning", "text": "hm"})
    );
}

#[test]
fn text_blocks_and_deltas_keep_their_number_and_provider_data() {
    let opaque = Some(ProviderOpaque::new(
        serde_json::json!({"phase": "commentary"}),
    ));
    let block = AssistantBlock::Text(TextBlock::new("hi").with_opaque(opaque.clone()));
    assert_eq!(block.opaque(), opaque.as_ref());
    let written = serde_json::to_string(&block).unwrap();
    assert_eq!(
        serde_json::from_str::<AssistantBlock>(&written).unwrap(),
        block
    );

    let delta = ModelDelta::Text(TextDelta::new("hi").with_block(Some(2)).with_opaque(opaque));
    let written = serde_json::to_string(&delta).unwrap();
    assert_eq!(serde_json::from_str::<ModelDelta>(&written).unwrap(), delta);
}

fn words(text: &str) -> ContentPart {
    ContentPart::Text {
        text: text.to_owned(),
    }
}

/// It is not the owner speaking, so it is no `user` message that a reader could take for
/// theirs.
#[test]
fn words_from_elsewhere_are_a_role_of_their_own() {
    let outside = Message::outside("acme/app#7", vec![words("it "), words("crashes")]);
    let json = serde_json::to_value(&outside).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "role": "outside",
            "content": [{"type": "text", "text": "it "}, {"type": "text", "text": "crashes"}],
            "from": "acme/app#7",
        })
    );
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), outside);
    assert_eq!(outside.text(), "it crashes");
    assert_eq!(outside.name(), None, "an endpoint is told in the text");
    assert!(outside.blocks().is_empty());
    assert_eq!(outside.reasoning_details(), None);
    for unknown in [
        serde_json::json!({"role": "outside", "from": "a"}),
        serde_json::json!({"role": "outside", "content": []}),
    ] {
        assert!(serde_json::from_value::<Message>(unknown).is_err());
    }
}

/// The first and the last part of a record are Servo's, and what is between them is what
/// was sent.
#[test]
fn the_words_of_an_outside_message_are_read_without_what_servo_put_around_them() {
    let file = ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new("sha256:ab"),
        name: None,
    };
    let sent = [file, words("it crashes")];
    let mut content = vec![words("[x acme/app#7 begins]\n")];
    content.extend(sent.clone());
    content.push(words("\n[x acme/app#7 ends]"));
    assert_eq!(outside_words(&content), sent);
    // A log can be edited: what has nothing around it is all there is to show.
    assert_eq!(outside_words(&sent[1..]), &sent[1..]);
    assert_eq!(outside_words(&[]), []);
}
