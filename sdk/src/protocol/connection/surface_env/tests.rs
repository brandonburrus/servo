use serde_json::{Value, json};

use super::*;
use crate::protocol::connection::{Call as _, ClientKind, Hello};

/// A greeting whose `env` is `env`, as a host reads it.
fn read(env: &Value) -> Result<Option<SurfaceEnv>, String> {
    let hello = json!({"protocol": 1, "version": "1", "client": "surface", "env": env});
    serde_json::from_str::<Hello>(&hello.to_string())
        .map(|hello| hello.env)
        .map_err(|error| error.to_string())
}

fn everything(name: &str) -> Option<String> {
    Some(format!("the {name}"))
}

#[test]
fn a_surface_sends_the_five_variables_that_it_has() {
    let all = Hello::new(ClientKind::Surface, "1").with_env(Some(SurfaceEnv::of(everything)));
    let wire = json!({
        "protocol": 1,
        "version": "1",
        "client": "surface",
        "env": {
            "SSH_AUTH_SOCK": "the SSH_AUTH_SOCK",
            "SSH_CONNECTION": "the SSH_CONNECTION",
            "DISPLAY": "the DISPLAY",
            "WAYLAND_DISPLAY": "the WAYLAND_DISPLAY",
            "XAUTHORITY": "the XAUTHORITY",
        },
    });
    assert_eq!(Hello::METHOD, "hello");
    assert_eq!(serde_json::to_value(&all).unwrap(), wire);
    assert_eq!(serde_json::from_value::<Hello>(wire).unwrap(), all);

    let some = SurfaceEnv::of(|name| (name == "DISPLAY").then(|| ":0".to_owned()));
    assert_eq!(
        serde_json::to_value(&some).unwrap(),
        json!({"DISPLAY": ":0"})
    );
    let named: Vec<_> = some
        .vars()
        .into_iter()
        .filter(|(_, value)| value.is_some())
        .collect();
    assert_eq!(named, [("DISPLAY", Some(":0"))]);
}

/// One that says it has none is not one that says nothing.
#[test]
fn a_surface_without_any_of_them_says_so() {
    let none = SurfaceEnv::of(|_| None);
    assert_eq!(serde_json::to_value(&none).unwrap(), json!({}));
    assert_eq!(read(&json!({})).unwrap(), Some(none));
    assert_eq!(read(&Value::Null).unwrap(), None);
}

#[test]
fn no_other_variable_is_taken() {
    let given = json!({"DISPLAY": ":0", "PATH": "/evil", "LD_PRELOAD": "/evil.so"});
    let taken = read(&given).unwrap().expect("there is one");
    assert_eq!(
        serde_json::to_value(taken).unwrap(),
        json!({"DISPLAY": ":0"})
    );
}

#[test]
fn a_value_that_no_command_can_be_given_is_refused_without_repeating_it() {
    let long = "secret".repeat(1000);
    let refused = [
        json!({"SSH_AUTH_SOCK": long}),
        json!({"SSH_AUTH_SOCK": "secret\0"}),
        json!({"SSH_AUTH_SOCK": ["secret"]}),
        json!({"SSH_AUTH_SOCK": 1_234_567}),
        json!("secret"),
        json!(["secret"]),
    ];
    for env in refused {
        let error = read(&env).expect_err("it is refused");
        assert!(
            !error.contains("secret") && !error.contains("1234567"),
            "{error}"
        );
        assert!(
            error.contains("SSH_AUTH_SOCK") || env.get("SSH_AUTH_SOCK").is_none(),
            "{error}"
        );
    }
    let most = "x".repeat(4096);
    let env = read(&json!({"XAUTHORITY": most}))
        .unwrap()
        .expect("there is one");
    assert_eq!(env.vars()[4], ("XAUTHORITY", Some(&*most)));
}

/// So that nobody is kept from their session by a variable.
#[test]
fn a_surface_leaves_out_what_would_be_refused() {
    let odd = |name: &str| match name {
        "SSH_AUTH_SOCK" => Some("x".repeat(4097)),
        "DISPLAY" => Some("a\0b".to_owned()),
        "XAUTHORITY" => Some(String::new()),
        _ => None,
    };
    let sent = serde_json::to_value(SurfaceEnv::of(odd)).unwrap();
    assert_eq!(sent, json!({"XAUTHORITY": ""}));
}

#[test]
fn no_value_shows_in_a_debug_output() {
    let hello = Hello::new(ClientKind::Surface, "1").with_env(Some(SurfaceEnv::of(|name| {
        (name != "DISPLAY").then(|| format!("secret {name}"))
    })));
    let shown = format!("{hello:?}");
    assert!(!shown.contains("secret"), "{shown}");
    assert!(
        shown.contains("SSH_AUTH_SOCK") && !shown.contains("\"DISPLAY"),
        "{shown}"
    );
}
