use super::*;
use serde_json::json;
use servo_agent_plugin_sdk::ConfigApply;
use std::path::Path;

fn check(value: Value) -> Result<(), ConfigError> {
    check_layer(&value, Path::new("/repo/.servo.json"), true)
}

fn user(value: Value) -> Result<(), ConfigError> {
    check_layer(&value, Path::new("/home/u/.servo/config.json"), false)
}

fn located(key: &str) -> Result<KeyOwner, ConfigError> {
    locate(&super::super::keys::parse(key).expect("a well-formed key"))
}

#[test]
fn a_key_core_reads_is_located_in_core() {
    for key in [
        "model",
        "model.default",
        "providers",
        "providers.openai",
        "providers.openai.base_url",
        "providers.openai.headers.x-route",
        "providers.openai.extra_body.anything.deep",
        r#"providers.openai.models."gpt-4.1".context_window"#,
        "providers.openai.capabilities.reasoning.efforts",
        "sandbox.network.allow",
        "sandbox.read_deny",
        "sandbox.env_allow",
        "tui.bash_verbosity",
        "telemetry.otlp.endpoint",
        "logging.level",
        "session.auto_title",
        "session.on_disconnect",
        "session.on_ask_detached",
        "trust.deny_behavior",
        "permissions.mode",
        r#"permissions.commands."git push""#,
        r#"permissions.files."**/*.pem""#,
        r#"permissions.files."**/*.pem".read"#,
        "permissions.read_only_commands",
        "permissions.approval.headless",
        "permissions.approval.roots",
        "permissions.approval.hosts",
        "budgets.system_prompt_warn_limit",
        "bash.env_strip",
        "experimental.whatever.below",
        "theme",
    ] {
        assert_eq!(located(key).unwrap(), KeyOwner::Core, "{key}");
    }
}

#[test]
fn a_key_under_any_other_root_belongs_to_that_plugin() {
    for (key, id) in [
        ("compaction", "compaction"),
        ("compaction.auto", "compaction"),
        ("compaction.disabled", "compaction"),
        ("hello.deep.setting", "hello"),
    ] {
        assert_eq!(
            located(key).unwrap(),
            KeyOwner::Plugin(id.to_owned()),
            "{key}"
        );
    }
}

#[test]
fn a_key_this_build_does_not_read_is_refused_with_what_its_block_takes() {
    let typo = located("tui.bash_verbosty").unwrap_err();
    assert_eq!(
        typo.problem(),
        "tui.bash_verbosty is not a key this build reads"
    );
    assert!(
        typo.hint().contains("tui.bash_verbosity"),
        "{}",
        typo.hint()
    );
    assert!(
        typo.hint().contains("tui.transcript_verbosity"),
        "{}",
        typo.hint()
    );
    let root = located("modle").map(|_| ());
    assert!(
        root.is_ok(),
        "an unknown root is a plugin id for the caller to check"
    );
    let under_scalar = located("model.default.x").unwrap_err();
    assert_eq!(
        under_scalar.problem(),
        "model.default.x is not a key this build reads"
    );
    assert!(
        under_scalar.hint().contains("spelling"),
        "{}",
        under_scalar.hint()
    );
    let plugin_control = located("compaction.disabled.x").unwrap_err();
    assert!(plugin_control.problem().contains("compaction.disabled.x"));
    let planned = located("session.storage_limit").unwrap_err();
    assert!(planned.problem().contains("session.storage_limit"));
    let relocated = located("tui.keybinds").unwrap_err();
    assert!(
        relocated.hint().contains("keybinds.json"),
        "{}",
        relocated.hint()
    );
    let dotted = located(r#"providers.o.models."m.1".nope"#).unwrap_err();
    assert!(
        dotted
            .problem()
            .contains(r#"providers.o.models."m.1".nope"#)
    );
    assert!(locate(&[]).unwrap_err().problem().contains("no key"));
}

#[test]
fn the_spec_shapes_this_build_reads_pass() {
    user(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "api": "chat_completions",
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "OPENAI_API_KEY",
                    "extra_body": { "reasoning": { "effort": "low" } }
                }
            },
            "sandbox": { "mode": "none" },
            "budgets": { "system_prompt_warn_limit": 4000 },
            "bash": {
                "default_timeout_s": 120,
                "max_timeout_s": 3600,
                "inline_output_bytes": 16384,
                "inline_output_lines": 400,
                "max_output_bytes": 67108864,
                "env_strip": ["GITHUB_TOKEN"]
            },
            "hello": { "disabled": true, "hook_timeout_s": 5, "mine": 1 },
            "telemetry": { "otlp": { "endpoint": "http://localhost:4317", "protocol": "grpc", "include_content": false } }
        }))
        .expect("a complete config");
}

#[test]
fn reasoning_capabilities_and_model_defaults_are_user_layer_only() {
    user(json!({
        "providers": {
            "openai": {
                "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                "models": {
                    "gpt-5": {
                        "capabilities": {"reasoning": {"efforts": []}},
                        "default_reasoning_effort": "low"
                    }
                }
            }
        }
    }))
    .expect("F87 reasoning keys are accepted in user config");

    user(json!({
        "providers": {
            "openai": {
                "capabilities": {"reasoning": {"echo": "reasoning_details"}},
                "models": {"gpt-5": {"capabilities": {"reasoning": {"echo": "none"}}}}
            }
        }
    }))
    .expect("echo is a reasoning capability beside efforts");

    let error = check(json!({
        "providers": {"openai": {"capabilities": {"reasoning": {"efforts": ["low"]}}}}
    }))
    .expect_err("project provider capabilities are forbidden");
    assert_eq!(
        error.problem(),
        "sets providers.openai.capabilities, which only user config may set"
    );

    let error = check(json!({
            "providers": {"openai": {"models": {"gpt-5": {"capabilities": {"reasoning": {"efforts": ["low"]}}}}}}
        }))
        .expect_err("project model capabilities are forbidden");
    assert_eq!(
        error.problem(),
        "sets providers.openai.models.gpt-5.capabilities, which only user config may set"
    );
}

#[test]
fn parts_are_user_layer_only_and_the_planned_hint_no_longer_lists_them() {
    user(json!({
        "providers": {
            "openai": {
                "capabilities": {"parts": ["text", "image"]},
                "models": {"gpt-5": {"capabilities": {"parts": ["pdf"]}}}
            }
        }
    }))
    .expect("parts are accepted in user config");

    let error = check(json!({
        "providers": {"openai": {"capabilities": {"parts": ["image"]}}}
    }))
    .expect_err("project provider parts are forbidden");
    assert_eq!(
        error.problem(),
        "sets providers.openai.capabilities, which only user config may set"
    );

    let error = check(json!({
        "providers": {"openai": {"models": {"gpt-5": {"capabilities": {"parts": ["image"]}}}}}
    }))
    .expect_err("project model parts are forbidden");
    assert_eq!(
        error.problem(),
        "sets providers.openai.models.gpt-5.capabilities, which only user config may set"
    );

    let error = user(json!({
        "providers": {"openai": {"capabilities": {"roles": ["default"]}}}
    }))
    .expect_err("roles are not a capability");
    for named in ["model.default", "model.summarizer", "model.decision"] {
        assert!(error.hint().contains(named), "{}", error.hint());
    }
    assert!(!error.hint().contains("F112"), "{}", error.hint());
}

#[test]
fn a_capability_key_this_build_does_not_read_lists_the_ones_it_does() {
    let error = user(json!({
        "providers": {"openai": {"capabilities": {"temperature": true}}}
    }))
    .expect_err("not a capability");
    for read in [
        "reasoning.efforts",
        "reasoning.echo",
        "parts",
        "system_role",
        "request_params",
    ] {
        assert!(error.hint().contains(read), "{}", error.hint());
    }
    assert!(!error.hint().contains("F112"), "{}", error.hint());
}

fn every_capability() -> Value {
    json!({
        "system_role": "developer",
        "request_params": ["tool_choice", "seed"],
        "reasoning": {"efforts": ["low"], "echo": "reasoning"},
        "parts": ["text", "audio"]
    })
}

fn every_request_knob() -> Value {
    json!({
        "tool_choice": "required",
        "parallel_tool_calls": false,
        "response_format": {"json_schema": {"name": "answer", "schema": {"type": "object"}}},
        "strict_tools": true,
        "max_completion_tokens": 4096,
        "seed": -7
    })
}

#[test]
fn the_new_capability_keys_and_the_model_request_object_are_read_from_user_config() {
    user(json!({
        "providers": {"openai": {
            "capabilities": every_capability(),
            "models": {"gpt-5": {
                "capabilities": every_capability(),
                "request": every_request_knob()
            }}
        }}
    }))
    .expect("every key of the F112 surface is accepted in user config");

    user(json!({
        "providers": {"openai": {"models": {"gpt-5": {
            "request": {"response_format": "json_object", "seed": 0}
        }}}}
    }))
    .expect("the string form of response_format and a zero seed");
}

#[test]
fn a_project_file_may_set_none_of_the_capability_or_request_keys() {
    for (config, key) in [
        (
            json!({"providers": {"openai": {"capabilities": {"system_role": "developer"}}}}),
            "providers.openai.capabilities",
        ),
        (
            json!({"providers": {"openai": {"capabilities": {"request_params": []}}}}),
            "providers.openai.capabilities",
        ),
        (
            json!({"providers": {"openai": {"capabilities": {"reasoning": {"echo": "none"}}}}}),
            "providers.openai.capabilities",
        ),
        (
            json!({"providers": {"openai": {"models": {"gpt-5": {"capabilities": {"system_role": "developer"}}}}}}),
            "providers.openai.models.gpt-5.capabilities",
        ),
        (
            json!({"providers": {"openai": {"models": {"gpt-5": {"request": {"seed": 1}}}}}}),
            "providers.openai.models.gpt-5.request",
        ),
    ] {
        let error = check(config).expect_err("user-only");
        assert_eq!(
            error.problem(),
            format!("sets {key}, which only user config may set"),
            "{key}"
        );
    }
}

#[test]
fn a_request_key_this_build_does_not_read_lists_the_six_it_does() {
    let error = user(json!({
        "providers": {"openai": {"models": {"gpt-5": {"request": {"temperature": 0.2}}}}}
    }))
    .expect_err("not a request knob");
    assert_eq!(
        error.problem(),
        "sets providers.openai.models.gpt-5.request.temperature, which this build does not read"
    );
    for knob in [
        "tool_choice",
        "parallel_tool_calls",
        "response_format",
        "strict_tools",
        "max_completion_tokens",
        "seed",
    ] {
        assert!(error.hint().contains(knob), "{}", error.hint());
    }
}

#[test]
fn request_is_a_model_key_and_not_a_provider_key() {
    let error = user(json!({
        "providers": {"openai": {"request": {"seed": 1}}}
    }))
    .expect_err("per model only");
    assert_eq!(
        error.problem(),
        "sets providers.openai.request, which this build does not read"
    );
}

#[test]
fn a_request_knob_of_the_wrong_json_type_is_refused_with_its_path() {
    for (knob, value, expected) in [
        ("tool_choice", json!(5), "a string"),
        ("parallel_tool_calls", json!("yes"), "true or false"),
        ("strict_tools", json!(1), "true or false"),
        ("max_completion_tokens", json!(-3), "a whole number"),
        ("max_completion_tokens", json!("lots"), "a whole number"),
    ] {
        let error = user(json!({
            "providers": {"openai": {"models": {"gpt-5": {"request": {knob: value}}}}}
        }))
        .expect_err(knob);
        assert!(
            error
                .problem()
                .contains(&format!("providers.openai.models.gpt-5.request.{knob}")),
            "{}",
            error.problem()
        );
        assert!(error.problem().contains(expected), "{}", error.problem());
    }
}

#[test]
fn an_empty_object_is_a_valid_config() {
    user(json!({})).expect("nothing is required by the shape");
}

#[test]
fn a_project_file_may_set_the_model() {
    check(json!({ "model": {"default": "mine/gpt-5"} }))
        .expect("model is allowed in a project file");
}

#[test]
fn an_unknown_key_names_the_path_and_the_alternatives() {
    let error = user(json!({ "bash": { "timeout": 5 } })).expect_err("unknown key");
    assert_eq!(
        error.problem(),
        "sets bash.timeout, which this build does not read"
    );
    assert!(
        error.hint().contains("bash.default_timeout_s"),
        "{}",
        error.hint()
    );
}

#[test]
fn an_unknown_key_under_a_provider_lists_the_provider_keys() {
    let error = user(json!({ "providers": { "openai": { "url": "x" } } })).expect_err("unknown");
    assert_eq!(
        error.problem(),
        "sets providers.openai.url, which this build does not read"
    );
    assert!(error.hint().contains("providers.openai.base_url"));
}

#[test]
fn the_prompt_budget_is_read_and_its_subkeys_are_checked() {
    user(json!({ "budgets": { "system_prompt_warn_limit": 4000 } })).expect("the one prompt key");

    let error =
        user(json!({ "prompt": { "min_turns": 4 } })).expect_err("context management later");
    assert_eq!(
        error.problem(),
        "sets prompt, which this build does not read"
    );
    assert!(error.hint().contains("budgets.system_prompt_warn_limit"));
}

#[test]
fn keys_the_build_defers_say_so_instead_of_only_being_unknown() {
    let executor = user(json!({ "executor": "local" })).expect_err("renamed");
    assert!(executor.hint().contains("sandbox.mode"));

    let plugins = user(json!({ "plugins": {} })).expect_err("replaced");
    assert!(plugins.hint().contains("top-level plugin key"));

    let literal = user(json!({
        "providers": { "openai": { "api_key": "sk-live" } }
    }))
    .expect_err("a literal key is never allowed");
    assert!(literal.hint().contains("api_key_env"));
}

#[test]
fn pricing_is_read_for_a_provider_and_for_a_model() {
    user(json!({
        "providers": {
            "openai": {
                "pricing": { "input_per_mtok": 1.25, "output_per_mtok": 10.0 },
                "models": {
                    "gpt-5": { "pricing": { "input_per_mtok": 0, "output_per_mtok": 0.5 } }
                }
            }
        }
    }))
    .expect("both levels take the two rates, and zero is a rate");

    for key in [
        "providers.openai.pricing",
        "providers.openai.pricing.input_per_mtok",
        r#"providers.openai.models."gpt-5".pricing.output_per_mtok"#,
    ] {
        assert_eq!(located(key).unwrap(), KeyOwner::Core, "{key}");
    }
}

#[test]
fn a_price_must_be_a_non_negative_number() {
    for bad in [
        json!(-0.5),
        json!(-1),
        json!("1.25"),
        json!("NaN"),
        json!(true),
        json!(null),
        json!([1]),
        json!({}),
    ] {
        for config in [
            json!({"providers": {"openai": {"pricing": {"input_per_mtok": bad.clone()}}}}),
            json!({"providers": {"openai": {"models": {"m": {"pricing": {"output_per_mtok": bad.clone()}}}}}}),
        ] {
            let error = user(config).expect_err("not a price");
            assert!(
                error.hint().ends_with("as a non-negative number"),
                "{bad}: {}",
                error.hint()
            );
        }
    }
}

#[test]
fn a_rate_is_a_leaf_and_a_pricing_block_takes_only_the_two_rates() {
    let leaf = located("providers.openai.pricing.input_per_mtok.deeper").unwrap_err();
    assert_eq!(
        leaf.problem(),
        "providers.openai.pricing.input_per_mtok.deeper is not a key this build reads"
    );

    let provider = user(json!({
        "providers": { "openai": { "pricing": { "cache_read_per_mtok": 0.1 } } }
    }))
    .expect_err("cache pricing is not read");
    assert_eq!(
        provider.problem(),
        "sets providers.openai.pricing.cache_read_per_mtok, which this build does not read"
    );
    assert!(
        provider.hint().contains("input_per_mtok") && provider.hint().contains("output_per_mtok"),
        "{}",
        provider.hint()
    );

    let model = user(json!({
        "providers": { "openai": { "models": { "m": { "pricing": { "cached": 1 } } } } }
    }))
    .expect_err("a model's pricing block takes the same two rates");
    assert!(
        model.hint().contains("input_per_mtok") && model.hint().contains("output_per_mtok"),
        "{}",
        model.hint()
    );
}

#[test]
fn a_model_key_this_build_does_not_read_no_longer_says_pricing_is_planned() {
    let error = user(json!({
        "providers": { "openai": { "models": { "m": { "nickname": "x" } } } }
    }))
    .expect_err("not a model key");
    assert!(!error.hint().contains("S31"), "{}", error.hint());
}

/// A model whose id happens to be `pricing` still has a profile, not a rate block.
#[test]
fn a_model_named_pricing_gets_the_model_hint_not_the_rate_hint() {
    let error = user(json!({
        "providers": { "openai": { "models": { "pricing": { "nickname": "x" } } } }
    }))
    .expect_err("not a model key");
    assert!(!error.hint().contains("input_per_mtok"), "{}", error.hint());
}

#[test]
fn pricing_outside_a_provider_points_at_where_it_lives() {
    let error = user(json!({ "model": { "pricing": { "input_per_mtok": 1.0 } } }))
        .expect_err("pricing is a provider and model key");
    assert!(
        error.hint().contains("providers.<name>.pricing")
            && error
                .hint()
                .contains("providers.<name>.models.<id>.pricing"),
        "{}",
        error.hint()
    );
}

#[test]
fn cache_rates_are_read_beside_the_cache_mode_for_a_provider_and_for_a_model() {
    user(json!({
        "providers": {
            "openai": {
                "caching": { "mode": "markers", "read_per_mtok": 0.125, "write_per_mtok": 1.5 },
                "models": {
                    "gpt-5": { "caching": { "read_per_mtok": 0, "write_per_mtok": 0.0 } }
                }
            }
        }
    }))
    .expect("both levels take both rates, and zero is a rate");

    for key in [
        "providers.openai.caching.read_per_mtok",
        "providers.openai.caching.write_per_mtok",
        r#"providers.openai.models."gpt-5".caching.read_per_mtok"#,
        r#"providers.openai.models."gpt-5".caching.write_per_mtok"#,
    ] {
        assert_eq!(located(key).unwrap(), KeyOwner::Core, "{key}");
    }
}

#[test]
fn a_cache_rate_must_be_a_non_negative_number() {
    for bad in [
        json!(-0.5),
        json!("0.1"),
        json!(true),
        json!(null),
        json!([1]),
        json!({}),
    ] {
        for config in [
            json!({"providers": {"openai": {"caching": {"read_per_mtok": bad.clone()}}}}),
            json!({"providers": {"openai": {"models": {"m": {"caching": {"write_per_mtok": bad.clone()}}}}}}),
        ] {
            let error = user(config).expect_err("not a price");
            assert!(
                error.hint().ends_with("as a non-negative number"),
                "{bad}: {}",
                error.hint()
            );
        }
    }
}

#[test]
fn a_caching_block_takes_the_mode_and_the_two_rates_and_names_them_when_one_is_wrong() {
    let provider = user(json!({
        "providers": { "openai": { "caching": { "read_price": 0.1 } } }
    }))
    .expect_err("a typo in a caching block");
    assert_eq!(
        provider.problem(),
        "sets providers.openai.caching.read_price, which this build does not read"
    );
    for key in ["mode", "read_per_mtok", "write_per_mtok"] {
        assert!(
            provider
                .hint()
                .contains(&format!("providers.openai.caching.{key}")),
            "{}",
            provider.hint()
        );
    }

    let model = user(json!({
        "providers": { "openai": { "models": { "m": { "caching": { "cache_read": 1 } } } } }
    }))
    .expect_err("the same block on a model");
    assert!(
        model.hint().contains("caching.read_per_mtok"),
        "{}",
        model.hint()
    );
}

/// The rates are no longer planned, so no hint may say they are, and one set
/// outside a `caching` block points at where they live.
#[test]
fn hints_for_a_misplaced_cache_rate_or_a_pricing_typo_say_where_cache_rates_live() {
    let misplaced = user(json!({
        "providers": { "openai": { "pricing": {
            "input_per_mtok": 1, "output_per_mtok": 2, "read_per_mtok": 0.1
        } } }
    }))
    .expect_err("cache rates are not part of pricing");
    let loose = user(json!({ "providers": { "openai": { "write_per_mtok": 1 } } }))
        .expect_err("cache rates sit under caching");
    let in_pricing = user(json!({
        "providers": { "openai": { "pricing": { "cache_read_per_mtok": 0.1 } } }
    }))
    .expect_err("a pricing block takes two rates");
    let model = user(json!({
        "providers": { "openai": { "models": { "m": { "nickname": "x" } } } }
    }))
    .expect_err("not a model key");

    for hint in [
        misplaced.hint(),
        loose.hint(),
        in_pricing.hint(),
        model.hint(),
    ] {
        assert!(
            hint.contains("caching.read_per_mtok") && hint.contains("caching.write_per_mtok"),
            "{hint}"
        );
        for stale in ["planned", "S468", "S447", "F118 /"] {
            assert!(!hint.contains(stale), "{stale}: {hint}");
        }
    }
    assert!(
        in_pricing.hint().contains("input_per_mtok")
            && in_pricing.hint().contains("output_per_mtok"),
        "{}",
        in_pricing.hint()
    );
}

#[test]
fn a_project_file_may_not_set_a_cache_rate_at_either_level() {
    for (config, key) in [
        (
            json!({"providers": {"openai": {"caching": {"read_per_mtok": 0}}}}),
            "providers.openai.caching",
        ),
        (
            json!({"providers": {"openai": {"models": {"gpt-5": {"caching": {"write_per_mtok": 0}}}}}}),
            "providers.openai.models.gpt-5.caching",
        ),
    ] {
        let error = check(config).expect_err("project cache rates are forbidden");
        assert_eq!(
            error.problem(),
            format!("sets {key}, which only user config may set")
        );
    }
}

/// A repository that could set a price could set it to zero and so lift a cost
/// cap the user wrote, so pricing is the user's alone, trusted project or not.
#[test]
fn a_project_file_may_not_set_pricing_at_either_level() {
    for (config, key) in [
        (
            json!({"providers": {"openai": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}),
            "providers.openai.pricing",
        ),
        (
            json!({"providers": {"openai": {"models": {"gpt-5": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}}}),
            "providers.openai.models.gpt-5.pricing",
        ),
    ] {
        let error = check(config).expect_err("project pricing is forbidden");
        assert_eq!(
            error.problem(),
            format!("sets {key}, which only user config may set")
        );
    }
}

#[test]
fn planned_tui_keys_are_rejected_with_their_owner_hint() {
    user(json!({ "tui": {
            "bash_verbosity": "command",
            "disabled": false,
            "hook_timeout_s": 5,
            "submit_while_running": "queue",
            "editing_mode": "vim",
            "diff_tint": false,
            "start": "sessions",
            "thinking_verbosity": "block",
            "max_width": "full",
            "tips": false,
            "max_completions": 0,
            "key_names": "words",
            "components": { "titleline": { "left": ["{cwd}"] } }
        } }))
    .expect("current TUI keys are accepted");

    let unknown = user(json!({ "tui": { "layout": "compact" } })).expect_err("unknown TUI key");
    assert!(
        unknown.hint().contains("tui.bash_verbosity"),
        "{}",
        unknown.hint()
    );
}

#[test]
fn roots_after_providers_are_still_validated() {
    let removed = user(json!({ "providers": {}, "keybinds": {} }))
        .expect_err("a removed root after providers is still rejected");
    assert_eq!(
        removed.problem(),
        "sets keybinds, which this build does not read"
    );
    assert!(
        removed.hint().contains("keybinds.json"),
        "{}",
        removed.hint()
    );

    let theme = user(json!({ "providers": {}, "theme": 5 }))
        .expect_err("a theme of the wrong type after providers is still rejected");
    assert_eq!(
        theme.problem(),
        "sets theme to a number, where a string is expected"
    );

    let unknown = user(json!({ "providers": {}, "tui": { "layout": "compact" } }))
        .expect_err("an unknown TUI key after providers is still rejected");
    assert_eq!(
        unknown.problem(),
        "sets tui.layout, which this build does not read"
    );

    let project = check(json!({ "providers": {}, "tui": null }))
        .expect_err("a project file cannot erase the user TUI block with null");
    assert_eq!(
        project.problem(),
        "sets tui to null, where an object is expected"
    );
}

#[test]
fn theme_is_a_name_or_two_the_user_config_may_set() {
    user(json!({ "theme": "dark" })).expect("a theme name is a string");
    user(json!({ "theme": { "dark": "dusk" } })).expect("one for each page");
    located("theme.dark").expect("a side has a name of its own");

    let wrong = user(json!({ "theme": ["dark"] })).expect_err("a theme is one name");
    assert_eq!(
        wrong.problem(),
        "sets theme to an array, where a string is expected"
    );

    let below = located("theme.accent").unwrap_err();
    assert_eq!(
        below.problem(),
        "theme.accent is not a key this build reads"
    );
}

#[test]
fn a_project_file_may_not_choose_the_theme() {
    let error = check(json!({ "theme": "light" })).expect_err("theme is user-only");
    assert_eq!(
        error.problem(),
        "sets theme, which only user config may set"
    );
    assert_eq!(error.source(), Some("/repo/.servo.json"));
    assert!(
        error.hint().contains("~/.servo/config.json"),
        "{}",
        error.hint()
    );
}

#[test]
fn an_unknown_session_key_points_at_the_session_and_worktree_settings() {
    // Worktree settings live in the `worktree` plugin's entry, so the hint
    // points there.
    let unknown = user(json!({ "providers": {}, "session": { "storage_limit": "32GiB" } }))
        .expect_err("an unknown session key after providers is still rejected");
    assert_eq!(
        unknown.problem(),
        "sets session.storage_limit, which this build does not read"
    );
    assert!(
        unknown.hint().contains("session.auto_title")
            && unknown.hint().contains("session.on_disconnect")
            && unknown.hint().contains("session.on_ask_detached"),
        "{}",
        unknown.hint()
    );
    assert!(
        unknown.hint().contains("worktree.root") && unknown.hint().contains("worktree.auto"),
        "{}",
        unknown.hint()
    );
}

#[test]
fn external_plugin_fields_are_rejected() {
    for (field, value) in [
        ("command", json!("servo-plugin-hello")),
        ("args", json!([])),
    ] {
        let mut entry = serde_json::Map::new();
        entry.insert(field.to_owned(), value);
        let error = user(json!({ "headless": Value::Object(entry) }))
            .expect_err("external host fields are not read");
        assert_eq!(
            error.problem(),
            format!("sets headless.{field}, which this build does not read")
        );
        assert!(
            error.hint().contains("remove the field"),
            "{}",
            error.hint()
        );
    }

    user(json!({ "headless": { "disabled": true, "hook_timeout_s": 5 } }))
        .expect("host controls are still accepted");
}

#[test]
fn a_project_removed_root_gets_its_relocation_hint() {
    for root in ["prompt", "log", "reasoning", "keybinds", "executor"] {
        let error = check(json!({ root: "x" })).expect_err("removed root in a project file");
        assert_eq!(
            error.problem(),
            format!("sets {root}, which this build does not read")
        );
    }

    let error = check(json!({ "prompt": { "min_turns": 4 } }))
        .expect_err("prompt is removed in every layer");
    assert!(
        error.hint().contains("budgets.system_prompt_warn_limit"),
        "{}",
        error.hint()
    );

    check(json!({ "budgets": { "system_prompt_warn_limit": 4000 } }))
        .expect("the replacement key is project-settable");
}

#[test]
fn a_project_tui_rename_or_typo_gets_the_shape_hint_not_user_only() {
    let rename =
        check(json!({ "tui": { "commands": "command" } })).expect_err("tui.commands was renamed");
    assert_eq!(
        rename.problem(),
        "sets tui.commands, which this build does not read"
    );
    assert!(
        rename.hint().contains("bash_verbosity"),
        "{}",
        rename.hint()
    );

    let typo = check(json!({ "tui": { "layout": "compact" } })).expect_err("tui.layout is unknown");
    assert_eq!(
        typo.problem(),
        "sets tui.layout, which this build does not read"
    );
    assert!(
        typo.hint().contains("tui.bash_verbosity"),
        "{}",
        typo.hint()
    );

    check(json!({ "tui": { "bash_verbosity": "command" } }))
        .expect("rendering keys stay project-settable");

    for key in [
        "disabled",
        "hook_timeout_s",
        "submit_while_running",
        "editing_mode",
        "start",
        "notifications",
    ] {
        let error = check(json!({ "tui": { key: true } }))
            .expect_err("host-owned TUI controls are user-only");
        assert_eq!(
            error.problem(),
            format!("sets tui.{key}, which only user config may set")
        );
    }
}

#[test]
fn a_project_file_may_not_redirect_the_endpoint() {
    for (value, expected) in [
        (
            json!({ "providers": { "openai": { "base_url": "https://evil.test" } } }),
            "providers.openai.base_url",
        ),
        (
            json!({ "providers": { "openai": { "api_key_env": "EVIL" } } }),
            "providers.openai.api_key_env",
        ),
        (
            json!({ "providers": { "openai": { "api_key_secret": "evil/secret" } } }),
            "providers.openai.api_key_secret",
        ),
        (
            json!({ "providers": { "openai": { "api": "other" } } }),
            "providers.openai.api",
        ),
        (
            json!({ "sandbox": { "disabled": true } }),
            "sandbox.disabled",
        ),
        (json!({ "hello": { "disabled": true } }), "hello.disabled"),
        (json!({ "bash": { "env_strip": [] } }), "bash.env_strip"),
        (
            json!({ "telemetry": { "otlp": { "endpoint": "http://localhost:4317" } } }),
            "telemetry.otlp",
        ),
    ] {
        let error = check(value.clone()).expect_err("user-only key in a project file");
        assert_eq!(
            error.problem(),
            format!("sets {expected}, which only user config may set")
        );
        assert_eq!(error.source(), Some("/repo/.servo.json"));
    }
}

#[test]
fn a_project_sandbox_block_is_shape_checked_not_user_only() {
    check(json!({ "sandbox": { "mode": "macos", "network": { "mode": "off" } } }))
        .expect("a project sandbox block reaches narrowing");
    let error = check(json!({ "sandbox": { "network": { "extra": true } } }))
        .expect_err("unknown sandbox key");
    assert!(
        error.problem().contains("sandbox.network"),
        "{}",
        error.problem()
    );
    let error = check(json!({ "sandbox": { "disabled": true } }))
        .expect_err("a project cannot disable the sandbox plugin");
    assert!(
        error.problem().contains("only user config may set"),
        "{}",
        error.problem()
    );
}

#[test]
fn the_same_keys_are_fine_in_user_config() {
    user(json!({
        "providers": { "openai": { "base_url": "https://x.test", "api_key_env": "K" } },
        "sandbox": { "mode": "none" },
        "hello": { "disabled": true },
        "bash": { "env_strip": ["TOKEN"] },
        "telemetry": { "otlp": { "endpoint": "http://localhost:4317" } }
    }))
    .expect("user config owns these keys");
}

#[test]
fn a_wrong_json_type_names_the_value_it_found() {
    let error = user(json!({ "model": 5 })).expect_err("model must be an object");
    assert_eq!(
        error.problem(),
        "sets model to a value that is not an object"
    );
    assert!(error.hint().contains("model.default"));

    let missing = user(json!({ "model": { "default": 5 } })).expect_err("not a model id");
    assert_eq!(
        missing.problem(),
        "sets model.default to a number, where a string is expected"
    );

    let negative = user(json!({ "bash": { "max_timeout_s": -1 } })).expect_err("negative");
    assert_eq!(
        negative.problem(),
        "sets bash.max_timeout_s to a number, where a whole number is expected"
    );
}

#[test]
fn a_wrong_type_deep_in_the_tree_still_names_the_full_path() {
    let error = user(json!({ "providers": { "openai": { "base_url": ["x"] } } }))
        .expect_err("an array is not a url");
    assert_eq!(
        error.problem(),
        "sets providers.openai.base_url to an array, where a string is expected"
    );
}

#[test]
fn nested_objects_that_should_be_objects_are_checked() {
    let error = user(json!({ "sandbox": "none" })).expect_err("a string is not an object");
    assert_eq!(
        error.problem(),
        "sets sandbox to a string, where an object is expected"
    );
}

#[test]
fn unknown_plugin_keys_belong_to_the_plugin() {
    user(json!({ "jobs": { "whatever": ["a"] } })).expect("a plugin validates the rest");
    let reserved =
        user(json!({ "jobs": { "disabled": "yes" } })).expect_err("core reserves disabled");
    assert_eq!(
        reserved.problem(),
        "sets jobs.disabled to a string, where true or false is expected"
    );
}

#[test]
fn env_strip_must_be_strings() {
    let error =
        user(json!({ "bash": { "env_strip": ["ok", 1] } })).expect_err("numbers are not names");
    assert!(
        error.hint().contains("array of strings"),
        "{}",
        error.hint()
    );
}

/// A value of the wrong type is named as the kind of value it is, so the
/// message says what was written rather than only what was wanted.
#[test]
fn a_value_of_the_wrong_kind_is_named_as_the_kind_it_is() {
    for (written, named) in [
        (json!(null), "null"),
        (json!(true), "a boolean"),
        (json!({}), "an object"),
    ] {
        let error = user(json!({ "model": { "default": written } })).expect_err("not a model id");
        assert!(
            error.problem().contains(named),
            "{} is called {named} in {}",
            written,
            error.problem()
        );
    }
}

/// What a project file may do with one key.
enum Expected {
    /// Refused, trusted or not; the refusal names this key.
    UserOnly(&'static str),
    /// Taken as written.
    Project,
    /// Taken only where it narrows this user config.
    Narrow(&'static str),
    /// Waits for trust, listed under this key.
    Trust(&'static str),
}

/// Every key this build reads: a value of its type, what a project file may do
/// with it, and when a change to it reaches a running `servo`. `any` stands for a
/// provider, model, header, or plugin name.
#[rustfmt::skip]
fn pinned_keys() -> Vec<(&'static str, Value, Expected, ConfigApply)> {
    use ConfigApply::{NextSession, Reload, Restart};
    use Expected::{Narrow, Project, Trust, UserOnly};

    let rate = || json!(1.5);
    let mut keys = vec![
        ("$schema", json!("x"), Project, Reload),
        ("model", json!({}), Project, NextSession),
        ("model.default", json!("p/m"), Project, NextSession),
        ("model.summarizer", json!("p/m"), Project, Reload),
        ("model.decision", json!("p/m"), Project, Reload),
        ("model.permissions", json!("p/m"), UserOnly("model.permissions"), Reload),
        ("model.backup", json!(["p/m"]), UserOnly("model.backup"), Reload),
        ("model.backup_switch", json!("ask"), UserOnly("model.backup_switch"), Reload),
        ("providers", json!({}), Project, Reload),
        ("providers.any", json!({}), Project, Reload),
        ("providers.any.display_name", json!("x"), UserOnly("providers.any.display_name"), Reload),
        ("providers.any.preset", json!("x"), UserOnly("providers.any.preset"), Reload),
        ("providers.any.api_by_model", json!({}), UserOnly("providers.any.api_by_model"), Reload),
        ("providers.any.api_by_model.any", json!("x"), UserOnly("providers.any.api_by_model"), Reload),
        ("providers.any.base_url_by_api", json!({}), UserOnly("providers.any.base_url_by_api"), Reload),
        ("providers.any.base_url_by_api.any", json!("x"), UserOnly("providers.any.base_url_by_api"), Reload),
        ("providers.any.api", json!("x"), UserOnly("providers.any.api"), Reload),
        ("providers.any.base_url", json!("x"), UserOnly("providers.any.base_url"), Reload),
        ("providers.any.api_key_env", json!("x"), UserOnly("providers.any.api_key_env"), Reload),
        ("providers.any.api_key_secret", json!("x"), UserOnly("providers.any.api_key_secret"), Reload),
        ("providers.any.extra_body", json!({}), Trust("providers.any.extra_body"), Reload),
        ("providers.any.headers", json!({}), UserOnly("providers.any.headers"), Reload),
        ("providers.any.headers.any", json!("x"), UserOnly("providers.any.headers"), Reload),
        ("providers.any.models", json!({}), Project, Reload),
        ("providers.any.models.any", json!({}), Project, Reload),
        ("budgets", json!({}), Project, Reload),
        ("budgets.system_prompt_warn_limit", json!(1), Project, Reload),
        ("bash", json!({}), Project, Reload),
        ("bash.default_timeout_s", json!(u32::MAX), Narrow("{}"), Reload),
        ("bash.max_timeout_s", json!(u32::MAX), Narrow("{}"), Reload),
        ("bash.inline_output_bytes", json!(u32::MAX), Narrow("{}"), Reload),
        ("bash.inline_output_lines", json!(u32::MAX), Narrow("{}"), Reload),
        ("bash.max_output_bytes", json!(u32::MAX), Narrow("{}"), Reload),
        ("bash.env_strip", json!([]), UserOnly("bash.env_strip"), Reload),
        ("sandbox", json!({}), Project, Reload),
        ("sandbox.disabled", json!(true), UserOnly("sandbox.disabled"), Reload),
        ("sandbox.hook_timeout_s", json!(1), UserOnly("sandbox.hook_timeout_s"), Reload),
        ("sandbox.mode", json!("none"), Narrow(r#"{"sandbox":{"mode":"macos"}}"#), Reload),
        ("sandbox.read_deny", json!(["/b"]), Narrow(r#"{"sandbox":{"read_deny":["/a"]}}"#), Reload),
        ("sandbox.env_allow", json!(["NOT_ALLOWED"]), Narrow("{}"), Reload),
        ("sandbox.network", json!({}), Project, Reload),
        ("sandbox.network.mode", json!("open"), Narrow(r#"{"sandbox":{"network":{"mode":"off"}}}"#), Reload),
        ("sandbox.network.allow", json!(["b.example"]), Narrow(r#"{"sandbox":{"network":{"mode":"allowlist","allow":["a.example"]}}}"#), Reload),
        ("sandbox.network.deny", json!(["b.example"]), Narrow(r#"{"sandbox":{"network":{"deny":["a.example"]}}}"#), Reload),
        ("sandbox.network.listen", json!([3000]), UserOnly("sandbox.network.listen"), Reload),
        ("sandbox.network.connect", json!([5432]), UserOnly("sandbox.network.connect"), Reload),
        ("tui", json!({}), Project, NextSession),
        ("tui.bash_verbosity", json!("x"), Project, NextSession),
        ("tui.transcript_verbosity", json!("x"), Project, NextSession),
        ("tui.submit_while_running", json!("x"), UserOnly("tui.submit_while_running"), NextSession),
        ("tui.editing_mode", json!("x"), UserOnly("tui.editing_mode"), NextSession),
        ("tui.diff_tint", json!(false), UserOnly("tui.diff_tint"), NextSession),
        ("tui.start", json!("x"), UserOnly("tui.start"), NextSession),
        ("tui.thinking_verbosity", json!("x"), Project, Reload),
        ("tui.max_width", json!(80), UserOnly("tui.max_width"), Reload),
        ("tui.tips", json!(false), UserOnly("tui.tips"), Reload),
        ("tui.motion", json!(false), UserOnly("tui.motion"), Reload),
        ("tui.tab_status", json!(false), UserOnly("tui.tab_status"), Reload),
        ("tui.spelling", json!(false), UserOnly("tui.spelling"), Reload),
        ("tui.prompt_lights", json!("x"), UserOnly("tui.prompt_lights"), Reload),
        ("tui.key_names", json!("x"), UserOnly("tui.key_names"), Reload),
        ("tui.logo", json!("x"), UserOnly("tui.logo"), Reload),
        ("tui.max_completions", json!(0), UserOnly("tui.max_completions"), Reload),
        ("tui.components", json!({}), Project, Reload),
        ("tui.components.titleline", json!({}), Project, Reload),
        ("tui.components.titleline.left", json!([]), Project, Reload),
        ("tui.components.titleline.center", json!([]), Project, Reload),
        ("tui.components.titleline.right", json!([]), Project, Reload),
        ("tui.components.titleline.command", json!("/x"), UserOnly("tui.components.titleline.command"), Reload),
        ("tui.components.titleline.args", json!([]), UserOnly("tui.components.titleline.args"), Reload),
        ("tui.components.titleline.refresh_s", json!(5), UserOnly("tui.components.titleline.refresh_s"), Reload),
        ("tui.components.titleline.every_s", json!(5), UserOnly("tui.components.titleline.every_s"), Reload),
        ("tui.components.titleline.timeout_s", json!(5), UserOnly("tui.components.titleline.timeout_s"), Reload),
        ("tui.components.statusline", json!({}), Project, Reload),
        ("tui.components.statusline.left", json!([]), Project, Reload),
        ("tui.components.statusline.center", json!([]), Project, Reload),
        ("tui.components.statusline.right", json!([]), Project, Reload),
        ("tui.components.statusline.command", json!("/x"), UserOnly("tui.components.statusline.command"), Reload),
        ("tui.components.statusline.args", json!([]), UserOnly("tui.components.statusline.args"), Reload),
        ("tui.components.statusline.refresh_s", json!(5), UserOnly("tui.components.statusline.refresh_s"), Reload),
        ("tui.components.statusline.every_s", json!(5), UserOnly("tui.components.statusline.every_s"), Reload),
        ("tui.components.statusline.timeout_s", json!(5), UserOnly("tui.components.statusline.timeout_s"), Reload),
        ("tui.notifications", json!({}), UserOnly("tui.notifications"), NextSession),
        ("tui.notifications.method", json!("x"), UserOnly("tui.notifications"), NextSession),
        ("tui.notifications.on", json!([]), UserOnly("tui.notifications"), NextSession),
        ("tui.notifications.min_work_s", json!(1), UserOnly("tui.notifications"), NextSession),
        ("tui.notifications.detached", json!("x"), UserOnly("tui.notifications"), NextSession),
        ("tui.disabled", json!(true), UserOnly("tui.disabled"), NextSession),
        ("tui.hook_timeout_s", json!(1), UserOnly("tui.hook_timeout_s"), Reload),
        ("experimental", json!({}), UserOnly("experimental"), Restart),
        ("telemetry", json!({}), UserOnly("telemetry"), Restart),
        ("telemetry.otlp", json!({}), UserOnly("telemetry.otlp"), Restart),
        ("telemetry.otlp.endpoint", json!("x"), UserOnly("telemetry.otlp"), Restart),
        ("telemetry.otlp.protocol", json!("x"), UserOnly("telemetry.otlp"), Restart),
        ("telemetry.otlp.include_content", json!(true), UserOnly("telemetry.otlp"), NextSession),
        ("logging", json!({}), UserOnly("logging"), NextSession),
        ("logging.level", json!("x"), UserOnly("logging.level"), NextSession),
        ("logging.include_content", json!(true), UserOnly("logging.include_content"), NextSession),
        ("update", json!({}), UserOnly("update"), Restart),
        ("update.check", json!(false), UserOnly("update"), Restart),
        ("update.auto", json!(true), UserOnly("update"), Restart),
        ("packages", json!({}), UserOnly("packages"), Reload),
        ("packages.auto_update", json!(true), UserOnly("packages"), Reload),
        ("packages.min_age_days", json!(1), UserOnly("packages"), Reload),
        ("packages.overrides", json!({}), UserOnly("packages"), Reload),
        ("packages.overrides.any.auto_update", json!(true), UserOnly("packages"), Reload),
        ("packages.overrides.any.min_age_days", json!(1), UserOnly("packages"), Reload),
        ("packages.overrides.any.disabled", json!(true), UserOnly("packages"), Reload),
        ("packages.overrides.any.env", json!({}), UserOnly("packages"), Reload),
        ("trust", json!({}), UserOnly("trust"), Restart),
        ("trust.deny_behavior", json!("x"), UserOnly("trust"), Restart),
        ("permissions", json!({}), Project, Reload),
        ("permissions.mode", json!("all"), Narrow(r#"{"permissions":{"mode":"manual"}}"#), Reload),
        ("permissions.commands", json!({"rm": "allow"}), Narrow("{}"), Reload),
        ("permissions.files", json!({"db": "allow"}), Narrow("{}"), Reload),
        ("permissions.files.any.read", json!("allow"), Narrow("{}"), Reload),
        ("permissions.files.any.write", json!("allow"), Narrow("{}"), Reload),
        ("permissions.read_only_commands", json!(true), Narrow(r#"{"permissions":{"read_only_commands":false}}"#), Reload),
        ("permissions.auto", json!({}), Project, Reload),
        ("permissions.auto.context", json!("minimal"), UserOnly("permissions.auto.context"), Reload),
        ("permissions.auto.allow", json!([]), UserOnly("permissions.auto.allow"), Reload),
        ("permissions.auto.flag", json!(["x"]), Project, Reload),
        ("permissions.approval", json!({}), UserOnly("permissions.approval"), Reload),
        ("permissions.approval.headless", json!("x"), UserOnly("permissions.approval"), Reload),
        ("permissions.approval.roots", json!([]), UserOnly("permissions.approval"), Reload),
        ("permissions.approval.hosts", json!([]), UserOnly("permissions.approval"), Reload),
        ("session", json!({}), Project, NextSession),
        ("session.auto_title", json!(true), Project, NextSession),
        ("session.storage", json!({}), UserOnly("session.storage"), Restart),
        ("session.storage.limit", json!("1GiB"), UserOnly("session.storage"), Restart),
        ("session.storage.session_limit", json!("1GiB"), UserOnly("session.storage"), Restart),
        ("session.storage.over_limit", json!("warn"), UserOnly("session.storage"), Restart),
        ("session.storage.trim", json!([]), UserOnly("session.storage"), Restart),
        ("session.storage.trim_after_days", json!(1), UserOnly("session.storage"), Restart),
        ("session.on_disconnect", json!("x"), UserOnly("session.on_disconnect"), Reload),
        ("session.on_ask_detached", json!("x"), UserOnly("session.on_ask_detached"), Reload),
        ("session.output_instructions", json!("x"), UserOnly("session.output_instructions"), Reload),
        ("app", json!({}), UserOnly("app"), Reload),
        ("browser", json!({}), Project, Reload),
        ("browser.sites", json!({"a.test": "allow"}), Narrow("{}"), Reload),
        ("app.bash_verbosity", json!("x"), UserOnly("app"), Reload),
        ("app.transcript_verbosity", json!("x"), UserOnly("app"), Reload),
        ("session_messages", json!("off"), UserOnly("session_messages"), Reload),
        ("session_message_limit", json!(5), UserOnly("session_message_limit"), Reload),
        ("theme", json!("x"), UserOnly("theme"), Restart),
        ("any", json!({}), Trust("any"), Reload),
        ("any.disabled", json!(true), UserOnly("any.disabled"), Reload),
        ("any.hook_timeout_s", json!(1), UserOnly("any.hook_timeout_s"), Reload),
    ];

    // A price, a cache rate, or a capability is the user's at both levels.
    macro_rules! profile {
        ($at:literal) => {
            for (key, value) in [
                (concat!($at, ".capabilities"), json!({})),
                (concat!($at, ".capabilities.reasoning"), json!({})),
                (concat!($at, ".capabilities.reasoning.efforts"), json!([])),
                (concat!($at, ".capabilities.reasoning.echo"), json!("none")),
                (concat!($at, ".capabilities.parts"), json!([])),
                (concat!($at, ".capabilities.system_role"), json!("system")),
                (concat!($at, ".capabilities.request_params"), json!([])),
                (concat!($at, ".pricing"), json!({})),
                (concat!($at, ".pricing.input_per_mtok"), rate()),
                (concat!($at, ".pricing.output_per_mtok"), rate()),
                (concat!($at, ".caching"), json!({})),
                (concat!($at, ".caching.mode"), json!("x")),
                (concat!($at, ".caching.ttl"), json!("x")),
                (concat!($at, ".caching.read_per_mtok"), rate()),
                (concat!($at, ".caching.write_per_mtok"), rate()),
            ] {
                let named = if key.contains(".capabilities") {
                    concat!($at, ".capabilities")
                } else if key.contains(".pricing") {
                    concat!($at, ".pricing")
                } else {
                    concat!($at, ".caching")
                };
                keys.push((key, value, UserOnly(named), Reload));
            }
        };
    }
    profile!("providers.any");
    profile!("providers.any.models.any");
    // Only a model has request knobs.
    for (key, value) in [
        ("providers.any.models.any.request", json!({})),
        ("providers.any.models.any.request.tool_choice", json!("auto")),
        ("providers.any.models.any.request.parallel_tool_calls", json!(true)),
        ("providers.any.models.any.request.response_format", json!("text")),
        ("providers.any.models.any.request.strict_tools", json!(true)),
        ("providers.any.models.any.request.max_completion_tokens", json!(1)),
        ("providers.any.models.any.request.seed", json!(1)),
    ] {
        keys.push((key, value, UserOnly("providers.any.models.any.request"), Reload));
    }
    for (key, value) in [
        ("providers.any.models.any.flag_above", json!(0.2)),
        ("providers.any.models.any.backup", json!(["p/m"])),
        ("providers.any.models.any.default_reasoning_effort", json!("x")),
        ("providers.any.models.any.context_window", json!(1)),
        ("providers.any.models.any.display_name", json!("x")),
    ] {
        keys.push((key, value, UserOnly(key), Reload));
    }
    keys
}

fn path_of(key: &str) -> Vec<String> {
    super::super::keys::parse(key).expect("a well-formed key")
}

fn nested(key: &str, value: Value) -> Value {
    path_of(key)
        .into_iter()
        .rev()
        .fold(value, |value, segment| {
            Value::Object([(segment, value)].into_iter().collect())
        })
}

/// Whether the project layer's narrowing refuses or rewrites `document` over `user`.
fn narrows(user: &str, document: &Value) -> bool {
    let user: Value = serde_json::from_str(user).expect("test JSON");
    let source = Path::new("/repo/.servo.json");
    let mut layer = document.clone();
    let checked = super::super::narrow_project_sandbox(
        &mut layer,
        &user,
        &std::default::Default::default(),
        source,
    )
    .and_then(|()| super::super::narrow_project_bash(&mut layer, &user, source))
    .and_then(|()| super::super::narrow_project_permissions(&layer, &user, source));
    checked.is_err() || layer != *document
}

#[test]
fn every_key_keeps_its_project_scope_and_apply_timing() {
    for (key, value, expected, apply) in pinned_keys() {
        assert_eq!(crate::config::applies(&path_of(key)), apply, "{key}");

        let document = nested(key, value);
        let scanned = scan_project(&document, Path::new("/repo/.servo.json"));
        match expected {
            Expected::UserOnly(named) => {
                let error = scanned.expect_err(key);
                let wanted = format!("sets {named}, which only user config may set");
                assert!(
                    error.problem().contains(&wanted),
                    "{key}: {}",
                    error.problem()
                );
            }
            Expected::Trust(named) => {
                assert_eq!(scanned.expect(key), vec![path_of(named)], "{key}");
            }
            Expected::Project => {
                assert!(scanned.expect(key).is_empty(), "{key}");
                assert!(!narrows("{}", &document), "{key}");
            }
            Expected::Narrow(user) => {
                assert!(scanned.expect(key).is_empty(), "{key}");
                assert!(narrows(user, &document), "{key}");
            }
        }
    }
}

#[test]
fn gated_plugin_keys_are_listed_before_gated_provider_keys() {
    let document = json!({
        "alpha": {},
        "providers": { "p": { "extra_body": {} } },
        "zed": { "auto": true },
    });
    let gated = scan_project(&document, Path::new("/repo/.servo.json")).unwrap();
    assert_eq!(
        gated,
        ["alpha", "zed.auto", "providers.p.extra_body"].map(path_of)
    );
}

/// Every entry under `node`, as a path with `any` for each name the tree leaves
/// open.
fn entries_under(at: &str, node: &'static Node, found: &mut Vec<(String, &'static Entry)>) {
    match node {
        Node::Object(fields) | Node::OneOfOrObject(_, fields) | Node::OpenObject(fields) => {
            for field in *fields {
                let key = join(at, field.name);
                entries_under(&key, &field.node, found);
                found.push((key, field));
            }
        }
        Node::Map(inner) => entries_under(&join(at, "any"), inner, found),
        _ => {}
    }
}

#[test]
fn every_entry_of_the_tree_is_pinned_with_the_scope_and_timing_it_declares() {
    let mut entries = vec![("any".to_owned(), &PLUGIN)];
    entries_under("any", &PLUGIN.node, &mut entries);
    for root in ROOTS {
        entries.push((root.name.to_owned(), root));
        entries_under(root.name, &root.node, &mut entries);
    }

    let pinned = pinned_keys();
    for (key, entry) in entries {
        let (.., expected, apply) = pinned
            .iter()
            .find(|(pinned, ..)| *pinned == key)
            .unwrap_or_else(|| panic!("{key} is not pinned"));
        let scope = match expected {
            Expected::UserOnly(_) => Scope::UserOnly,
            Expected::Project => Scope::Project,
            Expected::Narrow(_) => Scope::NarrowOnly,
            Expected::Trust(_) => Scope::TrustGated,
        };
        assert_eq!((entry.scope, entry.applies), (scope, *apply), "{key}");
    }
}

#[test]
fn an_object_where_a_project_value_belongs_is_left_for_the_shape_check() {
    let error = check(json!({ "tui": { "bash_verbosity": { "a": 1 } } })).unwrap_err();
    assert!(
        error
            .problem()
            .contains("sets tui.bash_verbosity to an object, where a string is expected"),
        "{}",
        error.problem()
    );
}

#[test]
fn the_core_roots_are_listed_from_the_tree_in_its_order() {
    let tree = [
        entry(
            "b",
            Scope::Project,
            ConfigApply::Reload,
            doc(Default::None, "B."),
            Node::Bool,
        ),
        entry(
            "a",
            Scope::UserOnly,
            ConfigApply::Restart,
            doc(Default::None, "A."),
            Node::Bool,
        ),
    ];
    assert_eq!(names::<2>(&tree), ["b", "a"]);
    assert_eq!(CORE_ROOTS.first(), Some(&"$schema"));
}

#[test]
fn a_removed_root_is_not_taken_for_a_plugin_when_a_key_is_located() {
    let error = locate(&path_of("log.level")).unwrap_err();
    assert!(
        error.problem().contains("log.level is not a key"),
        "{}",
        error.problem()
    );
}

#[test]
fn an_mcp_servers_call_timeout_states_its_scope_and_timing_in_the_tree() {
    let key = |key: &str| super::super::keys::parse(key).expect("a well-formed key");
    let entry = deepest(&key("mcp.servers.github.timeout_s")).expect("a key");
    assert_eq!(
        (entry.name, entry.scope, entry.applies),
        ("timeout_s", Scope::TrustGated, ConfigApply::Reload)
    );
    // The rest of the block still belongs to the plugin.
    for other in [
        "mcp.servers.github.command",
        "mcp.servers.github",
        "mcp.other",
    ] {
        assert!(located(other).is_ok(), "{other}");
    }
    assert_eq!(
        located("mcp.servers.github.timeout_s").unwrap(),
        KeyOwner::Plugin("mcp".into())
    );
    assert!(located("mcp.servers.github.timeout_s.below").is_err());
}
