use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{
    AssistantBlock, BlobRef, CallId, ContentPart, Dialect, Media, Message, ModelRequest,
    ProviderOpaque, ReasoningEffort, TextBlock, ToolCall, ToolDefinition,
};

use super::encode_body;

fn user(text: &str) -> Message {
    Message::user(text)
}

fn assistant(blocks: Vec<AssistantBlock>) -> Message {
    Message::assistant_blocks(blocks)
}

fn call(id: &str, name: &str, arguments: &str) -> AssistantBlock {
    AssistantBlock::tool_call(ToolCall::new(
        CallId::new(id),
        name.to_owned(),
        arguments.to_owned(),
    ))
}

fn result(id: &str, text: &str) -> Message {
    let text = text.to_owned();
    Message::tool(CallId::new(id), vec![ContentPart::Text { text }], false)
}

/// A thought as the decoder leaves it: each part's text is only its length.
fn thought(text: &str, item: Value) -> AssistantBlock {
    AssistantBlock::reasoning(text, Some(ProviderOpaque::new(item)))
}

fn encrypted(id: &str) -> AssistantBlock {
    thought(
        "",
        json!({"type": "reasoning", "id": id, "summary": [], "encrypted_content": "abc"}),
    )
}

fn phased(text: &str, phase: &str) -> AssistantBlock {
    let mut block = TextBlock::new(text);
    block.opaque = Some(ProviderOpaque::new(json!({ "phase": phase })));
    AssistantBlock::Text(block)
}

fn request(messages: Vec<Message>) -> ModelRequest {
    ModelRequest::new(
        "You are servo.".to_owned(),
        messages,
        ToolDefinition::bash(),
        Map::new(),
        None,
        false,
        Media::default(),
    )
}

fn params(value: Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

fn body_with(extra: Value, req: &ModelRequest) -> Value {
    let wire = encode_body("gpt-test", &params(extra), req).expect("encodes");
    serde_json::from_slice(&wire.body).expect("json")
}

fn body(req: &ModelRequest) -> Value {
    body_with(json!({}), req)
}

/// The items after the system prompt.
fn input(req: &ModelRequest) -> Vec<Value> {
    body(req)["input"].as_array().expect("items")[1..].to_vec()
}

/// The items of a reply whose thinking goes back.
fn replied(blocks: Vec<AssistantBlock>) -> Vec<Value> {
    let mut req = request(vec![assistant(blocks)]);
    req.replay_thinking = BTreeSet::from([0]);
    input(&req)
}

#[test]
fn a_plain_request_stores_nothing_and_asks_for_a_readable_summary() {
    let body = body(&request(vec![user("hi")]));
    assert_eq!(body["model"], "gpt-test");
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["reasoning"], json!({"summary": "auto"}));
    assert_eq!(
        body["input"],
        json!([
            {"type": "message", "role": "developer", "content": "You are servo."},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
        ])
    );
    let tool = &body["tools"][0];
    assert_eq!(
        (&tool["type"], &tool["name"]),
        (&json!("function"), &json!("bash"))
    );
    assert_eq!(tool["strict"], false);
    assert_eq!(tool["parameters"]["type"], "object");
    for absent in [
        "include",
        "instructions",
        "text",
        "tool_choice",
        "prompt_cache_key",
    ] {
        assert!(body.get(absent).is_none(), "{absent}: {body}");
    }
}

#[test]
fn a_blank_system_prompt_is_left_out() {
    let mut req = request(vec![user("hi")]);
    req.system_prompt = " \n".to_owned();
    assert_eq!(body(&req)["input"].as_array().expect("items").len(), 1);
}

#[test]
fn nothing_is_stored_whatever_the_settings_say() {
    let mut req = request(vec![user("hi")]);
    req.params = params(json!({"store": true}));
    assert_eq!(body_with(json!({"store": true}), &req)["store"], false);
}

#[test]
fn a_tool_loop_becomes_items_that_name_each_other() {
    let mut req = request(vec![
        user("look"),
        assistant(vec![
            encrypted("rs_1"),
            phased("Looking.", "commentary"),
            call("call_1", "bash", r#"{"command": "ls"}"#),
            call("call_2", "bash", ""),
        ]),
        result("call_1", "a.txt"),
        result("call_2", ""),
        assistant(vec![encrypted("rs_2"), phased("One file.", "final_answer")]),
    ]);
    req.replay_thinking = BTreeSet::from([1, 4]);
    let reasoning = |id: &str| json!({"type": "reasoning", "id": id, "summary": [], "encrypted_content": "abc"});
    assert_eq!(
        input(&req)[1..],
        [
            reasoning("rs_1"),
            json!({"type": "message", "role": "assistant", "content": "Looking.", "phase": "commentary"}),
            json!({"type": "function_call", "call_id": "call_1", "name": "bash", "arguments": "{\"command\": \"ls\"}"}),
            json!({"type": "function_call", "call_id": "call_2", "name": "bash", "arguments": ""}),
            json!({"type": "function_call_output", "call_id": "call_1", "output": "a.txt"}),
            json!({"type": "function_call_output", "call_id": "call_2", "output": ""}),
            reasoning("rs_2"),
            json!({"type": "message", "role": "assistant", "content": "One file.", "phase": "final_answer"}),
        ]
    );
}

#[test]
fn a_thoughts_readable_text_goes_back_where_it_was() {
    let item = json!({
        "type": "reasoning", "id": "rs_1", "encrypted_content": "abc",
        "summary": [
            {"type": "summary_text", "text": 5},
            {"type": "summary_text", "text": 0},
            {"type": "summary_text", "text": 3},
        ],
        "content": [{"type": "reasoning_text", "text": 4}],
    });
    let items = replied(vec![
        thought("häh?\n\none\n\nraw.", item),
        AssistantBlock::text("done"),
    ]);
    assert_eq!(
        items[0]["summary"],
        json!([
            {"type": "summary_text", "text": "häh?"},
            {"type": "summary_text", "text": ""},
            {"type": "summary_text", "text": "one"},
        ])
    );
    assert_eq!(
        items[0]["content"],
        json!([{"type": "reasoning_text", "text": "raw."}])
    );
    assert_eq!(items[0]["encrypted_content"], "abc");
}

#[test]
fn a_thought_that_is_not_the_one_received_is_left_out() {
    let summary = |length: Value| {
        json!({"type": "reasoning", "id": "rs_1", "encrypted_content": "abc",
               "summary": [{"type": "summary_text", "text": length}]})
    };
    for (text, item) in [
        ("longer than it was", summary(json!(4))),
        ("short", summary(json!(40))),
        ("ä", summary(json!(1))),
        ("text", summary(json!("text"))),
        (
            "hm",
            json!({"type": "thinking", "signature": "another api"}),
        ),
        ("hm", json!("not an object")),
    ] {
        let items = replied(vec![thought(text, item), AssistantBlock::text("done")]);
        assert_eq!(items.len(), 1, "{text}: {items:?}");
    }
    let unsigned = AssistantBlock::reasoning("hm", None);
    assert_eq!(
        replied(vec![unsigned, AssistantBlock::text("done")]).len(),
        1
    );
}

#[test]
fn thinking_goes_back_only_where_the_request_says_so() {
    let mut req = request(vec![
        assistant(vec![encrypted("rs_1"), AssistantBlock::text("a")]),
        assistant(vec![encrypted("rs_2"), AssistantBlock::text("b")]),
    ]);
    req.replay_thinking = BTreeSet::from([1]);
    let items = input(&req);
    assert_eq!(items.len(), 3, "{items:?}");
    assert_eq!(items[1]["id"], "rs_2");
}

/// The API says a thought goes back with the item it led to.
#[test]
fn a_thought_that_led_to_nothing_is_left_out() {
    assert!(replied(vec![encrypted("rs_1")]).is_empty());
    assert!(replied(vec![encrypted("rs_1"), AssistantBlock::text("")]).is_empty());
    let items = replied(vec![
        encrypted("rs_1"),
        encrypted("rs_2"),
        AssistantBlock::text("said"),
        encrypted("rs_3"),
    ]);
    let ids: Vec<_> = items.iter().map(|item| item["id"].as_str()).collect();
    assert_eq!(ids, [Some("rs_1"), Some("rs_2"), None]);
}

#[test]
fn a_phase_goes_back_even_where_the_thinking_does_not() {
    let req = request(vec![assistant(vec![
        encrypted("rs_1"),
        phased("Looking.", "commentary"),
    ])]);
    let items = input(&req);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["phase"], "commentary");
    let mut signed = TextBlock::new("hello");
    signed.opaque = Some(ProviderOpaque::new(json!({"thoughtSignature": "x"})));
    let req = request(vec![assistant(vec![AssistantBlock::Text(signed)])]);
    assert!(input(&req)[0].get("phase").is_none(), "another api's data");
}

#[test]
fn call_ids_are_unique_and_short_enough_and_results_follow_them() {
    let long = "x".repeat(80);
    let req = request(vec![
        assistant(vec![call("a", "bash", "{}"), call("a", "bash", "{}")]),
        result("a", "first"),
        result("a", "second"),
        assistant(vec![call("a", "bash", "{}")]),
        result("a", "third"),
        assistant(vec![call(&long, "bash", "{}")]),
        result(&long, "fourth"),
        assistant(vec![call(&long, "bash", "{}")]),
        result(&long, "fifth"),
        assistant(vec![call("", "bash", "{}")]),
        result("", "sixth"),
    ]);
    let items = input(&req);
    let ids = |kind: &str| -> Vec<String> {
        items
            .iter()
            .filter(|item| item["type"] == kind)
            .map(|item| item["call_id"].as_str().expect("an id").to_owned())
            .collect()
    };
    let calls = ids("function_call");
    assert_eq!(calls, ids("function_call_output"));
    assert_eq!(calls[..3], ["a", "a_2", "a_3"]);
    assert_eq!(calls[3], "x".repeat(64));
    assert_eq!(calls[4], format!("{}_2", "x".repeat(62)));
    assert_eq!(calls[5], "call");
}

#[test]
fn a_name_the_api_would_refuse_is_made_one_it_takes() {
    let long = "é".repeat(200);
    let items = replied(vec![
        call("1", "mcp.server/tool", "{}"),
        call("2", "", "{}"),
        call("3", &long, "{}"),
    ]);
    assert_eq!(items[0]["name"], "mcp_server_tool");
    assert_eq!(items[1]["name"], "_");
    assert_eq!(items[2]["name"], "_".repeat(128));
}

/// An agent's answer is not Servo speaking, so nothing says it is.
#[test]
fn what_agents_answered_is_plain_user_text() {
    let req = request(vec![user("go"), Message::report("agent 1: done")]);
    assert_eq!(
        input(&req)[1],
        json!({"type": "message", "role": "user", "content": "agent 1: done"})
    );
}

/// The lines Servo puts around the words are one text with them, so that nothing comes
/// between a word and the line that says whose it is.
#[test]
fn a_message_from_elsewhere_is_one_user_text() {
    let text = |text: &str| ContentPart::Text {
        text: text.to_owned(),
    };
    let from_elsewhere = Message::outside(
        "acme/app#7",
        vec![text("[t begins]\n"), text("it crashes"), text("\n[t ends]")],
    );
    let req = request(vec![user("go"), from_elsewhere]);
    assert_eq!(
        input(&req)[1],
        json!({"type": "message", "role": "user", "content": [
            {"type": "input_text", "text": "[t begins]\nit crashes\n[t ends]"},
        ]})
    );
}

#[test]
fn a_developer_message_keeps_its_place_and_its_role() {
    let req = request(vec![
        user("a"),
        Message::Developer {
            content: "note".to_owned(),
        },
        user("b"),
    ]);
    assert_eq!(
        input(&req)[1],
        json!({"type": "message", "role": "developer", "content": "note"})
    );
}

/// Where Servo's own messages turn up: first once `context drop` took what was before
/// them, in the middle of a turn, and opening one after a reply.
#[test]
fn a_developer_message_can_stand_anywhere() {
    let note = |content: &str| Message::Developer {
        content: content.to_owned(),
    };
    let req = request(vec![
        note("dropped"),
        user("a"),
        assistant(vec![call("call_1", "bash", "{}")]),
        result("call_1", "done"),
        note("an agent finished"),
        assistant(vec![phased("ok", "final_answer")]),
        note("a job finished"),
    ]);
    let order: Vec<_> = input(&req)
        .iter()
        .map(|item| match item["role"].as_str() {
            Some("developer") => item["content"].as_str().expect("text").to_owned(),
            Some(role) => role.to_owned(),
            None => item["type"].as_str().expect("a type").to_owned(),
        })
        .collect();
    assert_eq!(
        order,
        [
            "dropped",
            "user",
            "function_call",
            "function_call_output",
            "an agent finished",
            "assistant",
            "a job finished",
        ]
    );
}

#[test]
fn the_effort_joins_whatever_the_endpoint_already_asks_for() {
    let mut req = request(vec![user("hi")]);
    let reasoning = |req: &ModelRequest, extra| body_with(extra, req).get("reasoning").cloned();
    let configured =
        json!({"reasoning": {"summary": "detailed", "effort": "low", "context": "all_turns"}});
    assert_eq!(
        reasoning(&req, configured.clone()),
        Some(json!({"summary": "detailed", "context": "all_turns"})),
        "an effort the session does not know about is not sent"
    );
    req.reasoning_effort = Some(ReasoningEffort::parse("high").expect("effort"));
    assert_eq!(
        reasoning(&req, configured),
        Some(json!({"summary": "detailed", "effort": "high", "context": "all_turns"}))
    );
    assert_eq!(
        reasoning(&req, json!({"reasoning": {"summary": null}})),
        Some(json!({"summary": null, "effort": "high"}))
    );
    assert_eq!(reasoning(&req, json!({"reasoning": null})), None);
    let error = encode_body("m", &params(json!({"reasoning": "high"})), &req).expect_err("refused");
    assert!(
        error.to_string().contains("reasoning must be an object"),
        "{error}"
    );
}

#[test]
fn a_name_only_chat_completions_has_is_never_sent() {
    let names = json!({"reasoning_effort": "low", "seed": null, "n": null, "logprobs": false});
    let mut req = request(vec![user("hi")]);
    req.params = params(names.clone());
    let body = body_with(names.clone(), &req);
    for name in names.as_object().expect("names").keys() {
        assert!(body.get(name).is_none(), "{name}: {body}");
    }
    assert_eq!(body["reasoning"], json!({"summary": "auto"}));
}

#[test]
fn an_output_limit_goes_under_the_name_this_api_has() {
    let mut req = request(vec![user("hi")]);
    let limit = |req: &ModelRequest| {
        body_with(json!({"max_output_tokens": 500}), req)["max_output_tokens"].clone()
    };
    assert_eq!(limit(&req), 500);
    req.params = params(json!({"max_completion_tokens": 77}));
    assert_eq!(limit(&req), 77);
    assert!(body(&req).get("max_completion_tokens").is_none());
}

#[test]
fn an_answers_schema_goes_under_text() {
    let schema = json!({"type": "object"});
    let format = |strict: Option<bool>| {
        let mut inner = json!({"name": "answer", "schema": schema});
        if let Some(strict) = strict {
            inner["strict"] = json!(strict);
        }
        json!({"response_format": {"type": "json_schema", "json_schema": inner}})
    };
    let text = |asked: Value, extra: Value| {
        let mut req = request(vec![user("hi")]);
        req.params = params(asked);
        let body = body_with(extra, &req);
        assert!(body.get("response_format").is_none(), "{body}");
        body.get("text").cloned()
    };
    let wire = |strict: bool| json!({"type": "json_schema", "name": "answer", "schema": schema, "strict": strict});
    assert_eq!(
        text(format(None), json!({})),
        Some(json!({"format": wire(true)}))
    );
    assert_eq!(
        text(format(Some(false)), json!({})),
        Some(json!({"format": wire(false)}))
    );
    let configured = json!({"text": {"verbosity": "low", "format": {"type": "json_object"}}});
    assert_eq!(
        text(format(None), configured.clone()),
        Some(json!({"verbosity": "low", "format": wire(true)}))
    );
    for off in [json!(null), json!({"type": "text"})] {
        assert_eq!(
            text(json!({"response_format": off}), configured.clone()),
            Some(json!({"verbosity": "low"}))
        );
        assert_eq!(text(json!({"response_format": off}), json!({})), None);
    }
    assert_eq!(
        text(
            json!({"response_format": {"type": "json_object"}}),
            json!({})
        ),
        Some(json!({"format": {"type": "json_object"}}))
    );
    assert_eq!(
        text(json!({}), configured.clone()),
        Some(configured["text"].clone())
    );
}

#[test]
fn a_tool_choice_is_in_this_apis_form_and_needs_a_tool() {
    let mut req = request(vec![user("hi")]);
    for (asked, sent) in [
        (json!("required"), json!("required")),
        (
            json!({"type": "function", "function": {"name": "bash"}}),
            json!({"type": "function", "name": "bash"}),
        ),
        (
            json!({"type": "function", "name": "bash"}),
            json!({"type": "function", "name": "bash"}),
        ),
    ] {
        req.params = params(json!({"tool_choice": asked, "parallel_tool_calls": false}));
        let body = body(&req);
        assert_eq!(body["tool_choice"], sent);
        assert_eq!(body["parallel_tool_calls"], false);
    }
    req.tools.clear();
    let body = body(&req);
    for absent in ["tools", "tool_choice", "parallel_tool_calls"] {
        assert!(body.get(absent).is_none(), "{absent}: {body}");
    }
}

#[test]
fn strict_tools_require_every_property() {
    let mut req = request(vec![user("hi")]);
    req.dialect = Dialect::default().with_strict_tools(true);
    let tool = &body(&req)["tools"][0];
    assert_eq!(tool["strict"], true);
    assert_eq!(tool["parameters"]["additionalProperties"], false);
    let properties = tool["parameters"]["properties"].as_object().expect("some");
    assert_eq!(
        tool["parameters"]["required"]
            .as_array()
            .expect("a list")
            .len(),
        properties.len()
    );
}

#[test]
fn a_cache_key_is_the_sessions_unless_the_endpoint_sets_its_own() {
    let mut req = request(vec![user("hi")]);
    let key = |req: &ModelRequest, extra| body_with(extra, req).get("prompt_cache_key").cloned();
    assert_eq!(key(&req, json!({})), None);
    req.cache_key = Some("session".to_owned());
    assert_eq!(key(&req, json!({})), Some(json!("session")));
    assert_eq!(
        key(&req, json!({"prompt_cache_key": "mine"})),
        Some(json!("mine"))
    );
    assert_eq!(key(&req, json!({"prompt_cache_key": null})), None);
}

#[test]
fn a_whole_reply_can_be_asked_for() {
    let mut req = request(vec![user("hi")]);
    req.params = params(json!({"stream": false}));
    let wire = encode_body("m", &Map::new(), &req).expect("encodes");
    assert_eq!(wire.declared_stream(), Some(false));
    assert_eq!(body(&req)["stream"], false);
}

fn attached(content: Vec<ContentPart>) -> ModelRequest {
    let mut req = request(vec![
        Message::User {
            content: content.clone(),
            name: None,
        },
        assistant(vec![call("1", "bash", "{}")]),
        Message::tool(CallId::new("1"), content, false),
    ]);
    req.media.insert(BlobRef::new("b"), b"bytes".to_vec());
    req
}

#[test]
fn files_go_as_data_urls_from_a_person_and_from_a_tool() {
    let parts = vec![
        ContentPart::Text {
            text: "see".to_owned(),
        },
        ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: BlobRef::new("b"),
            name: None,
        },
        ContentPart::Document {
            media_type: "application/pdf".to_owned(),
            blob: BlobRef::new("b"),
            name: "paper.pdf".to_owned(),
        },
    ];
    let expected = json!([
        {"type": "input_text", "text": "see"},
        {"type": "input_image", "image_url": "data:image/png;base64,Ynl0ZXM=", "detail": "auto"},
        {"type": "input_file", "filename": "paper.pdf", "file_data": "data:application/pdf;base64,Ynl0ZXM="},
    ]);
    let items = input(&attached(parts));
    assert_eq!(items[0]["content"], expected);
    assert_eq!(items[2]["output"], expected);
}

#[test]
fn a_file_the_api_does_not_take_is_refused() {
    let document = ContentPart::Document {
        media_type: "text/csv".to_owned(),
        blob: BlobRef::new("b"),
        name: "table.csv".to_owned(),
    };
    let audio = ContentPart::Audio {
        media_type: "audio/wav".to_owned(),
        blob: BlobRef::new("b"),
        name: "note.wav".to_owned(),
    };
    for (part, says) in [(document, "text/csv"), (audio, "audio")] {
        let error = encode_body("m", &Map::new(), &attached(vec![part])).expect_err("refused");
        assert!(error.to_string().contains(says), "{error}");
    }
    let mut without = attached(vec![ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new("b"),
        name: None,
    }]);
    without.media = Media::default();
    let error = encode_body("m", &Map::new(), &without).expect_err("refused");
    assert!(error.to_string().contains("were not supplied"), "{error}");
}
