use super::*;
use crate::ApiError;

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

#[test]
fn a_sessions_failure_crosses_the_wire_with_its_class() {
    for error in [
        Error::Invalid("no approval apr_1 is pending".to_owned()),
        Error::Locked("session s is open in another servo process".to_owned()),
        Error::Reentrant("inside".to_owned()),
        Error::Other("gone".to_owned()),
        Error::Secret {
            problem: "no key".to_owned(),
            hint: "set one".to_owned(),
        },
        Error::Status {
            status: 429,
            message: "slow down".to_owned(),
            retry_after_ms: None,
            api_error: None,
        },
    ] {
        let sent = serde_json::to_string(&RpcError::failed(&error)).unwrap();
        let read: RpcError = serde_json::from_str(&sent).unwrap();
        assert_eq!(Error::from(read), error);
    }
}

#[test]
fn an_error_of_the_protocol_reads_as_its_message() {
    let error = RpcError::with_code(-32601, "there is no method `x`");
    let sent = serde_json::to_string(&error).unwrap();
    assert_eq!(
        sent,
        r#"{"code":-32601,"message":"there is no method `x`"}"#
    );
    assert_eq!(
        Error::from(error),
        Error::Other("there is no method `x`".to_owned())
    );
}

#[test]
fn a_failure_from_a_newer_peer_keeps_its_message() {
    let read: RpcError = serde_json::from_str(
        r#"{"code":-32003,"message":"m","data":{"code":"brand_new","message":"m","retryable":false}}"#,
    )
    .unwrap();
    assert_eq!(Error::from(read), Error::Other("m".to_owned()));
}

/// Whether to try again is the sender's to say, and what it saw to say it by does not
/// all cross.
#[test]
fn a_failure_that_is_not_to_be_retried_is_still_not_on_this_side() {
    let quota = Error::Status {
        status: 429,
        message: "You exceeded your current quota".to_owned(),
        retry_after_ms: None,
        api_error: Some(Box::new(ApiError {
            code: Some("insufficient_quota".to_owned()),
            ..ApiError::default()
        })),
    };
    assert!(!quota.is_retryable());
    let read = across(&quota);
    assert!(!read.is_retryable(), "{read:?}");
    assert!(read.is_quota(), "{read:?}");
    assert_eq!(read.status(), Some(429));
    assert_eq!(read.message(), "You exceeded your current quota");

    let limited = Error::Status {
        status: 429,
        message: "slow down".to_owned(),
        retry_after_ms: None,
        api_error: None,
    };
    assert_eq!(across(&limited), limited);
}

/// A build that knows better than this one which failures last is believed.
#[test]
fn a_class_this_build_would_retry_is_not_when_the_sender_says_so() {
    for (code, status) in [("timeout", None), ("provider_status", Some(503))] {
        let sent = serde_json::json!({
            "code": -32003, "message": "it is gone for good",
            "data": {
                "code": code, "message": "it is gone for good", "retryable": false, "status": status,
            },
        });
        let read = Error::from(serde_json::from_value::<RpcError>(sent).unwrap());
        assert!(!read.is_retryable(), "{read:?}");
        assert!(read.to_string().contains("gone for good"), "{read:?}");
    }
}

fn across(error: &Error) -> Error {
    let sent = serde_json::to_string(&RpcError::failed(error)).unwrap();
    serde_json::from_str::<RpcError>(&sent).unwrap().into()
}
