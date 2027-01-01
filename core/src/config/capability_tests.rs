//! The F112 capability and request keys: how they are read, checked, and resolved
//! into the profile a session sends with (ADR-0041).

use std::collections::BTreeSet;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{ReasoningEcho, ReasoningEffort, SystemRole};

use super::*;

fn config_from(value: Value) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(&path, value.to_string()).expect("write");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "sk-test");
    load(&sources, None)
}

/// A config with one provider `openai` and one model `gpt-5`, whose provider and
/// model objects carry the given extra keys.
fn config_of(provider: Value, model: Value) -> Result<Config, ConfigError> {
    let mut openai = json!({
        "base_url": "https://api.openai.com/v1",
        "api_key_env": "K",
        "models": {"gpt-5": model}
    });
    for (key, value) in provider.as_object().expect("an object") {
        openai[key] = value.clone();
    }
    config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": openai}
    }))
}

fn loaded(provider: Value, model: Value) -> Config {
    config_of(provider, model).expect("loads")
}

fn profile(config: &Config) -> ReasoningProfile {
    config.reasoning_profile(&config.model)
}

/// A config that loads with the models.dev cache under its servo home holding
/// `catalog`, which is how the load-time catalog checks see it.
fn config_with_catalog(model: Value, catalog: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    let value = json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "K",
            "models": {"gpt-5": model}
        }}
    });
    std::fs::write(&path, value.to_string()).expect("write");
    let home = dir.path().join("servo");
    ModelCatalog::from_catalog(catalog, 1)
        .expect("a catalog")
        .save(&ModelCatalog::cache_path(&home))
        .expect("cache");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "sk-test")
        .with_env("SERVO_HOME", home.to_str().expect("utf-8"));
    load(&sources, None)
}

/// A catalog listing `openai/gpt-5` with the given model object.
fn catalog_of(model: &Value) -> String {
    json!({"openai": {"models": {"gpt-5": model}}}).to_string()
}

fn tokens(set: &BTreeSet<RequestParam>) -> Vec<&'static str> {
    set.iter().map(|param| param.as_str()).collect()
}

mod keys {
    use super::*;

    #[test]
    fn every_capability_key_parses_at_the_provider_and_at_the_model() {
        let config = loaded(
            json!({"capabilities": {
                "system_role": "developer",
                "request_params": ["seed", "tool_choice"],
                "reasoning": {"echo": "reasoning_details", "efforts": ["low"]},
                "parts": ["text", "audio"]
            }}),
            json!({"capabilities": {
                "system_role": "system",
                "request_params": [],
                "reasoning": {"echo": "none"}
            }}),
        );
        let provider = &config.providers["openai"].capabilities;
        assert_eq!(provider.system_role, Some(SystemRole::Developer));
        assert_eq!(
            tokens(provider.request_params.as_ref().expect("declared")),
            ["tool_choice", "seed"]
        );
        let reasoning = provider.reasoning.as_ref().expect("declared");
        assert_eq!(reasoning.echo, Some(ReasoningEcho::ReasoningDetails));
        assert_eq!(reasoning.efforts.as_ref().map(Vec::len), Some(1));
        assert!(provider.parts.as_ref().unwrap().contains(&Part::Audio));

        let model = config.providers["openai"].models["gpt-5"]
            .capabilities
            .as_ref()
            .expect("declared");
        assert_eq!(model.system_role, Some(SystemRole::System));
        assert_eq!(model.request_params, Some(BTreeSet::new()));
        let reasoning = model.reasoning.as_ref().expect("declared");
        assert_eq!(reasoning.echo, Some(ReasoningEcho::None));
        assert_eq!(reasoning.efforts, None, "an echo alone declares no levels");
    }

    #[test]
    fn request_params_empty_is_not_absent_and_duplicates_collapse() {
        let absent = loaded(json!({}), json!({}));
        assert_eq!(absent.providers["openai"].capabilities.request_params, None);

        let empty = loaded(json!({"capabilities": {"request_params": []}}), json!({}));
        assert_eq!(
            empty.providers["openai"].capabilities.request_params,
            Some(BTreeSet::new())
        );

        let twice = loaded(
            json!({"capabilities": {"request_params": ["seed", "seed", "tool_choice"]}}),
            json!({}),
        );
        let declared = twice.providers["openai"]
            .capabilities
            .request_params
            .as_ref()
            .unwrap();
        assert_eq!(tokens(declared), ["tool_choice", "seed"]);
    }

    #[test]
    fn a_request_param_this_build_does_not_send_is_refused_with_the_allowed_list() {
        for place in ["provider", "model"] {
            let capabilities = json!({"capabilities": {"request_params": ["temperature"]}});
            let error = if place == "provider" {
                config_of(capabilities, json!({}))
            } else {
                config_of(json!({}), capabilities)
            }
            .expect_err("temperature is not a request param");
            let path = if place == "provider" {
                "providers.openai.capabilities.request_params"
            } else {
                "providers.openai.models.gpt-5.capabilities.request_params"
            };
            assert!(error.problem().contains(path), "{}", error.problem());
            assert!(
                error.problem().contains("temperature"),
                "{}",
                error.problem()
            );
            assert!(
                error.hint().contains(&RequestParam::list()),
                "{}",
                error.hint()
            );
        }
    }

    #[test]
    fn a_system_role_or_echo_outside_the_known_tokens_is_refused_with_them_listed() {
        let role = config_of(json!({"capabilities": {"system_role": "user"}}), json!({}))
            .expect_err("not a system role");
        assert!(
            role.problem()
                .contains("providers.openai.capabilities.system_role"),
            "{}",
            role.problem()
        );
        assert!(role.hint().contains("system") && role.hint().contains("developer"));

        for bad in [json!("thinking"), json!(true)] {
            let echo = config_of(
                json!({}),
                json!({"capabilities": {"reasoning": {"echo": bad}}}),
            )
            .expect_err("not an echo");
            assert!(
                echo.problem()
                    .contains("providers.openai.models.gpt-5.capabilities.reasoning.echo"),
                "{}",
                echo.problem()
            );
            for token in [
                "reasoning_content",
                "reasoning",
                "reasoning_details",
                "none",
            ] {
                assert!(echo.hint().contains(token), "{}", echo.hint());
            }
        }
    }

    #[test]
    fn the_model_request_object_parses_every_knob() {
        let config = loaded(
            json!({}),
            json!({"request": {
                "tool_choice": "none",
                "parallel_tool_calls": true,
                "response_format": {"json_schema": {
                    "name": "answer", "schema": {"type": "object"}, "strict": true}},
                "strict_tools": true,
                "max_completion_tokens": 4096,
                "seed": -12
            }}),
        );
        let request = &config.providers["openai"].models["gpt-5"].request;
        assert_eq!(request.tool_choice, Some(ToolChoice::None));
        assert_eq!(request.parallel_tool_calls, Some(true));
        assert_eq!(request.strict_tools, Some(true));
        assert_eq!(request.max_completion_tokens, Some(4096));
        assert_eq!(request.seed, Some(-12));
        assert_eq!(
            request.response_format,
            Some(ResponseFormat::JsonSchema {
                name: "answer".to_owned(),
                schema: json!({"type": "object"}).as_object().unwrap().clone(),
                strict: Some(true),
            })
        );

        let strings = loaded(json!({}), json!({"request": {"response_format": "text"}}));
        assert_eq!(
            strings.providers["openai"].models["gpt-5"]
                .request
                .response_format,
            Some(ResponseFormat::Text)
        );
        let none = loaded(json!({}), json!({}));
        assert_eq!(
            none.providers["openai"].models["gpt-5"].request,
            RequestKnobs::default()
        );
    }

    #[test]
    fn a_request_value_that_is_not_one_of_the_forms_is_refused_with_its_path() {
        for (knob, value, said) in [
            ("tool_choice", json!("sometimes"), "auto, none, required"),
            ("response_format", json!("xml"), "json_object"),
            ("response_format", json!(7), "json_schema"),
            ("response_format", json!({"json_object": {}}), "json_schema"),
            (
                "response_format",
                json!({"json_schema": {"schema": {}}}),
                "name",
            ),
            (
                "response_format",
                json!({"json_schema": {"name": "", "schema": {}}}),
                "name",
            ),
            (
                "response_format",
                json!({"json_schema": {"name": "a", "schema": []}}),
                "schema",
            ),
            (
                "response_format",
                json!({"json_schema": {"name": "a"}}),
                "schema",
            ),
            (
                "response_format",
                json!({"json_schema": {"name": "a", "schema": {}, "strict": "yes"}}),
                "strict",
            ),
            (
                "response_format",
                json!({"json_schema": {"name": "a", "schema": {}, "extra": 1}}),
                "extra",
            ),
            ("max_completion_tokens", json!(0), "above zero"),
            ("seed", json!(1.5), "whole number"),
            ("seed", json!("7"), "whole number"),
            ("seed", json!(null), "whole number"),
        ] {
            let error = config_of(json!({}), json!({"request": {knob: value.clone()}}))
                .expect_err(&format!("{knob}: {value}"));
            let path = format!("providers.openai.models.gpt-5.request.{knob}");
            assert!(
                error.problem().contains(&path),
                "{knob}: {}",
                error.problem()
            );
            let text = format!("{} {}", error.problem(), error.hint());
            assert!(text.contains(said), "{knob} {value}: {text}");
        }
    }

    #[test]
    fn the_edges_of_the_request_numbers_are_accepted() {
        for seed in [json!(0), json!(i64::MIN), json!(i64::MAX)] {
            let config = loaded(json!({}), json!({"request": {"seed": seed.clone()}}));
            assert_eq!(
                config.providers["openai"].models["gpt-5"].request.seed,
                seed.as_i64()
            );
        }
        let one = loaded(json!({}), json!({"request": {"max_completion_tokens": 1}}));
        assert_eq!(
            one.providers["openai"].models["gpt-5"]
                .request
                .max_completion_tokens,
            Some(1)
        );
    }
}

mod declared_refusals {
    use super::*;

    fn refused(provider: Value, model: Value) -> ConfigError {
        config_of(provider, model).expect_err("the knob is refused")
    }

    #[test]
    fn a_knob_the_declaration_omits_is_refused_naming_the_model_the_knob_and_the_fix() {
        let error = refused(
            json!({"capabilities": {"request_params": ["tool_choice"]}}),
            json!({"request": {"seed": 7}}),
        );
        assert!(
            error
                .problem()
                .contains("providers.openai.models.gpt-5.request.seed"),
            "{}",
            error.problem()
        );
        assert!(
            error.problem().contains("openai/gpt-5"),
            "{}",
            error.problem()
        );
        assert!(
            error.hint().contains("request_params") && error.hint().contains("seed"),
            "{}",
            error.hint()
        );
        assert!(error.hint().contains("remove"), "{}", error.hint());
    }

    #[test]
    fn an_empty_declaration_accepts_no_knob() {
        let error = refused(
            json!({"capabilities": {"request_params": []}}),
            json!({"request": {"parallel_tool_calls": false}}),
        );
        assert!(
            error.problem().contains("request.parallel_tool_calls"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn a_models_declaration_replaces_the_providers_in_both_directions() {
        loaded(
            json!({"capabilities": {"request_params": []}}),
            json!({
                "capabilities": {"request_params": ["seed"]},
                "request": {"seed": 1}
            }),
        );

        let error = refused(
            json!({"capabilities": {"request_params": ["seed"]}}),
            json!({
                "capabilities": {"request_params": ["tool_choice"]},
                "request": {"seed": 1}
            }),
        );
        assert!(
            error.problem().contains("request.seed"),
            "{}",
            error.problem()
        );

        loaded(
            json!({"capabilities": {"request_params": ["seed"]}}),
            json!({"capabilities": {"reasoning": {"echo": "none"}}, "request": {"seed": 1}}),
        );
    }

    #[test]
    fn every_configured_knob_is_checked_and_an_undeclared_set_refuses_none() {
        loaded(
            json!({}),
            json!({"request": {
                "tool_choice": "auto", "parallel_tool_calls": true,
                "response_format": "json_object", "strict_tools": true,
                "max_completion_tokens": 10, "seed": 1
            }}),
        );
        let all = loaded(
            json!({"capabilities": {"request_params": RequestParam::ALL.map(RequestParam::as_str)}}),
            json!({"request": {
                "tool_choice": "auto", "parallel_tool_calls": true,
                "response_format": "json_object", "strict_tools": true,
                "max_completion_tokens": 10, "seed": 1
            }}),
        );
        assert!(profile(&all).request.contains_key("seed"));

        for knob in [
            json!({"tool_choice": "auto"}),
            json!({"parallel_tool_calls": true}),
            json!({"response_format": "json_object"}),
            json!({"strict_tools": true}),
            json!({"max_completion_tokens": 10}),
        ] {
            let error = refused(
                json!({"capabilities": {"request_params": ["seed"]}}),
                json!({"request": knob.clone()}),
            );
            let name = knob.as_object().unwrap().keys().next().unwrap().clone();
            assert!(
                error.problem().contains(&format!("request.{name}")),
                "{name}: {}",
                error.problem()
            );
        }
    }

    #[test]
    fn strict_tools_switched_off_is_not_a_knob_to_refuse() {
        loaded(
            json!({"capabilities": {"request_params": []}}),
            json!({"request": {"strict_tools": false}}),
        );
    }
}

mod catalog_refusals {
    use super::*;

    #[test]
    fn a_tool_knob_is_refused_when_the_catalog_says_the_model_cannot_call_tools() {
        let catalog = catalog_of(&json!({"tool_call": false, "structured_output": true}));
        for knob in [
            json!({"tool_choice": "required"}),
            json!({"parallel_tool_calls": false}),
            json!({"strict_tools": true}),
        ] {
            let error = config_with_catalog(json!({"request": knob.clone()}), &catalog)
                .expect_err("the catalog refuses a tool knob");
            let name = knob.as_object().unwrap().keys().next().unwrap().clone();
            assert!(
                error
                    .problem()
                    .contains(&format!("providers.openai.models.gpt-5.request.{name}")),
                "{}",
                error.problem()
            );
            assert!(
                error.problem().contains("openai/gpt-5"),
                "{}",
                error.problem()
            );
            assert!(
                error.problem().contains("models.dev"),
                "{}",
                error.problem()
            );
            assert!(
                error.hint().contains("remove") && error.hint().contains("request_params"),
                "{}",
                error.hint()
            );
            assert!(
                error.hint().contains("overrides the models.dev catalog"),
                "{}",
                error.hint()
            );
            // A wrong fact fails every load, and only a load refreshes the cache,
            // so the person has to be told which file holds it.
            let cache = std::path::Path::new("servo")
                .join("cache")
                .join("models-dev.json");
            assert!(
                error.hint().contains(&cache.display().to_string()),
                "{}",
                error.hint()
            );
        }
    }

    #[test]
    fn response_format_is_refused_when_the_catalog_denies_structured_output() {
        let catalog = catalog_of(&json!({"tool_call": true, "structured_output": false}));
        let error = config_with_catalog(
            json!({"request": {"response_format": "json_object"}}),
            &catalog,
        )
        .expect_err("the catalog refuses response_format");
        assert!(
            error.problem().contains("request.response_format"),
            "{}",
            error.problem()
        );
        assert!(
            error.problem().contains("structured output"),
            "{}",
            error.problem()
        );
    }

    /// `text` is the plain reply every model gives, so only the JSON forms need
    /// structured output. Whether the parameter is taken at all is still the
    /// declaration's to say.
    #[test]
    fn a_text_response_format_needs_no_structured_output() {
        let catalog = catalog_of(&json!({"tool_call": true, "structured_output": false}));
        config_with_catalog(json!({"request": {"response_format": "text"}}), &catalog)
            .expect("plain text asks for no structured output");

        let schema = json!({"json_schema": {"name": "a", "schema": {"type": "object"}}});
        let error = config_with_catalog(json!({"request": {"response_format": schema}}), &catalog)
            .expect_err("a schema needs structured output");
        assert!(
            error.problem().contains("structured output"),
            "{}",
            error.problem()
        );

        let error = config_with_catalog(
            json!({
                "capabilities": {"request_params": ["seed"]},
                "request": {"response_format": "text"}
            }),
            &catalog,
        )
        .expect_err("the declaration leaves response_format out");
        assert!(
            error.problem().contains("capabilities.request_params"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn a_fact_the_catalog_does_not_state_refuses_nothing() {
        let unknown = catalog_of(&json!({"limit": {"context": 1000}}));
        let all = json!({"request": {
            "tool_choice": "auto", "parallel_tool_calls": true,
            "response_format": "json_object", "strict_tools": true
        }});
        config_with_catalog(all.clone(), &unknown).expect("unknown means sent");

        let unlisted = json!({"other": {"models": {"x": {"tool_call": false}}}}).to_string();
        config_with_catalog(all, &unlisted).expect("a model the catalog lacks");

        let supportive = catalog_of(&json!({"tool_call": true, "structured_output": true}));
        config_with_catalog(
            json!({"request": {"tool_choice": "auto", "response_format": "json_object"}}),
            &supportive,
        )
        .expect("a model that supports both");
    }

    /// The same model on the `interactions` API, whose structured answers with
    /// tools are for some models only.
    fn on_interactions(model: Value, catalog: &Value) -> Result<Config, ConfigError> {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        let value = json!({
            "model": {"default": "google/gemini.x"},
            "providers": {"google": {
                "api": "interactions", "base_url": "https://x.test/v1", "api_key_env": "K",
                "models": {"gemini.x": model}
            }}
        });
        std::fs::write(&path, value.to_string()).expect("write");
        let home = dir.path().join("servo");
        let listed = json!({"google": {"models": {"gemini.x": catalog}}}).to_string();
        ModelCatalog::from_catalog(&listed, 1)
            .expect("a catalog")
            .save(&ModelCatalog::cache_path(&home))
            .expect("cache");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "test")
            .with_env("SERVO_HOME", home.to_str().expect("utf-8"));
        load(&sources, None)
    }

    #[test]
    fn interactions_takes_a_json_format_only_where_the_catalog_or_the_config_says_so() {
        let schema = json!({"json_schema": {"name": "a", "schema": {"type": "object"}}});
        let silent = json!({"tool_call": true});
        for format in [json!("json_object"), schema] {
            let request = json!({"response_format": format});
            let error =
                on_interactions(json!({"request": request}), &silent).expect_err("nothing says so");
            let key = "providers.google.models.gemini.x";
            assert!(
                error
                    .problem()
                    .contains(&format!("{key}.request.response_format")),
                "{}",
                error.problem()
            );
            assert!(
                error
                    .hint()
                    .contains(&format!("{key}.capabilities.request_params")),
                "{}",
                error.hint()
            );
            on_interactions(
                json!({
                    "request": request,
                    "capabilities": {"request_params": ["response_format"]}
                }),
                &silent,
            )
            .expect("the config says so");
            on_interactions(
                json!({"request": request}),
                &json!({"structured_output": true}),
            )
            .expect("the catalog says so");
            let error = on_interactions(
                json!({"request": request}),
                &json!({"structured_output": false}),
            )
            .expect_err("the catalog says it does not");
            assert!(error.problem().contains("without structured output"));
        }
        on_interactions(json!({"request": {"response_format": "text"}}), &silent)
            .expect("plain text needs nothing");
        on_interactions(json!({"request": {"seed": 1}}), &silent)
            .expect("another knob is not held to it");
    }

    /// The catalog is fetched only after a config loads, so refusing one here would
    /// keep it from ever being fetched.
    #[test]
    fn interactions_takes_a_json_format_before_there_is_a_catalog() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        let value = json!({
            "model": {"default": "google/gemini.x"},
            "providers": {"google": {
                "api": "interactions", "base_url": "https://x.test/v1", "api_key_env": "K",
                "models": {"gemini.x": {"request": {"response_format": "json_object"}}}
            }}
        });
        std::fs::write(&path, value.to_string()).expect("write");
        let home = dir.path().join("servo");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "test")
            .with_env("SERVO_HOME", home.to_str().expect("utf-8"));
        load(&sources, None).expect("nothing is known yet");
    }

    #[test]
    fn a_knob_the_catalog_has_no_fact_about_is_sent_whatever_it_says_of_tools() {
        let no_tools = catalog_of(&json!({"tool_call": false, "structured_output": false}));
        config_with_catalog(
            json!({"request": {
                "seed": 1, "max_completion_tokens": 5, "strict_tools": false
            }}),
            &no_tools,
        )
        .expect("seed, max_completion_tokens, and strict_tools off need no catalog fact");
    }

    #[test]
    fn a_declaration_that_names_the_knob_wins_over_the_catalog() {
        let no_tools = catalog_of(&json!({"tool_call": false}));
        config_with_catalog(
            json!({
                "capabilities": {"request_params": ["tool_choice"]},
                "request": {"tool_choice": "auto"}
            }),
            &no_tools,
        )
        .expect("the person said this model takes tool_choice");
    }

    #[test]
    fn a_missing_or_unreadable_cache_refuses_nothing() {
        config_of(
            json!({}),
            json!({"request": {"tool_choice": "auto", "response_format": "json_object"}}),
        )
        .expect("no cache at all");
    }
}

mod resolution {
    use super::*;

    #[test]
    fn a_model_with_nothing_declared_resolves_to_todays_behavior() {
        let config = loaded(json!({}), json!({}));
        let resolved = profile(&config);
        assert!(resolved.dialect.is_default());
        assert!(resolved.request.is_empty());
    }

    #[test]
    fn the_declared_dialect_resolves_model_over_provider() {
        let provider = loaded(
            json!({"capabilities": {"system_role": "developer", "reasoning": {"echo": "reasoning"}}}),
            json!({}),
        );
        let resolved = profile(&provider).dialect;
        assert_eq!(resolved.system_role, SystemRole::Developer);
        assert_eq!(resolved.reasoning_echo, ReasoningEcho::Reasoning);
        assert!(!resolved.strict_tools);

        let model = loaded(
            json!({"capabilities": {"system_role": "developer", "reasoning": {"echo": "reasoning"}}}),
            json!({"capabilities": {"system_role": "system", "reasoning": {"echo": "none"}}}),
        );
        let resolved = profile(&model).dialect;
        assert_eq!(resolved.system_role, SystemRole::System);
        assert_eq!(resolved.reasoning_echo, ReasoningEcho::None);
    }

    #[test]
    fn echo_and_efforts_resolve_independently_model_over_provider() {
        let config = loaded(
            json!({"capabilities": {"reasoning": {"echo": "reasoning", "efforts": ["low", "high"]}}}),
            json!({"capabilities": {"reasoning": {"echo": "none"}}}),
        );
        let resolved = profile(&config);
        assert_eq!(resolved.dialect.reasoning_echo, ReasoningEcho::None);
        assert_eq!(
            resolved
                .supported
                .iter()
                .map(ReasoningEffort::as_str)
                .collect::<Vec<_>>(),
            ["low", "high"],
            "a model that declares only an echo keeps the provider's levels"
        );

        let config = loaded(
            json!({"capabilities": {"reasoning": {"echo": "reasoning", "efforts": ["low", "high"]}}}),
            json!({"capabilities": {"reasoning": {"efforts": []}}}),
        );
        let resolved = profile(&config);
        assert!(
            resolved.supported.is_empty(),
            "an empty list still replaces"
        );
        assert_eq!(
            resolved.dialect.reasoning_echo,
            ReasoningEcho::Reasoning,
            "and leaves the provider's echo alone"
        );
    }

    #[test]
    fn the_echo_is_declared_else_the_catalog_else_undeclared() {
        let mut config = loaded(json!({}), json!({}));
        assert_eq!(
            profile(&config).dialect.reasoning_echo,
            ReasoningEcho::Undeclared,
            "default"
        );
        // Declaring the field the encoder defaults to is still a declaration: it
        // sends every thought under it, however the thought arrived.
        assert_eq!(
            profile(&loaded(
                json!({}),
                json!({"capabilities": {"reasoning": {"echo": "reasoning_content"}}}),
            ))
            .dialect
            .reasoning_echo,
            ReasoningEcho::ReasoningContent
        );

        config.catalog = ModelCatalog::from_catalog(
            &catalog_of(&json!({"interleaved": {"field": "reasoning_details"}})),
            1,
        )
        .unwrap();
        assert_eq!(
            profile(&config).dialect.reasoning_echo,
            ReasoningEcho::ReasoningDetails,
            "the catalog fills an undeclared echo"
        );

        let mut declared = loaded(
            json!({}),
            json!({"capabilities": {"reasoning": {"echo": "reasoning"}}}),
        );
        declared.catalog = config.catalog.clone();
        assert_eq!(
            profile(&declared).dialect.reasoning_echo,
            ReasoningEcho::Reasoning,
            "a declaration wins over the catalog"
        );

        let mut none = loaded(
            json!({"capabilities": {"reasoning": {"echo": "none"}}}),
            json!({}),
        );
        none.catalog = config.catalog.clone();
        assert_eq!(
            profile(&none).dialect.reasoning_echo,
            ReasoningEcho::None,
            "none is a declaration like any other"
        );
    }

    #[test]
    fn the_catalog_never_changes_the_system_role_or_strict_tools() {
        let mut config = loaded(json!({}), json!({}));
        config.catalog = ModelCatalog::from_catalog(
            &catalog_of(&json!({
                "tool_call": true, "structured_output": true,
                "interleaved": {"field": "reasoning_content"}
            })),
            1,
        )
        .unwrap();
        let resolved = profile(&config).dialect;
        assert_eq!(resolved.system_role, SystemRole::System);
        assert!(!resolved.strict_tools);
    }

    #[test]
    fn a_catalog_entry_without_a_reasoning_field_leaves_the_echo_undeclared() {
        let mut config = loaded(json!({}), json!({}));
        config.catalog = ModelCatalog::from_catalog(
            &catalog_of(&json!({"interleaved": true, "tool_call": true})),
            1,
        )
        .unwrap();
        assert_eq!(
            profile(&config).dialect.reasoning_echo,
            ReasoningEcho::Undeclared
        );
    }

    /// An endpoint supplied by the environment has no provider block to declare
    /// anything in, which is exactly when the catalog is all there is to go on.
    #[test]
    fn an_endpoint_with_no_provider_block_still_reads_the_catalogs_echo() {
        let mut config = loaded(json!({}), json!({}));
        config.catalog = ModelCatalog::from_catalog(
            &json!({"envonly": {"models": {"gpt-5": {
                "interleaved": {"field": "reasoning_details"}
            }}}})
            .to_string(),
            1,
        )
        .unwrap();
        let env_only = ResolvedModel {
            provider: "envonly".to_owned(),
            id: "gpt-5".to_owned(),
        };

        let resolved = config.reasoning_profile(&env_only);

        assert_eq!(
            resolved.dialect.reasoning_echo,
            ReasoningEcho::ReasoningDetails
        );
        assert_eq!(resolved.dialect.system_role, SystemRole::System);
        assert!(resolved.request.is_empty());
    }

    #[test]
    fn the_request_knobs_resolve_under_their_wire_names_and_strict_tools_joins_the_dialect() {
        let config = loaded(
            json!({}),
            json!({"request": {
                "tool_choice": "required",
                "parallel_tool_calls": false,
                "response_format": "json_object",
                "strict_tools": true,
                "max_completion_tokens": 256,
                "seed": 42
            }}),
        );
        let resolved = profile(&config);
        assert_eq!(
            Value::Object(resolved.request),
            json!({
                "tool_choice": "required",
                "parallel_tool_calls": false,
                "response_format": {"type": "json_object"},
                "max_completion_tokens": 256,
                "seed": 42
            })
        );
        assert!(resolved.dialect.strict_tools);
    }

    #[test]
    fn a_model_the_config_does_not_list_resolves_to_the_default_dialect() {
        let config = loaded(json!({}), json!({}));
        let other = ResolvedModel {
            provider: "openai".to_owned(),
            id: "unlisted".to_owned(),
        };
        let resolved = config.reasoning_profile(&other);
        assert!(resolved.dialect.is_default());
        assert!(resolved.request.is_empty());
    }
}

/// The catalog's levels and input kinds fill what the config leaves undeclared
/// (ADR-0053), and every refusal names who listed them.
mod levels_and_kinds_from_the_catalog {
    use super::*;

    fn cataloged(provider: Value, model: Value, facts: &Value) -> Config {
        let mut config = loaded(provider, model);
        config.catalog = ModelCatalog::from_catalog(&catalog_of(facts), 1).unwrap();
        config
    }

    fn level(name: &str) -> ReasoningEffort {
        ReasoningEffort::parse(name).expect("a level")
    }

    fn listing() -> Value {
        json!({"reasoning_options": [
            {"type": "toggle"},
            {"type": "effort", "values": ["low", null, "high", "low", "very high"]}
        ]})
    }

    #[test]
    fn undeclared_levels_come_from_the_catalog_and_a_refusal_names_it() {
        let resolved = profile(&cataloged(json!({}), json!({}), &listing()));

        assert_eq!(resolved.supported, [level("low"), level("high")]);
        assert_eq!(resolved.efforts_source, Some(FactSource::Catalog));
        assert!(resolved.supports(&level("high")));
        assert!(!resolved.supports(&level("max")));
        let said = resolved.refusal("openai", "gpt-5", &level("max"));
        assert!(said.contains("supported: low, high"), "{said}");
        assert!(said.contains("models.dev catalog"), "{said}");
        assert!(said.contains("capabilities.reasoning.efforts"), "{said}");
    }

    #[test]
    fn a_declaration_wins_and_an_empty_one_turns_effort_off() {
        for declared in [json!([]), json!(["max"])] {
            let resolved = profile(&cataloged(
                json!({}),
                json!({"capabilities": {"reasoning": {"efforts": declared}}}),
                &listing(),
            ));
            assert_eq!(resolved.efforts_source, Some(FactSource::Declared));
            assert!(!resolved.supports(&level("low")));
        }
    }

    #[test]
    fn a_model_with_only_a_switch_or_a_budget_has_no_levels() {
        let resolved = profile(&cataloged(
            json!({}),
            json!({}),
            &json!({"reasoning_options": [{"type": "toggle"}, {"type": "budget_tokens"}]}),
        ));

        assert!(!resolved.supports(&level("low")));
        let said = resolved.refusal("openai", "gpt-5", &level("low"));
        assert!(
            said.contains("no reasoning levels according to the models.dev catalog"),
            "{said}"
        );
    }

    #[test]
    fn no_list_an_empty_one_or_a_control_this_build_does_not_know_sends_any_level() {
        for facts in [
            json!({}),
            json!({"reasoning_options": []}),
            json!({"reasoning_options": [{"type": "dial"}]}),
            json!({"reasoning_options": [{"type": "effort", "values": [null]}]}),
            json!({"reasoning_options": "low"}),
        ] {
            let resolved = profile(&cataloged(json!({}), json!({}), &facts));
            assert!(!resolved.knows_efforts(), "{facts}");
            assert!(resolved.supports(&level("whatever")), "{facts}");
        }
    }

    #[test]
    fn a_configured_default_the_catalog_rules_out_is_refused_once_the_model_is_known() {
        let with_default = |default: &str| {
            profile(&cataloged(
                json!({}),
                json!({"default_reasoning_effort": default}),
                &listing(),
            ))
            .check_default("openai", "gpt-5")
        };
        assert_eq!(with_default("high"), Ok(()));
        let (problem, hint) = with_default("max").expect_err("not a listed level");
        assert!(problem.contains("default_reasoning_effort"), "{problem}");
        assert!(problem.contains("models.dev catalog"), "{problem}");
        assert!(
            hint.contains("providers.openai.models.gpt-5.default_reasoning_effort"),
            "{hint}"
        );
    }

    #[test]
    fn images_and_pdfs_are_ruled_out_only_by_a_listing_without_them() {
        let text_only = json!({"modalities": {"input": ["text"]}});
        let resolved = profile(&cataloged(json!({}), json!({}), &text_only));
        for refused in [Part::Image, Part::Pdf, Part::Audio] {
            assert!(!resolved.accepts(refused), "{refused:?}");
        }
        assert!(resolved.accepts(Part::Text));
        let said = resolved.part_refusal("openai", "gpt-5", Part::Image);
        assert!(said.contains("without image input"), "{said}");
        assert!(said.contains("naming image sends it"), "{said}");

        let every = json!({"modalities": {"input": ["text", "image", "pdf", "audio"]}});
        let resolved = profile(&cataloged(json!({}), json!({}), &every));
        assert_eq!(resolved.parts, None);
        assert!(resolved.refused_parts.is_empty());
    }

    #[test]
    fn an_endpoint_with_no_provider_block_takes_the_catalogs_levels() {
        let mut config = loaded(json!({}), json!({}));
        config.catalog = ModelCatalog::from_catalog(
            &json!({"envonly": {"models": {"gpt-5": listing()}}}).to_string(),
            1,
        )
        .unwrap();
        let resolved = config.reasoning_profile(&ResolvedModel {
            provider: "envonly".to_owned(),
            id: "gpt-5".to_owned(),
        });
        assert_eq!(resolved.supported, [level("low"), level("high")]);
        assert_eq!(resolved.efforts_source, Some(FactSource::Catalog));
    }
}

/// The catalog's audio input fact decides an undeclared `parts` (ADR-0041): a
/// listing without audio refuses a recording, a listing with it or without a
/// word on it sends as before, and a declaration always wins.
mod audio_from_the_catalog {
    use super::*;

    fn without_audio() -> String {
        catalog_of(&json!({"modalities": {"input": ["text", "image", "pdf"]}}))
    }

    fn with_audio() -> String {
        catalog_of(&json!({"modalities": {"input": ["text", "image", "pdf", "audio"]}}))
    }

    fn cataloged(provider: Value, model: Value, catalog: &str) -> Config {
        let mut config = loaded(provider, model);
        config.catalog = ModelCatalog::from_catalog(catalog, 1).unwrap();
        config
    }

    #[test]
    fn a_model_the_catalog_lists_without_audio_refuses_audio_and_keeps_the_other_kinds() {
        let config = cataloged(json!({}), json!({}), &without_audio());

        let resolved = profile(&config);

        assert!(!resolved.accepts(Part::Audio));
        for kept in [Part::Text, Part::Image, Part::Pdf] {
            assert!(resolved.accepts(kept), "{kept:?}");
        }
    }

    #[test]
    fn a_model_the_catalog_lists_with_audio_or_says_nothing_about_accepts_it() {
        let listed = cataloged(json!({}), json!({}), &with_audio());
        assert!(profile(&listed).accepts(Part::Audio));
        assert_eq!(profile(&listed).parts, None, "nothing is declared");

        let silent = cataloged(
            json!({}),
            json!({}),
            &catalog_of(&json!({"limit": {"context": 1000}})),
        );
        assert!(profile(&silent).accepts(Part::Audio));
        assert_eq!(profile(&silent).parts, None);

        let empty = loaded(json!({}), json!({}));
        assert!(profile(&empty).accepts(Part::Audio), "no catalog at all");
    }

    #[test]
    fn a_declaration_that_lists_audio_wins_over_a_catalog_that_does_not() {
        let provider = cataloged(
            json!({"capabilities": {"parts": ["text", "audio"]}}),
            json!({}),
            &without_audio(),
        );
        assert!(profile(&provider).accepts(Part::Audio));
        assert!(
            !profile(&provider).accepts(Part::Image),
            "only what it lists"
        );

        let model = cataloged(
            json!({}),
            json!({"capabilities": {"parts": ["audio"]}}),
            &without_audio(),
        );
        assert!(profile(&model).accepts(Part::Audio));
    }

    #[test]
    fn a_declaration_without_audio_still_refuses_it_when_the_catalog_lists_it() {
        let config = cataloged(
            json!({"capabilities": {"parts": ["text", "image"]}}),
            json!({}),
            &with_audio(),
        );
        assert!(!profile(&config).accepts(Part::Audio));
    }

    #[test]
    fn a_models_declaration_replaces_the_providers_over_the_catalog() {
        let config = cataloged(
            json!({"capabilities": {"parts": ["text", "audio"]}}),
            json!({"capabilities": {"parts": ["text", "image"]}}),
            &without_audio(),
        );
        let resolved = profile(&config);
        assert!(!resolved.accepts(Part::Audio));
        assert!(resolved.accepts(Part::Image));
    }

    #[test]
    fn a_catalog_refusal_names_the_catalog_and_how_to_override_it() {
        let config = cataloged(json!({}), json!({}), &without_audio());

        let said = profile(&config).part_refusal("openai", "gpt-5", Part::Audio);

        assert!(said.contains("provider openai model gpt-5"), "{said}");
        assert!(said.contains("catalog"), "{said}");
        assert!(said.contains("audio"), "{said}");
        assert!(
            said.contains("providers.<name>.models.<id>.capabilities.parts"),
            "{said}"
        );
        assert!(said.contains("overrides"), "{said}");
    }

    #[test]
    fn a_declared_refusal_keeps_its_text_and_never_blames_the_catalog() {
        let config = cataloged(
            json!({"capabilities": {"parts": ["text", "image"]}}),
            json!({}),
            &without_audio(),
        );

        let said = profile(&config).part_refusal("openai", "gpt-5", Part::Audio);

        assert!(
            said.contains("is declared not to accept audio input"),
            "{said}"
        );
        assert!(!said.contains("catalog"), "{said}");
    }

    #[test]
    fn an_endpoint_with_no_provider_block_reads_the_catalogs_audio_fact() {
        let mut config = loaded(json!({}), json!({}));
        config.catalog = ModelCatalog::from_catalog(
            &json!({"envonly": {"models": {"gpt-5": {
                "modalities": {"input": ["text"]}
            }}}})
            .to_string(),
            1,
        )
        .unwrap();
        let env_only = ResolvedModel {
            provider: "envonly".to_owned(),
            id: "gpt-5".to_owned(),
        };

        assert!(!config.reasoning_profile(&env_only).accepts(Part::Audio));
    }
}

/// What a config states about the facts the catalog carries: the echo and the
/// parts, at either level, and every configured knob a fact could refuse.
#[test]
fn capabilities_are_stated_only_when_the_catalog_has_nothing_left_to_supply() {
    let echo_and_parts = json!({"reasoning": {"echo": "none", "efforts": []}, "parts": ["text"]});
    let stated = |provider: Value, model: Value| {
        let config = config_of(provider, model).expect("loads");
        config.configured_capabilities(&config.model)
    };

    assert!(stated(
        json!({"capabilities": echo_and_parts.clone()}),
        json!({})
    ));
    assert!(stated(
        json!({}),
        json!({"capabilities": echo_and_parts.clone()})
    ));
    assert!(stated(
        json!({"capabilities": {"parts": ["text"]}}),
        json!({"capabilities": {"reasoning": {"echo": "none", "efforts": ["low"]}}})
    ));
    assert!(
        !stated(
            json!({"capabilities": {"reasoning": {"echo": "none"}, "parts": ["text"]}}),
            json!({})
        ),
        "the catalog lists levels"
    );
    assert!(!stated(json!({}), json!({})));
    assert!(!stated(
        json!({"capabilities": {"parts": ["text"]}}),
        json!({})
    ));
    assert!(!stated(
        json!({"capabilities": {"reasoning": {"echo": "none"}}}),
        json!({})
    ));
    assert!(
        !stated(
            json!({"capabilities": echo_and_parts.clone()}),
            json!({"request": {"tool_choice": "auto"}})
        ),
        "the catalog could refuse the knob"
    );
    assert!(stated(
        json!({"capabilities": echo_and_parts.clone()}),
        json!({"request": {"seed": 1, "max_completion_tokens": 10}})
    ));
    assert!(stated(
        json!({"capabilities": {
            "reasoning": {"echo": "none", "efforts": []}, "parts": ["text"],
            "request_params": ["response_format"]
        }}),
        json!({"request": {"response_format": "text"}})
    ));

    let env_only = config_of(json!({}), json!({})).expect("loads");
    let mut elsewhere = env_only.model.clone();
    elsewhere.provider = "not-configured".to_owned();
    assert!(
        !env_only.configured_capabilities(&elsewhere),
        "a provider with no block states nothing"
    );
}

/// A model id may hold a dot, which is not a path separator: the refusal has to
/// find the layer that set the knob, not one of the id's halves.
#[test]
fn a_catalog_refusal_names_the_layer_that_set_a_dotted_models_knob() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    let value = json!({
        "model": {"default": "openai/gpt-4.1"},
        "providers": {"openai": {
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "K",
            "models": {"gpt-4.1": {}}
        }}
    });
    std::fs::write(&path, value.to_string()).expect("write");
    let home = dir.path().join("servo");
    ModelCatalog::from_catalog(
        &json!({"openai": {"models": {"gpt-4.1": {"tool_call": false}}}}).to_string(),
        1,
    )
    .expect("a catalog")
    .save(&ModelCatalog::cache_path(&home))
    .expect("cache");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "sk-test")
        .with_env("SERVO_HOME", home.to_str().expect("utf-8"))
        .with_override(Override {
            key: [
                "providers",
                "openai",
                "models",
                "gpt-4.1",
                "request",
                "tool_choice",
            ]
            .map(str::to_owned)
            .to_vec(),
            value: json!("auto"),
        });

    let error = load(&sources, None).expect_err("the model takes no tools");

    assert!(error.to_string().starts_with("Error: -c "), "{error}");
}

#[test]
fn the_form_of_a_structured_answer_follows_the_host_of_the_base_url() {
    let newer = |api: &str, base_url: &str| {
        profile(&loaded(
            json!({"api": api, "base_url": base_url}),
            json!({}),
        ))
        .dialect
        .google_response_format
    };
    let google = "https://generativelanguage.googleapis.com/v1beta";
    assert!(newer("generate_content", google));
    assert!(!newer(
        "generate_content",
        "https://gateway.example.com/v1beta"
    ));
    assert!(!newer("chat_completions", google));
}
