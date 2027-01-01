use super::*;

#[test]
fn an_endpoint_debugs_without_its_key_header_values_or_body_values() {
    let mut endpoint = ProviderEndpoint::new("chat_completions");
    endpoint.base_url = Some("https://api.example.test/v1".to_owned());
    endpoint.api_key = Some("sk-do-not-print".to_owned());
    endpoint
        .headers
        .insert("x-team".to_owned(), "header-do-not-print".to_owned());
    endpoint.extra_body.insert(
        "user".to_owned(),
        serde_json::json!({ "token": "body-do-not-print" }),
    );
    let printed = format!("{endpoint:?}");
    assert!(!printed.contains("do-not-print"), "{printed}");
    for shown in [
        "chat_completions",
        "https://api.example.test/v1",
        "x-team",
        "user",
        "[redacted]",
    ] {
        assert!(printed.contains(shown), "{shown}: {printed}");
    }
}

#[test]
fn an_endpoint_with_nothing_secret_debugs_as_empty_rather_than_redacted() {
    let printed = format!("{:?}", ProviderEndpoint::new("chat_completions"));
    assert!(printed.contains("api_key: None"), "{printed}");
    assert!(!printed.contains("[redacted]"), "{printed}");
}

#[test]
fn endpoint_secrets_scrub_every_derived_credential_and_preserve_longer_matches() {
    let extra_body = serde_json::json!({
        "auth": {"tokens": ["body-secret-token", "nested-short"]},
        "count": 7
    })
    .as_object()
    .expect("an object")
    .clone();
    let secrets = EndpointSecrets::derive(
        Some("https://user:p4ssword@gateway.test/v1?api-key=query-secret&mode=fast#frag-secret"),
        Some("sk-key-value"),
        ["header-secret", "k-9", "one"],
        &extra_body,
    );
    let text = "GET https://user:p4ssword@gateway.test/v1?api-key=query-secret&mode=fast#frag-secret \
                    key=sk-key-value header=header-secret body=body-secret-token nested=nested-short short=k-9 \
                    password=p4ssword query=query-secret frag=frag-secret";
    let scrubbed = secrets.scrub(text);
    for secret in [
        "p4ssword",
        "query-secret",
        "frag-secret",
        "sk-key-value",
        "header-secret",
        "body-secret-token",
        "nested-short",
    ] {
        assert!(!scrubbed.contains(secret), "{secret} leaked: {scrubbed}");
    }
    assert!(
        scrubbed.contains("https://[redacted]@gateway.test/v1?[redacted]"),
        "{scrubbed}"
    );
    assert!(
        scrubbed.contains("short=k-9"),
        "short headers stay readable: {scrubbed}"
    );
    assert!(scrubbed.contains("header=[redacted]"), "{scrubbed}");
    assert!(scrubbed.contains("nested=[redacted]"), "{scrubbed}");
    assert_eq!(
        secrets.values().len(),
        secrets
            .values()
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    );
    let lengths: Vec<usize> = secrets
        .values()
        .iter()
        .map(|value| value.chars().count())
        .collect();
    assert!(
        lengths.windows(2).all(|pair| pair[0] >= pair[1]),
        "{lengths:?}"
    );
    for value in secrets.values() {
        assert_ne!(value, "[redacted]");
        assert!(!value.is_empty());
    }
}

#[test]
fn a_header_that_never_authenticates_is_not_a_secret_and_any_other_is() {
    let mut endpoint = ProviderEndpoint::new("chat_completions");
    for (name, value) in [
        ("X-OpenCode-Session", "my-project"),
        ("user-agent", "my-client/1.0"),
        ("x-session", "session-secret"),
        ("x-gateway-key", "gateway-secret"),
    ] {
        endpoint.headers.insert(name.to_owned(), value.to_owned());
    }
    let secrets = EndpointSecrets::from_endpoint(&endpoint);
    assert_eq!(secrets.values(), ["gateway-secret", "session-secret"]);
    assert_eq!(
        secrets.scrub("/home/me/my-project session-secret"),
        "/home/me/my-project [redacted]"
    );
}

#[test]
fn endpoint_secrets_ignore_short_values_and_keep_the_full_credential_url() {
    let secrets = EndpointSecrets::derive(
        Some("https://user:secret@host.test/v1"),
        None,
        ["abc"],
        &serde_json::json!({"short": "1234567", "token": "long-enough"})
            .as_object()
            .expect("an object")
            .clone(),
    );
    assert!(secrets.values().iter().any(|value| value == "long-enough"));
    assert!(
        secrets
            .values()
            .iter()
            .any(|value| value == "https://user:secret@host.test/v1")
    );
    assert!(!secrets.values().iter().any(|value| value == "1234567"));
    assert!(!secrets.values().iter().any(|value| value == "abc"));
    assert_eq!(
        secrets.scrub("abc 1234567 [redacted]"),
        "abc 1234567 [redacted]"
    );
    assert_eq!(secrets.scrub("long-enough"), "[redacted]");
    let plain = EndpointSecrets::derive(
        Some("https://host.test/v1"),
        None,
        std::iter::empty::<&str>(),
        &Map::new(),
    );
    assert!(plain.values().is_empty());
    assert_eq!(plain.scrub("https://host.test/v1"), "https://host.test/v1");
}

#[test]
fn an_endpoint_debugs_its_base_url_without_userinfo_or_query() {
    let printed = |base_url: &str| {
        let mut endpoint = ProviderEndpoint::new("chat_completions");
        endpoint.base_url = Some(base_url.to_owned());
        format!("{endpoint:?}")
    };
    for (base_url, shown) in [
        (
            "https://user:do-not-print@host.test:8443/v1",
            "https://[redacted]@host.test:8443/v1",
        ),
        (
            "https://host.test/v1?key=do-not-print",
            "https://host.test/v1?[redacted]",
        ),
        (
            "https://host.test/v1#do-not-print",
            "https://host.test/v1#[redacted]",
        ),
        (
            "do-not-print@do-not-print@host.test/v1",
            "[redacted]@host.test/v1",
        ),
        (
            "https://host.test/teams/a@b/v1",
            "https://host.test/teams/a@b/v1",
        ),
    ] {
        let text = printed(base_url);
        assert!(text.contains(&format!("{shown:?}")), "{shown}: {text}");
    }
}

/// Providers are handed out behind a trait object, so both the borrowed and
/// the owned form have to compile.
#[test]
fn a_provider_is_usable_as_a_trait_object() {
    fn borrowed(_: &dyn Provider) {}
    fn owned(_: Box<dyn Provider>) {}
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn Provider>();
    let _: [fn(&dyn Provider); 1] = [borrowed];
    let _: [fn(Box<dyn Provider>); 1] = [owned];
}

#[test]
fn a_setting_in_the_extra_body_is_no_credential() {
    let body = |value: serde_json::Value| {
        let mut endpoint = ProviderEndpoint::new("chat_completions");
        endpoint.extra_body = value.as_object().expect("an object").clone();
        EndpointSecrets::from_endpoint(&endpoint).values().to_vec()
    };
    let settings = serde_json::json!({
        "provider": {"only": ["anthropic"], "sort": "throughput"},
        "reasoning": {"summary": "detailed"},
        "thinking": {"type": "disabled"},
        "service_tier": "priority",
        "models": ["anthropic/claude-sonnet-4.5", "anthropic.claude-haiku-4-5-20251001-v1:0"],
        "prompt_cache_key": "my-project-main",
        "stop": ["Observation: done"],
    });
    assert!(body(settings.clone()).is_empty(), "{:?}", body(settings));

    for credential in [
        serde_json::json!({"apiKey": "plainword"}),
        serde_json::json!({"gateway": {"auth": ["plainword"]}}),
        serde_json::json!({"client-secret": {"value": "plainword"}}),
        serde_json::json!({"id_token": "plainword"}),
    ] {
        assert_eq!(body(credential.clone()), ["plainword"], "{credential}");
    }
    for shaped in ["sk-or-v1-0123456789abcdef", "0123456789abcdefghijklmnop"] {
        assert_eq!(body(serde_json::json!({"route": shaped})), [shaped]);
    }
}
