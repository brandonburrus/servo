use serde::Deserialize;
use serde_json::json;

use super::*;
use servo_agent_protocol::RpcError;
use servo_agent_protocol::connection::Sent;

#[test]
fn a_schema_for_an_answer_is_one_that_providers_take() {
    let schema = json!({
        "type": "object",
        "title": "Mood",
        "properties": {
            "score": {"type": ["integer", "null"], "format": "uint8", "minimum": 0},
            "day": {"type": "string", "format": "date"},
            "title": {"type": "string"},
            "kind": {"oneOf": [{"$ref": "#/$defs/Kind"}, {"type": "null"}]},
            "list": {"type": "array", "items": {"type": "object", "properties": {"a": {}}}}
        },
        "required": ["day"],
        "$defs": {"Kind": {"type": "object", "properties": {"b": {"maximum": 3}}}}
    });
    let Value::Object(schema) = schema else {
        unreachable!("it is an object");
    };
    let strict = Value::Object(strict(schema));
    assert_eq!(
        strict["required"],
        json!(["score", "day", "title", "kind", "list"])
    );
    assert_eq!(strict["additionalProperties"], json!(false));
    assert!(strict.get("title").is_none());
    let of = &strict["properties"];
    assert_eq!(of["score"], json!({"type": ["integer", "null"]}));
    assert_eq!(of["day"]["format"], "date");
    assert_eq!(
        of["title"],
        json!({"type": "string"}),
        "a field can have that name"
    );
    assert!(of["kind"].get("oneOf").is_none());
    assert_eq!(of["kind"]["anyOf"][1], json!({"type": "null"}));
    assert_eq!(of["list"]["items"]["required"], json!(["a"]));
    assert_eq!(
        strict["$defs"]["Kind"],
        json!({
            "type": "object",
            "properties": {"b": {"description": "(at most 3)"}},
            "required": ["b"],
            "additionalProperties": false,
        })
    );
}

fn told<T: JsonSchema>() -> Value {
    Value::Object(strict(plain(tool::schema_of::<T>())))
}

#[derive(Debug, PartialEq, Deserialize, JsonSchema)]
struct Address {
    city: String,
}

#[derive(Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Way {
    Pickup { shop: u8 },
    Mail(Address),
}

#[derive(Debug, PartialEq, Deserialize, JsonSchema)]
struct Order {
    id: u32,
    #[serde(flatten)]
    address: Address,
    #[serde(flatten)]
    way: Way,
}

/// Whether `value` fits `schema` as a provider reads it, with nothing but what [strict] leaves.
fn fits(schema: &Value, value: &Value) -> bool {
    let validator = |schema: &Value, root: &Value| {
        let mut schema = schema.clone();
        if let (Some(schema), Some(defs)) = (schema.as_object_mut(), root.get("$defs")) {
            schema.insert("$defs".to_owned(), defs.clone());
        }
        schema
    };
    let schema = validator(schema, schema);
    is_met(&schema, &schema, value)
}

fn is_met(schema: &Value, root: &Value, value: &Value) -> bool {
    let every = |key: &str, met: &dyn Fn(&Value) -> bool| {
        let named = schema.get(key);
        named.is_none_or(met)
    };
    every("$ref", &|to| {
        let name = to.as_str().and_then(|to| to.strip_prefix("#/$defs/"));
        is_met(&root["$defs"][name.expect("a definition")], root, value)
    }) && every("const", &|only| only == value)
        && every("anyOf", &|many| {
            let mut many = many.as_array().expect("a list").iter();
            many.any(|one| is_met(one, root, value))
        })
        && every("required", &|names| {
            let mut names = names.as_array().expect("a list").iter();
            names.all(|name| value.get(name.as_str().expect("a name")).is_some())
        })
        && every("properties", &|named| {
            let named = named.as_object().expect("an object");
            let value = value.as_object();
            value.is_some_and(|value| {
                value.iter().all(|(name, value)| {
                    named.get(name).is_some_and(|one| is_met(one, root, value))
                })
            })
        })
}

#[test]
fn a_type_written_into_another_can_still_be_met() {
    let schema = told::<Way>();
    for (value, way) in [
        (
            json!({"kind": "pickup", "shop": 3}),
            Way::Pickup { shop: 3 },
        ),
        (
            json!({"kind": "mail", "city": "Bonn"}),
            Way::Mail(Address {
                city: "Bonn".to_owned(),
            }),
        ),
    ] {
        assert!(fits(&schema, &value), "{schema:#}");
        assert_eq!(serde_json::from_value::<Way>(value).expect("a way"), way);
    }
    assert!(!fits(&schema, &json!({"kind": "mail"})));

    let schema = told::<Order>();
    let order = json!({"id": 1, "city": "Bonn", "kind": "pickup", "shop": 3});
    assert!(fits(&schema, &order), "{schema:#}");
    assert!(serde_json::from_value::<Order>(order).is_ok());
    assert!(!fits(
        &schema,
        &json!({"id": 1, "kind": "pickup", "shop": 3})
    ));
}

#[test]
fn what_a_number_may_be_is_told_in_words() {
    #[derive(JsonSchema)]
    #[expect(dead_code, reason = "only its schema is read")]
    struct Stars {
        /// How good it was.
        #[schemars(range(min = 1, max = 5))]
        stars: u8,
        any: u16,
    }
    let schema = told::<Stars>();
    let of = &schema["properties"];
    assert_eq!(
        of["stars"]["description"],
        "How good it was. (at least 1, at most 5)"
    );
    assert!(of["stars"].get("minimum").is_none());
    assert!(of["any"].get("description").is_none(), "{schema:#}");
}

/// What a `servo` that is busy for the first `refusals` messages was asked, by method, when a
/// message is sent and `waits` says how whoever sent it waits.
async fn sent_to_a_busy_one<F: Future<Output = ()>>(
    refusals: usize,
    waits: impl FnOnce(oneshot::Receiver<Result<()>>) -> F,
) -> Vec<String> {
    use tokio::io::AsyncWriteExt as _;
    let (mut says, output) = tokio::io::duplex(4096);
    let (out, mut hears) = mpsc::unbounded_channel::<String>();
    let program = Program::connected(output, out, None, None);
    let serving = tokio::spawn(async move {
        let (mut asked, mut sent) = (Vec::new(), 0);
        while let Some(line) = hears.recv().await {
            let said: Value = serde_json::from_str(&line).expect("JSON");
            let method = said["method"].as_str().expect("a call").to_owned();
            let is_a_message = method == "session.send";
            asked.push(method);
            sent += usize::from(is_a_message);
            let answer = match is_a_message && sent <= refusals {
                true => {
                    let busy = servo_agent_protocol::Error::Busy("at work".to_owned());
                    json!({"jsonrpc": "2.0", "id": said["id"], "error": RpcError::failed(&busy)})
                }
                false => {
                    let sent = Sent::new("t1".into());
                    json!({"jsonrpc": "2.0", "id": said["id"], "result": sent})
                }
            };
            let line = format!("{answer}\n");
            says.write_all(line.as_bytes()).await.expect("said");
        }
        asked
    });
    let at = Arc::new(At {
        program,
        handle: "1".to_owned(),
        interrupts: Mutex::default(),
    });
    let (tell, _said) = mpsc::unbounded_channel();
    let sending = Sending {
        at,
        message: SendInput::of(MessageBody::new("hi".to_owned())),
        tell: tell.downgrade(),
    };
    let (answer, answered) = oneshot::channel();
    tokio::join!(sending.send(answer), waits(answered));
    serving.await.expect("it ends")
}

#[tokio::test]
async fn a_message_waits_for_what_the_last_run_left_to_stop() {
    let asked = sent_to_a_busy_one(2, |answered| async move {
        assert_eq!(answered.await.expect("an answer"), Ok(()));
    });
    let sends = asked.await;
    let sends = sends.iter().filter(|method| *method == "session.send");
    assert_eq!(sends.count(), 3);
}

#[tokio::test]
async fn a_message_that_nobody_waits_for_begins_no_run_that_goes_on() {
    // It is given up while the message is on its way, and while it is refused.
    let asked = sent_to_a_busy_one(0, |answered| async move { drop(answered) }).await;
    assert_eq!(asked[..2], ["session.send", "session.interrupt"]);
    let asked = sent_to_a_busy_one(1000, |answered| async move {
        tokio::time::sleep(3 * NEXT_TRY).await;
        drop(answered);
    });
    let asked = tokio::time::timeout(TO_REST / 2, asked).await;
    let asked = asked.expect("it is not tried again");
    assert!(
        !asked.contains(&"session.interrupt".to_owned()),
        "{asked:?}"
    );
}

#[tokio::test]
async fn the_next_message_waits_for_an_interrupt_and_a_run_that_is_over_sends_none() {
    let (_says, output) = tokio::io::duplex(4096);
    let (out, mut hears) = mpsc::unbounded_channel::<String>();
    let at = Arc::new(At {
        program: Program::connected(output, out, None, None),
        handle: "1".to_owned(),
        interrupts: Mutex::default(),
    });
    let over = Run {
        at: Arc::clone(&at),
        turns: None,
        answer: String::new(),
        problem: None,
        ended: None,
    };
    over.interrupt();
    drop(over);
    assert!(hears.try_recv().is_err());
    assert!(at.is_interrupted().now_or_never().is_some());
    at.interrupt();
    assert!(at.is_interrupted().now_or_never().is_none());
    let (tell, answer) = oneshot::channel();
    *at.interrupts() = vec![answer];
    assert!(at.is_interrupted().now_or_never().is_none());
    drop(tell);
    assert!(at.is_interrupted().now_or_never().is_some());
}
