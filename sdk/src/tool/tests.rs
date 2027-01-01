use serde::Deserialize;
use serde_json::json;

use super::*;

#[derive(Deserialize, JsonSchema)]
struct Find {
    /// The number.
    id: u32,
}

fn call() -> Call {
    Call {
        context: Some(Arc::new("Ada")),
        cancel: CancellationToken::new(),
    }
}

async fn done(tool: Tool, below: Option<&str>, arguments: Value, call: Call) -> CommandDone {
    let asked = json!({
        "call": 1,
        "command": tool.told.name,
        "subcommand": below,
        "arguments": arguments,
    });
    let asked = serde_json::from_value(asked).expect("a call");
    run(&[tool], asked, call).await
}

#[tokio::test]
async fn text_is_printed_as_it_is_and_the_rest_as_json() {
    let one = |value: Value| {
        let give = move |(): ()| {
            let value = value.clone();
            async move { Ok::<_, String>(value) }
        };
        done(Tool::new("one", "One.", give), None, json!({}), call())
    };
    assert_eq!(one(json!("text")).await.text, "text");
    assert_eq!(one(Value::Null).await.text, "");
    assert_eq!(one(json!({"a": [1]})).await.text, r#"{"a":[1]}"#);
}

#[tokio::test]
async fn a_function_gets_its_arguments_and_the_context() {
    let find = |args: Find, call: Call| async move {
        assert!(call.context::<u8>().is_none());
        let who = call.context::<&str>().ok_or("nobody")?;
        Ok::<_, &str>(format!("{} of {who}", args.id))
    };
    let tool = || Tool::group("shop", "Shop.").subtool("find", "Find one.", find);
    let found = done(tool(), Some("find"), json!({"id": 7}), call()).await;
    assert_eq!((found.text.as_str(), found.is_error), ("7 of Ada", false));
    let wrong = done(tool(), Some("find"), json!({"id": "x"}), call()).await;
    assert!(wrong.is_error && wrong.text.contains("do not fit"));
    for below in [None, Some("other")] {
        let none = done(tool(), below, json!({}), call()).await;
        assert!(none.is_error && none.text.contains("no such tool"));
    }
}

#[tokio::test]
async fn a_failure_and_a_panic_end_only_the_call() {
    let fails = Tool::new("one", "One.", |(): ()| async { Err::<(), _>("closed") });
    let ended = done(fails, None, json!({}), call()).await;
    assert_eq!((ended.text.as_str(), ended.is_error), ("closed", true));
    let panics = |(): ()| async {
        if true {
            panic!("a detail that is nobody's business");
        }
        Ok::<_, String>(())
    };
    let ended = done(Tool::new("one", "One.", panics), None, json!({}), call()).await;
    assert!(
        ended.is_error && !ended.text.contains("detail"),
        "{}",
        ended.text
    );
}

#[tokio::test]
async fn a_call_that_is_cancelled_can_tidy_up_and_then_ends() {
    let stopped = call();
    stopped.cancel.cancel();
    let tidies = |(): (), call: Call| async move {
        call.cancelled().await;
        Ok::<_, String>("tidy")
    };
    let ended = done(
        Tool::new("one", "One.", tidies),
        None,
        json!({}),
        stopped.clone(),
    )
    .await;
    assert_eq!(ended.text, "tidy");
    let never = |(): ()| std::future::pending::<Result<(), String>>();
    let ended = done(Tool::new("one", "One.", never), None, json!({}), stopped).await;
    assert!(ended.is_error);
}

#[test]
fn a_schema_has_no_names_of_rust_types() {
    let schema = Value::Object(input_of::<Find>());
    assert!(schema.get("title").is_none() && schema.get("$schema").is_none());
    assert_eq!(schema["properties"]["id"]["description"], "The number.");
    assert!(input_of::<()>().is_empty());
    let asks = Tool::group("a", "A.").subtool("b", "B.", |(): ()| async { Ok::<_, String>(()) });
    let asks = asks.ask();
    assert!(asks.told.subtools[0].asks);
}

#[tokio::test]
async fn a_function_that_panics_before_it_waits_ends_only_the_call() {
    let panics = |(): ()| {
        assert!(std::env::var_os("NO_SUCH_VARIABLE").is_some(), "a detail");
        async { Ok::<_, String>(()) }
    };
    let ended = done(Tool::new("one", "One.", panics), None, json!({}), call()).await;
    assert!(ended.is_error && !ended.text.contains("detail"));
}

#[test]
fn a_group_that_asks_asks_for_each_of_its_subtools() {
    let give = |(): ()| async { Ok::<_, String>(()) };
    let more = || Tool::new("more", "More.", give);
    let of = |tool: Tool| {
        let below = tool.told.subtools.iter();
        below.map(|it| it.asks).collect::<Vec<_>>()
    };
    let group = || Tool::group("shop", "Shop.").subtool("find", "Find one.", give);
    assert_eq!(of(group().with_subtool(more().ask())), [false, true]);
    assert_eq!(of(group().ask().with_subtool(more())), [true, true]);
    assert_eq!(of(group().with_subtool(more()).ask()), [true, true]);
}
