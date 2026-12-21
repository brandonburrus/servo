use super::*;

/// The shim and the server are two processes, so every message here is read
/// back from the JSON it would travel as.
#[test]
fn a_request_survives_the_wire() {
    let request = Request {
        jsonrpc: version(),
        id: 1,
        method: METHOD_INVOKE.to_owned(),
        params: InvokeParams {
            token: "t".to_owned(),
            name: "hello".to_owned(),
            argv: vec!["world".to_owned()],
            cwd: "/work".to_owned(),
            env: BTreeMap::from([("SERVO_SESSION_ID".to_owned(), "s".to_owned())]),
            stdin_b64: Some("aGk=".to_owned()),
        },
    };
    let text = serde_json::to_string(&request).unwrap();
    assert_eq!(
        serde_json::from_str::<Request<InvokeParams>>(&text).unwrap(),
        request
    );
    assert!(text.starts_with(r#"{"jsonrpc":"2.0","id":1,"method":"command.invoke""#));
}

/// An empty invocation omits what it does not carry, so the request a shim
/// sends for `hello` is three fields rather than eight.
#[test]
fn an_invocation_omits_what_it_does_not_carry() {
    let text = serde_json::to_string(&InvokeParams::new("t", "hello")).unwrap();
    assert_eq!(
        text,
        r#"{"token":"t","name":"hello","argv":[],"cwd":"","env":{}}"#
    );
}

#[test]
fn a_refusal_carries_a_code_and_an_exit_status() {
    assert_eq!(Refusal::Unauthorized.code(), -32001);
    assert_eq!(Refusal::Unauthorized.exit_code(), 126);
    assert_eq!(Refusal::UnknownCommand.exit_code(), 127);
    assert_eq!(Refusal::Failed.exit_code(), 1);
    assert_eq!(Refusal::Busy.exit_code(), 75);
}

/// A response reads back as the refusal it carries, including one this build
/// does not know: an unknown error is still an error.
#[test]
fn a_response_reports_its_refusal() {
    let response: Response<InvokeResult> = Response {
        jsonrpc: version(),
        id: 1,
        result: None,
        error: Some(RpcError::new(Refusal::Busy, "a turn is running")),
    };
    let text = serde_json::to_string(&response).unwrap();
    assert!(!text.contains("result"));
    let read = serde_json::from_str::<Response<InvokeResult>>(&text).unwrap();
    assert_eq!(read.refusal(), Some(Refusal::Busy));
    assert_eq!(read.error.unwrap().to_string(), "a turn is running");

    let unknown: Response<InvokeResult> =
        serde_json::from_str(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32099,"message":"?"}}"#)
            .unwrap();
    assert_eq!(unknown.refusal(), Some(Refusal::Malformed));
}
