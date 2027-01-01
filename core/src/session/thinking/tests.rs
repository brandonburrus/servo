use serde_json::{Map, json};
use servo_agent_plugin_sdk::{
    CallId, ContentPart, FinishReason, Media, ProviderOpaque, ToolCall, ToolDefinition, Usage,
};

use super::*;

const TO: Recipient<'static> = Recipient {
    api: "messages",
    provider: "anthropic",
    model: "claude-opus-5-6",
    encoder_version: 1,
};

fn request(messages: &[Message]) -> ModelRequest {
    ModelRequest::new(
        "You are servo.".to_owned(),
        messages.to_vec(),
        ToolDefinition::bash(),
        Map::new(),
        None,
        false,
        Media::default(),
    )
}

/// A reply whose thinking is signed, as the API sends it.
fn reply(name: &str) -> Vec<AssistantBlock> {
    vec![
        AssistantBlock::reasoning(
            format!("thinking {name}"),
            Some(ProviderOpaque::new(
                json!({"type": "thinking", "signature": name}),
            )),
        ),
        AssistantBlock::tool_call(ToolCall::new(
            CallId::new(name),
            "bash".to_owned(),
            "{}".to_owned(),
        )),
    ]
}

fn result(name: &str) -> Message {
    let text = format!("output {name}");
    Message::tool(CallId::new(name), vec![ContentPart::Text { text }], false)
}

fn answered(req_id: &str, blocks: Vec<AssistantBlock>) -> EventPayload {
    EventPayload::ModelResponse {
        req_id: ReqId::from(req_id),
        msg_id: MsgId::from(format!("msg_{req_id}")),
        blocks,
        reasoning_details: None,
        reasoning_field: None,
        served: None,
        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
        usage: Usage::default(),
        latency_ms: 1,
        thought_ms: None,
        reply_blob: None,
        reply_sha256: None,
        interrupted: false,
    }
}

/// Send `messages` as the request `req_id` and remember it.
fn send(memory: &mut ThinkingMemory, req_id: &str, messages: &[Message], to: &Recipient<'_>) {
    let digest = memory.mark(&mut request(messages), to).expect("json");
    let origin = Origin::of(to.api, to.provider, to.model, digest.as_ref());
    memory
        .sent
        .insert(ReqId::from(req_id), origin.expect("the api has a rule"));
}

/// A memory of one request after another, each answered by the next reply.
fn remembered(to: &Recipient<'_>, replies: &[&str]) -> (ThinkingMemory, Vec<Message>) {
    let mut memory = ThinkingMemory::default();
    let mut messages = vec![Message::user("go")];
    for name in replies {
        send(&mut memory, name, &messages, to);
        memory.apply(&answered(name, reply(name)));
        messages.push(Message::assistant_blocks(reply(name)));
        messages.push(result(name));
    }
    (memory, messages)
}

fn marks(memory: &ThinkingMemory, mut request: ModelRequest, to: &Recipient<'_>) -> Vec<usize> {
    memory.mark(&mut request, to).expect("json");
    request.replay_thinking.into_iter().collect()
}

#[test]
fn every_reply_goes_back_while_the_conversation_only_grows() {
    let (memory, messages) = remembered(&TO, &["a", "b", "c"]);
    assert_eq!(marks(&memory, request(&messages), &TO), [1, 3, 5]);
    assert_eq!(memory.newest(), Some(&MsgId::from("msg_c")));
}

#[test]
fn a_change_drops_the_thinking_after_it_and_keeps_what_came_before() {
    let (memory, messages) = remembered(&TO, &["a", "b", "c"]);
    let mut edited = messages.clone();
    edited[4] = Message::user("rewritten");
    assert_eq!(marks(&memory, request(&edited), &TO), [1, 3]);
    let mut shorter = messages.clone();
    shorter.drain(1..3);
    assert_eq!(marks(&memory, request(&shorter), &TO), [0_usize; 0]);
    assert_eq!(
        marks(&memory, request(&messages), &TO),
        [1, 3, 5],
        "undoing the edit makes the thinking valid again"
    );
}

#[test]
fn whatever_the_provider_reads_before_the_conversation_counts_too() {
    let (memory, messages) = remembered(&TO, &["a"]);
    let mut prompt = request(&messages);
    prompt.system_prompt.push_str(" Be brief.");
    let mut tools = request(&messages);
    tools.tools.clear();
    let mut strict = request(&messages);
    strict.dialect = strict.dialect.with_strict_tools(true);
    for changed in [prompt, tools, strict] {
        assert!(marks(&memory, changed, &TO).is_empty());
    }
    for to in [
        Recipient {
            provider: "work",
            ..TO
        },
        Recipient { api: "house", ..TO },
        Recipient {
            encoder_version: 2,
            ..TO
        },
    ] {
        assert!(marks(&memory, request(&messages), &to).is_empty());
    }
}

#[test]
fn what_does_not_change_the_conversation_does_not_count() {
    let (memory, messages) = remembered(&TO, &["a"]);
    let mut other = request(&messages);
    other.cache_markers = true;
    other.max_output_tokens = Some(5);
    other.params = json!({"tool_choice": "none"}).as_object().unwrap().clone();
    assert_eq!(marks(&memory, other, &TO), [1]);
}

#[test]
fn a_reply_that_is_not_the_recorded_one_keeps_its_thinking_back() {
    let (memory, mut messages) = remembered(&TO, &["a"]);
    let mut blocks = reply("a");
    blocks[0] = AssistantBlock::reasoning("another thought", blocks[0].opaque().cloned());
    messages[1] = Message::assistant_blocks(blocks);
    assert!(marks(&memory, request(&messages), &TO).is_empty());
}

/// Thinking is refused when a block of it is missing, so a reply with one
/// unsigned block sends none, and neither does one that never thought.
#[test]
fn a_reply_with_an_unsigned_thought_or_none_is_not_marked() {
    let mut cut_off = reply("a");
    cut_off.push(AssistantBlock::reasoning("cut", None));
    for blocks in [cut_off, vec![AssistantBlock::text("hello")]] {
        let mut memory = ThinkingMemory::default();
        let mut messages = vec![Message::user("go")];
        send(&mut memory, "r", &messages, &TO);
        memory.apply(&answered("r", blocks.clone()));
        messages.push(Message::assistant_blocks(blocks));
        assert!(marks(&memory, request(&messages), &TO).is_empty());
    }
}

/// A reply was made without the thinking its request left out, so putting that
/// thinking back would change what came before it.
#[test]
fn a_reply_made_without_an_earlier_thought_goes_back_only_without_it() {
    let (mut memory, mut messages) = remembered(&TO, &["a"]);
    memory.apply(&EventPayload::ThinkingDropped {
        req_id: ReqId::from("r"),
        through: MsgId::from("msg_a"),
    });
    assert_eq!(memory.newest(), None);
    send(&mut memory, "b", &messages, &TO);
    memory.apply(&answered("b", reply("b")));
    messages.push(Message::assistant_blocks(reply("b")));
    assert_eq!(marks(&memory, request(&messages), &TO), [3]);

    let (before, _) = remembered(&TO, &["a"]);
    memory.replies.extend(before.replies);
    assert_eq!(marks(&memory, request(&messages), &TO), [1]);
}

#[test]
fn each_reply_to_a_request_that_was_sent_twice_can_go_back() {
    let (mut memory, mut messages) = remembered(&TO, &["a"]);
    send(&mut memory, "again", &messages[..1], &TO);
    memory.apply(&answered("again", reply("z")));
    assert_eq!(marks(&memory, request(&messages), &TO), [1]);
    messages[1] = Message::assistant_blocks(reply("z"));
    assert_eq!(marks(&memory, request(&messages), &TO), [1]);
}

#[test]
fn a_reply_whose_request_recorded_no_digest_is_not_remembered() {
    let mut memory = ThinkingMemory::default();
    memory.apply(&answered("old", reply("a")));
    assert!(memory.replies.is_empty());
    assert_eq!(memory.newest(), None);
}

/// One entry can speak two APIs, and the data one of them signed means nothing to
/// the other.
#[test]
fn a_producer_is_its_api_its_entry_and_where_it_matters_its_model() {
    let by = |api: &'static str| Recipient { api, ..TO };
    let messages = [Message::user("go"), Message::assistant_blocks(reply("a"))];
    for (from, to, goes_back) in [
        (by("responses"), by("responses"), true),
        (by("responses"), by("generate_content"), false),
        (by("generate_content"), by("interactions"), false),
        (by("messages"), by("responses"), false),
        (by("responses"), by("messages"), false),
        (
            by("responses"),
            Recipient {
                encoder_version: 9,
                ..by("responses")
            },
            true,
        ),
        (
            by("responses"),
            Recipient {
                model: "another",
                ..by("responses")
            },
            false,
        ),
        (
            by("interactions"),
            Recipient {
                model: "another",
                ..by("interactions")
            },
            true,
        ),
        (
            by("interactions"),
            Recipient {
                provider: "work",
                ..by("interactions")
            },
            false,
        ),
    ] {
        let mut memory = ThinkingMemory::default();
        send(&mut memory, "r", &messages[..1], &from);
        memory.apply(&answered("r", reply("a")));
        let marked = marks(&memory, request(&messages), &to);
        assert_eq!(!marked.is_empty(), goes_back, "{} to {}", from.api, to.api);
    }
}

#[test]
fn a_reply_without_any_provider_data_is_not_marked_for_its_producer() {
    let to = Recipient {
        api: "responses",
        ..TO
    };
    let blocks = vec![
        AssistantBlock::reasoning("cut", None),
        AssistantBlock::text("hello"),
    ];
    let messages = [
        Message::user("go"),
        Message::assistant_blocks(blocks.clone()),
    ];
    let mut memory = ThinkingMemory::default();
    send(&mut memory, "r", &messages[..1], &to);
    memory.apply(&answered("r", blocks));
    assert!(marks(&memory, request(&messages), &to).is_empty());
}

/// Chat Completions echoes by the shape its dialect declares, and a thought from
/// another API needs one declared.
#[test]
fn chat_completions_sent_thinking_follows_its_declared_echo() {
    use servo_agent_plugin_sdk::{Dialect, ReasoningEcho, ReasoningField};
    let to = Recipient {
        api: "chat_completions",
        ..TO
    };
    let memory = ThinkingMemory::default();
    let sends = |message: Message, echo| {
        let mut request = request(&[Message::user("go"), message]);
        request.dialect = Dialect::default().with_reasoning_echo(echo);
        !memory
            .sent_thinking(&request, &to)
            .expect("a request is json")
            .is_empty()
    };
    let reply = |field, text: Option<&str>| Message::Assistant {
        blocks: text
            .map(|text| vec![AssistantBlock::reasoning(text, None)])
            .unwrap_or_default(),
        reasoning_details: None,
        reasoning_field: field,
        name: None,
    };
    let texted = || reply(None, Some("thinking"));
    for echo in [
        ReasoningEcho::Undeclared,
        ReasoningEcho::ReasoningContent,
        ReasoningEcho::Reasoning,
    ] {
        assert!(sends(texted(), echo), "{echo:?}");
    }
    assert!(!sends(texted(), ReasoningEcho::ReasoningDetails));
    assert!(!sends(texted(), ReasoningEcho::None));
    let native = reply(Some(ReasoningField::Native), Some("thinking"));
    assert!(!sends(native.clone(), ReasoningEcho::Undeclared));
    assert!(sends(native, ReasoningEcho::ReasoningContent));
    let detailed = Message::Assistant {
        blocks: Vec::new(),
        reasoning_details: Some(vec![json!({"type": "reasoning.text", "text": "hm"})]),
        reasoning_field: None,
        name: None,
    };
    assert!(sends(detailed.clone(), ReasoningEcho::ReasoningDetails));
    assert!(!sends(detailed, ReasoningEcho::Undeclared));
    let empty = Message::Assistant {
        blocks: vec![AssistantBlock::reasoning("", None)],
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    };
    assert!(sends(empty.clone(), ReasoningEcho::Undeclared));
    assert!(!sends(empty, ReasoningEcho::None));
}

/// A switch keeps thinking on `messages` within one provider entry, leaves it
/// out across provider entries, and the first request checks again only when
/// the preview kept all of it.
#[test]
fn a_switch_answers_what_it_leaves_out_and_what_it_waits_to_check() {
    let (memory, messages) = remembered(&TO, &["a"]);
    let req = || request(&messages);
    let other_model = Recipient {
        model: "another",
        ..TO
    };
    let other_provider = Recipient {
        provider: "work",
        ..TO
    };
    let one = BTreeSet::from([hash_of(&reply("a")).expect("json")]);
    assert_eq!(
        memory
            .switch(&req(), &TO, &req(), &other_model)
            .expect("json"),
        Switch::Pending(one.clone())
    );
    assert_eq!(
        memory
            .switch(&req(), &TO, &req(), &other_provider)
            .expect("json"),
        Switch::LeavesOut
    );
    assert_eq!(
        memory.switch(&req(), &TO, &req(), &TO).expect("json"),
        Switch::Pending(one.clone())
    );
    let empty = ThinkingMemory::default();
    assert_eq!(
        empty
            .switch(&req(), &TO, &req(), &other_provider)
            .expect("json"),
        Switch::None
    );
    assert!(memory.keeps(&req(), &TO, &one).expect("json"));
    let mut changed = req();
    changed.system_prompt.push_str(" changed");
    assert!(!memory.keeps(&changed, &TO, &one).expect("json"));
}
