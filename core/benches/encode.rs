//! What it costs to write a conversation of about 200,000 tokens for each API. The
//! target is in `spec/tech/provider-apis.md` under Performance targets.

use criterion::{Criterion, criterion_group, criterion_main};
use serde_json::{Map, json};
use servo_agent_core::{
    ChatCompletionsFactory, GenerateContentFactory, InteractionsFactory, MessagesFactory,
    ResponsesFactory,
};
use servo_agent_plugin_sdk::{
    AssistantBlock, CallId, ContentPart, Media, Message, ModelRequest, ProviderEndpoint,
    ProviderFactory, ProviderOpaque, ReasoningBlock, ToolCall,
};

/// Four bytes to a token, which is the estimate the rest of Servo uses.
const BYTES: usize = 800_000;

/// Rounds of a thought, a command, and its output, until there are `BYTES` of them.
fn conversation(api: &str) -> Vec<Message> {
    let line = "lorem ipsum \"dolor\" sit amet,\tconsectetur adipiscing elit\n";
    let mut messages = vec![Message::User {
        content: vec![ContentPart::Text {
            text: "look around".to_owned(),
        }],
        name: None,
    }];
    let (thought, output) = (line.repeat(8), line.repeat(60));
    for round in 0..BYTES / (thought.len() + output.len()) {
        let call_id = CallId::from(format!("toolu_{round}"));
        let mut reasoning = ReasoningBlock::new(thought.clone());
        reasoning.opaque = Some(ProviderOpaque::new(match api {
            "responses" => json!({"type": "reasoning", "id": "rs_1",
                "encrypted_content": "c2lnbmVk",
                "summary": [{"type": "summary_text", "text": thought.len()}]}),
            "interactions" => json!({"type": "thought", "signature": "c2lnbmVk"}),
            _ => json!({"type": "thinking", "signature": "c2lnbmVk"}),
        }));
        messages.push(Message::Assistant {
            blocks: vec![
                AssistantBlock::Reasoning(reasoning),
                AssistantBlock::ToolCall(ToolCall::new(
                    call_id.clone(),
                    "bash".to_owned(),
                    json!({"command": "ls"}).to_string(),
                )),
            ],
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        });
        messages.push(Message::Tool {
            tool_call_id: call_id,
            content: vec![ContentPart::Text {
                text: output.clone(),
            }],
            is_error: false,
            annotations: Vec::new(),
        });
    }
    messages
}

fn encode(c: &mut Criterion) {
    let mut group = c.benchmark_group("encode");
    let factories: [&dyn ProviderFactory; 5] = [
        &ChatCompletionsFactory,
        &MessagesFactory,
        &ResponsesFactory,
        &GenerateContentFactory,
        &InteractionsFactory,
    ];
    for factory in factories {
        let mut request = ModelRequest::new(
            "You are Servo.".to_owned(),
            conversation(factory.api()),
            Vec::new(),
            Map::new(),
            None,
            true,
            Media::default(),
        );
        request.replay_thinking = (0..request.messages.len()).collect();
        let mut endpoint = ProviderEndpoint::new(factory.api());
        endpoint.base_url = Some("http://127.0.0.1/v1".to_owned());
        endpoint.api_key = Some("unused".to_owned());
        let provider = factory
            .create(&endpoint, "claude-opus-5-6")
            .expect("a provider");
        let body = provider.encode(&request).expect("encodes").body;
        assert!(body.len() > BYTES, "the whole conversation is written");
        group.bench_function(format!("200k_tokens/{}", factory.api()), |b| {
            b.iter(|| provider.encode(&request).expect("encodes"));
        });
    }
    group.finish();
}

criterion_group!(benches, encode);
criterion_main!(benches);
