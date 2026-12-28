use std::path::PathBuf;

use serde_json::json;
use servo_agent_sdk::ConfigScope;

use super::*;

fn source(scope: ConfigScope, path: &str, value: Value) -> LayerSource {
    LayerSource {
        scope,
        shared: false,
        path: PathBuf::from(path),
        value,
        origins: Origins::new(),
    }
}

#[test]
fn a_plugin_has_one_layer_per_file_that_holds_an_object_for_it_in_merge_order() {
    let layers = [
        source(
            ConfigScope::User,
            "/u/config.json",
            json!({"hello": {"a": 1}}),
        ),
        source(ConfigScope::Project, "/r/.servo.json", json!({"other": {}})),
        source(
            ConfigScope::Project,
            "/r/app/.servo.json",
            json!({"hello": {"b": 2}}),
        ),
    ];

    assert_eq!(
        plugin_layers("hello", &layers),
        json!([
            {"scope": "user", "file": "/u/config.json", "settings": {"a": 1}},
            {"scope": "project", "file": "/r/app/.servo.json", "settings": {"b": 2}},
        ])
    );
}

/// The schema refuses a plugin entry that is not an object before this runs, so
/// a file holding one cannot reach here through a load; the layer is still
/// skipped rather than reported with settings that are not a block.
#[test]
fn a_file_whose_entry_is_not_an_object_is_skipped() {
    let layers = [
        source(ConfigScope::User, "/u/config.json", json!({"hello": 5})),
        source(
            ConfigScope::Project,
            "/r/.servo.json",
            json!({"hello": "text"}),
        ),
        source(
            ConfigScope::Project,
            "/r/app/.servo.json",
            json!({"hello": {"b": 2}}),
        ),
    ];

    assert_eq!(
        plugin_layers("hello", &layers),
        json!([{"scope": "project", "file": "/r/app/.servo.json", "settings": {"b": 2}}])
    );
}

#[test]
fn a_plugin_no_file_mentions_has_an_empty_array_of_layers() {
    assert_eq!(plugin_layers("hello", &[]), json!([]));
    let layers = [source(
        ConfigScope::User,
        "/u/config.json",
        json!({"other": {}}),
    )];
    assert_eq!(plugin_layers("hello", &layers), json!([]));
}

/// A file that is not an object at all has no plugin to look up.
#[test]
fn a_file_that_is_not_an_object_contributes_nothing() {
    let layers = [source(ConfigScope::User, "/u/config.json", json!([1, 2]))];
    assert_eq!(plugin_layers("hello", &layers), json!([]));
}

#[test]
fn the_hosts_layers_replace_a_key_of_the_same_name_in_the_merged_block() {
    let merged = json!({"hello": {"$layers": "forged", "mine": 1}});
    let layers = [source(
        ConfigScope::User,
        "/u/config.json",
        json!({"hello": {"$layers": "forged", "mine": 1}}),
    )];

    let plugins = extract_plugins(&merged, &layers);

    let carried = &plugins["hello"][PLUGIN_LAYERS_KEY];
    assert_eq!(carried[0]["scope"], "user");
    assert_eq!(plugins["hello"]["mine"], 1);
}

#[test]
fn the_shared_blocks_keep_only_the_hosts_keys_and_no_layers() {
    let merged = json!({
        "tui": {"disabled": true, "theme": "dark"},
        "sandbox": {"mode": "off"},
        "hello": {"mine": 1}
    });
    let layers = [source(ConfigScope::User, "/u/config.json", merged.clone())];

    let plugins = extract_plugins(&merged, &layers);

    assert_eq!(
        plugins["tui"],
        json!({"disabled": true}).as_object().cloned().unwrap()
    );
    assert!(!plugins.contains_key("sandbox"), "no host key, no entry");
    assert!(plugins["hello"].contains_key(PLUGIN_LAYERS_KEY));
}

fn refusal(merged: Value) -> Option<String> {
    extract(&merged, &Origins::new(), &BTreeMap::new(), &[])
        .err()
        .map(|error| format!("{} | {}", error.problem(), error.hint()))
}

fn provider(settings: Value) -> Value {
    let mut provider = json!({"api": "chat_completions", "base_url": "https://api.example.com/v1"});
    provider
        .as_object_mut()
        .expect("an object")
        .extend(settings.as_object().expect("an object").clone());
    json!({"providers": {"acme": provider}})
}

fn model(settings: Value) -> Value {
    provider(json!({"models": {"m1": settings}}))
}

/// The schema refuses these first. Extraction checks them again because a
/// layer that skipped the schema must not be read as if the setting were unset.
#[test]
fn a_provider_value_of_the_wrong_kind_is_refused_by_its_full_key() {
    let cases = [
        (
            provider(json!({"extra_body": 1})),
            "providers extra_body",
            "an object",
        ),
        (
            provider(json!({"headers": []})),
            "provider headers",
            "an object",
        ),
        (
            provider(json!({"headers": {"x-a": 1}})),
            "providers.acme.headers.x-a",
            "a string",
        ),
        (
            provider(json!({"caching": {"mode": 1}})),
            "providers.acme.caching.mode",
            "a string",
        ),
        (
            model(json!({"default_reasoning_effort": 1})),
            "providers.acme.models.m1.default_reasoning_effort",
            "a string",
        ),
        (
            model(json!({"pricing": "cheap"})),
            "providers.acme.models.m1.pricing",
            "an object",
        ),
        (
            model(json!({"pricing": {"input_per_mtok": "x", "output_per_mtok": 1}})),
            "providers.acme.models.m1.pricing.input_per_mtok",
            "a non-negative number",
        ),
        (
            model(json!({"capabilities": {"reasoning": {"efforts": "high"}}})),
            "providers.acme.models.m1.capabilities",
            "an array of strings",
        ),
        (
            model(json!({"capabilities": {"reasoning": {"efforts": [1]}}})),
            "providers.acme.models.m1.capabilities",
            "an array of strings",
        ),
        (
            model(json!({"capabilities": {"parts": "audio"}})),
            "providers.acme.models.m1.capabilities.parts",
            "an array of strings",
        ),
        (
            model(json!({"capabilities": {"parts": [true]}})),
            "providers.acme.models.m1.capabilities.parts",
            "an array of strings",
        ),
    ];
    for (merged, key, wanted) in cases {
        let said = refusal(merged.clone()).unwrap_or_else(|| panic!("{merged} was accepted"));
        assert!(
            said.contains(key) && said.contains(wanted),
            "{merged}: {said}"
        );
    }
}

#[test]
fn a_section_value_of_the_wrong_kind_is_refused_by_its_full_key() {
    let cases = [
        (
            json!({"sandbox": {"read_deny": "x"}}),
            "sandbox.read_deny",
            "not an array",
        ),
        (
            json!({"sandbox": {"env_allow": [1]}}),
            "sandbox.env_allow",
            "non-string",
        ),
        (
            json!({"bash": {"max_timeout_s": "1"}}),
            "bash.max_timeout_s",
            "a whole number",
        ),
        (
            json!({"bash": {"inline_output_bytes": -1}}),
            "bash.inline_output_bytes",
            "a whole number",
        ),
        (
            json!({"bash": {"inline_output_lines": 1.5}}),
            "bash.inline_output_lines",
            "a whole number",
        ),
        (
            json!({"bash": {"max_output_bytes": true}}),
            "bash.max_output_bytes",
            "a whole number",
        ),
        (
            json!({"bash": {"env_strip": "A"}}),
            "bash.env_strip",
            "array",
        ),
        (
            json!({"bash": {"env_strip": [1]}}),
            "bash.env_strip",
            "string",
        ),
        (
            json!({"budgets": {"system_prompt_warn_limit": "9"}}),
            "budgets.system_prompt_warn_limit",
            "a whole number",
        ),
        (
            json!({"logging": {"include_content": 1}}),
            "logging.include_content",
            "true or false",
        ),
        (
            json!({"logging": {"level": 1}}),
            "logging.level",
            "a string",
        ),
        (
            json!({"session": {"auto_title": "yes"}}),
            "session.auto_title",
            "true or false",
        ),
        (
            json!({"session": {"on_disconnect": true}}),
            "session.on_disconnect",
            "a string",
        ),
        (
            json!({"session": {"on_ask_detached": 10}}),
            "session.on_ask_detached",
            "a string",
        ),
        (
            json!({"telemetry": {"otlp": 1}}),
            "telemetry.otlp",
            "an object",
        ),
        (
            json!({"telemetry": {"otlp": {"endpoint": 1}}}),
            "telemetry.otlp.endpoint",
            "a string",
        ),
        (
            json!({"telemetry": {"otlp": {"endpoint": "http://c", "protocol": 1}}}),
            "telemetry.otlp.protocol",
            "a string",
        ),
        (
            json!({"telemetry": {"otlp": {"endpoint": "http://c", "include_content": "no"}}}),
            "telemetry.otlp.include_content",
            "true or false",
        ),
        (
            json!({"trust": {"deny_behavior": 1}}),
            "trust.deny_behavior",
            "a string",
        ),
        (
            json!({"permissions": {"approval": {"headless": 1}}}),
            "permissions.approval.headless",
            "a string",
        ),
        (
            json!({"permissions": {"approval": {"roots": "/a"}}}),
            "permissions.approval.roots",
            "not an array",
        ),
        (
            json!({"permissions": {"approval": {"hosts": [1]}}}),
            "permissions.approval.hosts",
            "non-string",
        ),
    ];
    for (merged, key, wanted) in cases {
        let said = refusal(merged.clone()).unwrap_or_else(|| panic!("{merged} was accepted"));
        assert!(
            said.contains(key) && said.contains(wanted),
            "{merged}: {said}"
        );
    }
}

#[test]
fn a_value_outside_its_allowed_set_is_refused_with_the_accepted_spellings() {
    let cases = [
        (
            json!({"trust": {"deny_behavior": "ask"}}),
            "quit or no_config",
        ),
        (
            json!({"session": {"on_disconnect": "quit"}}),
            "detach, finish_turn, or stop",
        ),
        (
            json!({"session": {"on_ask_detached": "fail"}}),
            "wait, refuse, or a time such as 10m",
        ),
        (
            json!({"permissions": {"approval": {"headless": "maybe"}}}),
            "never or always",
        ),
        (
            json!({"permissions": {"approval": {"roots": ["relative/dir"]}}}),
            "absolute paths",
        ),
        (
            json!({"permissions": {"approval": {"roots": ["/a/../b"]}}}),
            "absolute paths",
        ),
        (
            json!({"permissions": {"approval": {"roots": [""]}}}),
            "absolute paths",
        ),
        (
            json!({"permissions": {"approval": {"hosts": ["not a host"]}}}),
            "host:port",
        ),
        (
            json!({"telemetry": {"otlp": {}}}),
            "telemetry.otlp.endpoint",
        ),
        (
            json!({"telemetry": {"otlp": {"endpoint": "collector"}}}),
            "http:// or https://",
        ),
        (
            json!({"telemetry": {"otlp": {"endpoint": "ftp://c"}}}),
            "http:// or https://",
        ),
        (
            json!({"telemetry": {"otlp": {"endpoint": "http://c", "protocol": "udp"}}}),
            "grpc",
        ),
    ];
    for (merged, wanted) in cases {
        let said = refusal(merged.clone()).unwrap_or_else(|| panic!("{merged} was accepted"));
        assert!(said.contains(wanted), "{merged}: {said}");
    }
}

#[test]
fn accepted_approval_and_telemetry_settings_are_carried_through() {
    let merged = json!({
        "permissions": {"approval": {
            "headless": "never",
            "roots": ["/work/repo"],
            "hosts": ["example.com:8443", "[::1]:80"],
        }},
        "trust": {"deny_behavior": "no_config"},
        "telemetry": {"otlp": {
            "endpoint": "https://collector.example/v1/traces",
            "protocol": "http",
            "include_content": true,
        }},
    });

    let settings = extract(&merged, &Origins::new(), &BTreeMap::new(), &[])
        .unwrap_or_else(|error| panic!("{error:?}"));

    assert_eq!(settings.permissions.roots, [PathBuf::from("/work/repo")]);
    assert_eq!(settings.permissions.hosts, ["example.com:8443", "[::1]:80"]);
    assert_eq!(settings.trust.deny_behavior, TrustDenyBehavior::NoConfig);
    let otlp = settings.telemetry.otlp.expect("an exporter");
    assert_eq!(otlp.protocol, OtlpProtocol::Http);
    assert!(otlp.include_content);
}

#[test]
fn a_dialect_or_request_value_of_the_wrong_kind_says_what_kind_it_was() {
    let cases = [
        (json!({"system_role": true}), "a boolean"),
        (json!({"system_role": []}), "an array"),
        (json!({"system_role": {}}), "an object"),
        (json!({"system_role": null}), "null"),
        (json!({"system_role": 3}), "3"),
        (json!({"system_role": "root"}), "root"),
    ];
    for (capabilities, wanted) in cases {
        let said = refusal(model(json!({"capabilities": capabilities.clone()})))
            .unwrap_or_else(|| panic!("{capabilities} was accepted"));
        assert!(
            said.contains("system_role") && said.contains(wanted),
            "{said}"
        );
    }
}

#[test]
fn a_default_reasoning_effort_that_is_not_an_effort_is_refused() {
    let said = refusal(model(json!({"default_reasoning_effort": "very hard"}))).expect("refused");
    assert!(
        said.contains("providers.acme.models.m1.default_reasoning_effort is invalid"),
        "{said}"
    );
}

#[test]
fn a_sandbox_entry_that_could_widen_or_mislead_is_refused() {
    let cases = [
        (
            json!({"network": {"allow": "a.com"}}),
            "sandbox.network.allow is not an array",
        ),
        (
            json!({"network": {"deny": [1]}}),
            "sandbox.network.deny contains a non-string rule",
        ),
        (
            json!({"read_deny": ["~/a/../.ssh"]}),
            "is not a path under the user's home",
        ),
        (
            json!({"read_deny": ["relative/path"]}),
            "is not a path under the user's home",
        ),
        (
            json!({"env_allow": [""]}),
            "not an environment variable name",
        ),
        (
            json!({"env_allow": ["*"]}),
            "not an environment variable name",
        ),
        (
            json!({"env_allow": ["A*B"]}),
            "not an environment variable name",
        ),
        (
            json!({"env_allow": ["A-B"]}),
            "not an environment variable name",
        ),
    ];
    for (sandbox, wanted) in cases {
        let said = refusal(json!({"sandbox": sandbox.clone()}))
            .unwrap_or_else(|| panic!("{sandbox} was accepted"));
        assert!(said.contains(wanted), "{sandbox}: {said}");
    }
}

#[test]
fn an_endpoint_without_an_address_says_where_to_put_one() {
    let cases = [
        // (defined, role takes env overrides, problem, hint mentions the variable)
        (true, true, "provider acme has no base_url", true),
        (true, false, "provider acme has no base_url", false),
        (
            false,
            true,
            "provider acme is not defined, and SERVO_BASE_URL is not set",
            true,
        ),
        (false, false, "provider acme is not defined", false),
    ];
    for (defined, overrides, problem, names_variable) in cases {
        let mut providers = BTreeMap::new();
        if defined {
            providers.insert("acme".to_owned(), ProviderConfig::default());
        }
        let error = endpoint_for(
            ("acme", None),
            &mut providers,
            &BTreeMap::new(),
            overrides,
            &BTreeSet::new(),
        )
        .expect_err("no address to send to");
        assert_eq!(error.problem(), problem);
        assert_eq!(
            error.hint().contains("SERVO_BASE_URL"),
            names_variable,
            "{error}"
        );
    }
}

#[test]
fn an_address_from_the_environment_is_not_used_over_one_pinned_on_the_command_line() {
    let env = BTreeMap::from([
        ("SERVO_BASE_URL".to_owned(), "https://env.test".to_owned()),
        ("SERVO_API_KEY_ENV".to_owned(), "ENV_KEY".to_owned()),
    ]);
    let provider = ProviderConfig {
        base_url: Some("https://flag.test".to_owned()),
        api_key_secret: Some("flag-secret".to_owned()),
        ..ProviderConfig::default()
    };
    let pinned = BTreeSet::from([
        key("providers.acme.base_url"),
        key("providers.acme.api_key_secret"),
    ]);
    let mut providers = BTreeMap::from([("acme".to_owned(), provider)]);

    let endpoint =
        endpoint_for(("acme", None), &mut providers, &env, true, &pinned).expect("an endpoint");

    assert_eq!(endpoint.base_url, "https://flag.test");
    assert_eq!(endpoint.key, KeySource::Secret("flag-secret".to_owned()));
}

#[test]
fn a_provider_naming_two_key_sources_is_refused_rather_than_guessing() {
    let provider = ProviderConfig {
        base_url: Some("https://a.test".to_owned()),
        api_key_env: Some("A".to_owned()),
        api_key_secret: Some("b".to_owned()),
        ..ProviderConfig::default()
    };
    let mut providers = BTreeMap::from([("acme".to_owned(), provider)]);

    let error = endpoint_for(
        ("acme", None),
        &mut providers,
        &BTreeMap::new(),
        false,
        &BTreeSet::new(),
    )
    .expect_err("ambiguous");

    assert!(error.problem().contains("ambiguous"), "{error}");
}
