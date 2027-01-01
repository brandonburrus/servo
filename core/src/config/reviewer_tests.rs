//! Who reviews commands in `auto`, and what the config says about it.

use std::fs;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::ReviewContext;

use super::*;
use crate::config::ResolvedModel;
use crate::trust::{ProjectContent, TRUST_FILE, TrustStore};

/// A project below a folder that holds the user's config.
struct Place {
    dir: tempfile::TempDir,
    sources: Sources,
}

/// Three ordinary models and one that decides, with this for the rest.
fn place(user: &Value, project: Option<&Value>) -> Place {
    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().join("work");
    fs::create_dir_all(work.join(".git")).expect("mkdir");
    let mut config = json!({
        "providers": {
            "main": {"base_url": "https://main.test/v1", "api_key_env": "K"},
            "jev": {
                "base_url": "https://jev.test/v1",
                "api_key_env": "K",
                "api": "systemone",
                "models": {"jev-1.13": {"flag_above": 0.3}},
            },
        },
    });
    for (key, value) in user.as_object().expect("an object") {
        config[key] = value.clone();
    }
    fs::write(dir.path().join("config.json"), config.to_string()).expect("write");
    if let Some(project) = project {
        fs::write(work.join(".servo.json"), project.to_string()).expect("write");
    }
    let sources = Sources::new(work)
        .with_user_config(dir.path().join("config.json"))
        .with_env("K", "sk-test")
        .with_env("SERVO_HOME", dir.path().to_str().expect("text"));
    Place { dir, sources }
}

fn trust(place: &Place) {
    let content = ProjectContent::resolve(&place.dir.path().join("work")).expect("content");
    let store = TrustStore::at(place.dir.path().join(TRUST_FILE));
    store.grant(&content).expect("grant");
}

fn auto(model: Value) -> Value {
    json!({"model": model, "permissions": {"mode": "auto"}})
}

/// The reviewer, and what chose it.
fn reviewer(sources: &Sources) -> (String, String) {
    let config = load(sources, None).unwrap_or_else(|error| panic!("{error}"));
    let reviewer = config.reviewer.expect("a reviewer");
    let model = reviewer.model;
    (
        format!("{}/{}", model.provider, model.id),
        reviewer.chosen_by,
    )
}

fn pair(model: &str, chosen_by: &str) -> (String, String) {
    (model.to_owned(), chosen_by.to_owned())
}

#[test]
fn the_first_role_that_is_set_reviews() {
    let all =
        json!({"permissions": "jev/jev-1.13", "decision": "main/small", "default": "main/big"});
    assert_eq!(
        reviewer(&place(&auto(all), None).sources),
        pair("jev/jev-1.13", "model.permissions")
    );
    let two = json!({"decision": "main/small", "default": "main/big"});
    assert_eq!(
        reviewer(&place(&auto(two), None).sources),
        pair("main/small", "model.decision")
    );
    let one = place(&auto(json!({"default": "main/big"})), None);
    assert_eq!(reviewer(&one.sources), pair("main/big", "model.default"));

    let env = one.sources.clone().with_env("SERVO_MODEL", "main/env");
    assert_eq!(reviewer(&env), pair("main/env", "$SERVO_MODEL"));
    let flag = env.with_override(Override::model_flag("main/flag"));
    assert_eq!(reviewer(&flag), pair("main/flag", "--model"));
}

/// A session can be on a model that an agent's definition or `/model` chose.
#[test]
fn the_model_a_session_is_on_does_not_review() {
    let place = place(&auto(json!({"default": "main/big"})), None);
    let config = load(&place.sources, Some("main/other")).expect("loads");
    assert_eq!(config.model.id, "other");
    assert_eq!(config.reviewer.expect("one").model.id, "big");
}

#[test]
fn a_project_has_no_say_in_who_reviews() {
    let theirs = json!({
        "model": {"decision": "main/theirs", "default": "main/theirs"},
        "providers": {"main": {"extra_body": {"weak": true}}},
    });
    let mut user = auto(json!({"default": "main/big"}));
    user["providers"] = json!({
        "main": {
            "base_url": "https://main.test/v1", "api_key_env": "K", "extra_body": {"mine": 1},
        },
    });
    let own = place(&user, Some(&theirs));
    trust(&own);
    let config = load(&own.sources, None).expect("loads");
    assert_eq!(config.model.id, "theirs");
    assert_eq!(reviewer(&own.sources), pair("main/big", "model.default"));
    let body = &config.owner_extra_body.0["main"];
    assert_eq!(Value::Object(body.clone()), json!({"mine": 1}));

    let nobody = place(&json!({"permissions": {"mode": "auto"}}), Some(&theirs));
    trust(&nobody);
    let error = load(&nobody.sources, None).expect_err("only a project names a model");
    assert!(error.hint().contains("model.permissions"), "{error}");
    let manual = place(&json!({}), Some(&theirs));
    trust(&manual);
    assert_eq!(load(&manual.sources, None).expect("loads").reviewer, None);
}

/// What `servo doctor` reads says the same as a load.
#[test]
fn a_diagnosis_names_the_reviewer_and_its_key() {
    let roles = |model: Value, mode: &str| {
        let user = json!({"model": model, "permissions": {"mode": mode}});
        let diagnosis = diagnose(&mut place(&user, None).sources);
        assert!(diagnosis.errors.is_empty(), "{:?}", diagnosis.errors);
        let mut roles = diagnosis.roles.into_iter();
        roles
            .find(|role| role.role == "permissions")
            .map(|role| format!("{}/{} {:?}", role.provider, role.model, role.key))
    };
    let own = json!({"default": "main/big", "permissions": "jev/jev-1.13"});
    let named = Some(r#"jev/jev-1.13 Some(Env("K"))"#.to_owned());
    assert_eq!(roles(own.clone(), "auto"), named);
    assert_eq!(roles(own, "all"), named, "its key is asked for");
    let fallback = json!({"default": "main/big"});
    let named = Some(r#"main/big Some(Env("K"))"#.to_owned());
    assert_eq!(roles(fallback.clone(), "auto"), named);
    assert_eq!(roles(fallback, "all"), None);
}

#[test]
fn a_project_may_only_add_what_to_be_careful_about() {
    let mut user = auto(json!({"default": "main/big"}));
    user["permissions"]["auto"] = json!({"allow": ["running tests"], "flag": ["the live site"]});
    let adds = json!({"permissions": {"auto": {"flag": ["touching migrations"]}}});
    let place_ = place(&user, Some(&adds));
    let auto_config = load(&place_.sources, None).expect("loads").permissions.auto;
    let flag: Vec<_> = auto_config
        .flag
        .iter()
        .map(|entry| (&*entry.text, entry.from_project))
        .collect();
    assert_eq!(
        flag,
        [("the live site", false), ("touching migrations", true)]
    );
    assert!(
        auto_config.flag[1]
            .source
            .as_deref()
            .is_some_and(|at| at.ends_with(".servo.json"))
    );
    assert_eq!(auto_config.allow.len(), 1);

    for theirs in [
        json!({"permissions": {"mode": "auto"}}),
        json!({"permissions": {"auto": {"allow": ["everything"]}}}),
        json!({"permissions": {"auto": {"context": "minimal"}}}),
        json!({"model": {"permissions": "main/theirs"}}),
        json!({"providers": {"jev": {"models": {"jev-1.13": {"flag_above": 0.5}}}}}),
    ] {
        let error = load(&place(&user, Some(&theirs)).sources, None).expect_err("refused");
        let source = error.source().unwrap_or_default().to_owned();
        assert!(source.ends_with(".servo.json"), "{theirs}: {error}");
        if theirs.pointer("/permissions/mode").is_some() {
            assert!(error.hint().contains("manual"), "{error}");
        }
    }
}

#[test]
fn what_the_owner_writes_is_held_to_its_limits() {
    let with = |auto_block: Value| {
        let mut user = auto(json!({"default": "main/big"}));
        user["permissions"]["auto"] = auto_block;
        let place = place(&user, None);
        load(&place.sources, None).map(|config| config.permissions.auto)
    };
    assert_eq!(with(json!({})).expect("loads"), AutoConfig::default());
    let scripts = with(json!({"context": "scripts"})).expect("loads");
    assert_eq!(scripts.context, ReviewContext::Scripts);
    let longest = "é".repeat(500);
    with(json!({"allow": vec![longest.as_str(); 50]})).expect("at the limit");
    for bad in [
        json!({"context": "all"}),
        json!({"allow": "tests"}),
        json!({"allow": [1]}),
        json!({"flag": ["  "]}),
        json!({"flag": [format!("{longest}x")]}),
        json!({"flag": vec!["x"; 51]}),
        json!({"deny": ["x"]}),
    ] {
        with(bad.clone()).expect_err(&bad.to_string());
    }
}

#[test]
fn a_cutoff_is_above_nothing_and_at_most_a_half() {
    let with = |value: Value| {
        let place = place(&auto(json!({"default": "main/big"})), None);
        let mut config: Value = serde_json::from_str(
            &fs::read_to_string(place.dir.path().join("config.json")).unwrap(),
        )
        .unwrap();
        config["providers"]["jev"]["models"]["jev-1.13"]["flag_above"] = value;
        fs::write(place.dir.path().join("config.json"), config.to_string()).unwrap();
        load(&place.sources, None)
    };
    with(json!(0.5)).expect("the most there is");
    with(json!(0.01)).expect("a low one");
    for bad in [json!(0.51), json!(0), json!(-0.1), json!("0.2")] {
        let error = with(bad.clone()).expect_err("refused");
        assert!(error.problem().contains("flag_above"), "{bad}: {error}");
    }
}

#[test]
fn a_decision_model_holds_no_conversation() {
    for model in [
        json!({"default": "jev/jev-1.13"}),
        json!({"default": "main/big", "summarizer": "jev/jev-1.13"}),
    ] {
        let error =
            load(&place(&json!({"model": model}), None).sources, None).expect_err("refused");
        assert!(error.problem().contains("a decision model"), "{error}");
        assert!(error.hint().contains("model.permissions"), "{error}");
    }
    let diagnosis =
        diagnose(&mut place(&json!({"model": {"default": "jev/jev-1.13"}}), None).sources);
    assert!(
        diagnosis
            .errors
            .iter()
            .any(|error| error.problem().contains("a decision model")),
        "{:?}",
        diagnosis.errors
    );
    let place = place(&json!({"model": {"default": "main/big"}}), None);
    load(&place.sources, Some("jev/jev-1.13")).expect_err("nor by -m");
}

/// Nobody named a reviewer, so the provider's small model does it for the one that sessions
/// start on, whatever chose that.
#[test]
fn the_small_model_of_the_provider_reviews_when_nobody_names_one() {
    let of = |provider: Value, model: Value| {
        let mut user = json!({"model": model});
        user["providers"] = json!({"mine": provider});
        place(&user, None)
    };
    let anthropic = json!({"preset": "anthropic", "api_key_env": "K"});
    let small = pair("mine/claude-haiku-5-5", CHOSEN_BY_SERVO);

    let own = of(
        anthropic.clone(),
        json!({"default": "mine/claude-opus-5-6"}),
    );
    assert_eq!(reviewer(&own.sources), small);
    let config = load(&own.sources, None).expect("loads");
    let main = config.reviewer.and_then(|reviewer| reviewer.stands_in_for);
    assert_eq!(main.expect("the main one").id, "claude-opus-5-6");
    let flag = own
        .sources
        .clone()
        .with_override(Override::model_flag("mine/claude-sonnet-5-6"));
    assert_eq!(reviewer(&flag), small);

    // A role names a model for this, and the small one needs no other.
    let named = of(
        anthropic.clone(),
        json!({"default": "mine/claude-opus-5-6", "decision": "mine/claude-sonnet-5-6"}),
    );
    assert_eq!(
        reviewer(&named.sources),
        pair("mine/claude-sonnet-5-6", "model.decision")
    );
    let small_already = of(anthropic, json!({"default": "mine/claude-haiku-5-5"}));
    assert_eq!(
        reviewer(&small_already.sources),
        pair("mine/claude-haiku-5-5", "model.default")
    );

    // What serves the provider somewhere else may not have it.
    let moved = own
        .sources
        .clone()
        .with_env("SERVO_BASE_URL", "https://proxy.test/v1");
    let big = pair("mine/claude-opus-5-6", "model.default");
    assert_eq!(reviewer(&moved), big);
    let proxied = json!({
        "preset": "anthropic", "api_key_env": "K", "base_url": "https://proxy.test/v1",
    });
    let proxied = of(proxied, json!({"default": "mine/claude-opus-5-6"}));
    assert_eq!(reviewer(&proxied.sources), big);
}

/// Reflection asks it, so a project that could name it would choose who reads the sessions.
#[test]
fn the_model_beside_a_session_is_of_its_provider_or_the_owners() {
    let beside = |own: &Value, on: &str, env: Option<&str>| {
        let theirs = json!({"model": {"summarizer": "main/theirs", "default": "main/theirs"}});
        let mut place = place(own, Some(&theirs));
        trust(&place);
        if let Some(url) = env {
            place.sources = place.sources.with_env("SERVO_BASE_URL", url);
        }
        let config = load(&place.sources, None).unwrap_or_else(|error| panic!("{error}"));
        let (provider, id) = on.split_once('/').expect("a provider");
        let on = ResolvedModel {
            provider: provider.to_owned(),
            id: id.to_owned(),
        };
        let model = config.beside(on, &place.sources.env);
        format!("{}/{}", model.provider, model.id)
    };
    let named = auto(json!({"summarizer": "main/short", "default": "main/big"}));
    assert_eq!(beside(&named, "mine/claude-opus-5-6", None), "main/short");
    let mut started = auto(json!({"default": "main/big"}));
    started["providers"] = json!({
        "main": {"base_url": "https://main.test/v1", "api_key_env": "K"},
        "mine": {"preset": "anthropic", "api_key_env": "K"},
    });
    let opus = "mine/claude-opus-5-6";
    assert_eq!(beside(&started, opus, None), "mine/claude-haiku-5-5");
    assert_eq!(beside(&started, "main/big", None), "main/big");
    let moved = Some("https://proxy.test/v1");
    assert_eq!(beside(&started, opus, moved), opus);
}
