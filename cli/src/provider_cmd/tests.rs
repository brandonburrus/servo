use std::time::SystemTime;

use servo_agent_core::{Sources, load};
use servo_agent_plugin_sdk::{ApiError, ErrorKind, ListedModel};

use servo_agent_core::Preset;

use super::*;

fn config(text: &str) -> Config {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(&path, text).expect("writes");
    let sources = Sources::new(dir.path()).with_user_config(path);
    load(&sources, None).expect("loads")
}

const TWO: &str = r#"{"model": {"default": "a/one"}, "providers": {
    "a": {"base_url": "http://a.test/v1", "models": {"zero": {}, "one": {}}},
    "b": {"base_url": "http://b.test/v1", "models": {"three": {}, "four": {}}},
    "c": {"base_url": "http://c.test/v1", "models": {"five": {}}},
    "d": {"base_url": "http://d.test/v1"}}}"#;

#[test]
fn a_probe_asks_about_the_default_model_or_the_only_one() {
    let config = config(TWO);
    assert_eq!(probed_model(&config, "a").expect("the default").id, "one");
    assert_eq!(probed_model(&config, "c").expect("the only one").id, "five");
    for provider in ["b", "d"] {
        let fail = probed_model(&config, provider).expect_err("cannot choose");
        let said = fail.message();
        assert!(
            said.contains(&format!("-c model.default={provider}/<model>")),
            "{said}"
        );
    }
    let ids: Vec<_> = named_models(&config, "a")
        .into_iter()
        .map(|model| model.id)
        .collect();
    assert_eq!(ids, ["one", "zero"], "the default comes first, once");
}

#[test]
fn the_list_is_described_without_a_claim_about_an_unchecked_key() {
    let listing = |models: Option<Vec<ListedModel>>| ModelListing::new(models, SystemTime::now());
    let one = || Some(vec![ListedModel::new("m")]);
    assert_eq!(
        said_of_list("p", "https://user:pass@h.test/v1", &listing(one())),
        "p lists 1 model at https://[redacted]@h.test/v1."
    );
    let public = said_of_list("p", "https://openrouter.ai/api/v1", &listing(one()));
    assert!(public.contains("the key was not checked"), "{public}");
    let none = said_of_list("p", "https://h.test/v1", &listing(None));
    assert!(none.contains("no list of models"), "{none}");
}

#[test]
fn only_a_failure_of_the_endpoint_exits_1() {
    let key = KeySource::Env("K".to_owned());
    let mut api_error = ApiError::default();
    api_error.error_kind = Some(ErrorKind::new(ErrorKind::INVALID_KEY));
    let rejected = Error::Status {
        status: 401,
        message: "no".to_owned(),
        retry_after_ms: None,
        api_error: Some(Box::new(api_error)),
    };
    assert_eq!(failed("p", &key, rejected).expect("is reported"), 1);
    let unreachable = Error::Connect("refused".to_owned());
    assert_eq!(failed("p", &key, unreachable).expect("is reported"), 1);
    let locked = Error::Secret {
        problem: "no key".to_owned(),
        hint: "store one".to_owned(),
    };
    let fail = failed("p", &key, locked).expect_err("a usage error");
    assert_eq!(fail.message(), "no key (store one)");
    failed("p", &key, Error::Invalid("api".to_owned())).expect_err("a usage error");
}

fn adding(words: &[&str]) -> Result<ProviderAddArgs, Fail> {
    let words = ["provider", "add"].iter().chain(words);
    let parsed = crate::args::parse(words.map(std::ffi::OsString::from))?;
    match parsed {
        crate::args::Command::Provider(ProviderArgs::Add(add)) => Ok(add),
        other => panic!("another command: {other:?}"),
    }
}

#[test]
fn an_add_reads_every_flag_and_refuses_what_contradicts() {
    let add = adding(&[
        "https://llm.test/v1",
        "--name=work",
        "--api",
        "messages",
        "-m",
        "m",
        "--default",
        "--reviewer",
        "--key-env",
        "K",
        "--no-check",
    ])
    .expect("parses");
    assert_eq!(
        add,
        ProviderAddArgs {
            provider: "https://llm.test/v1".to_owned(),
            name: Some("work".to_owned()),
            api: Some("messages".to_owned()),
            model: Some("m".to_owned()),
            default: true,
            reviewer: true,
            key: ProviderKey::Env("K".to_owned()),
            no_check: true,
        }
    );
    for (words, says) in [
        (&[][..], "needs a preset or a URL"),
        (&["a", "b"][..], "takes one provider"),
        (&["openai", "--default"][..], "--default needs the model"),
        (&["openai", "--key-env", "K", "--key-stdin"][..], "both"),
        (&["openai", "--name", ""][..], "--name needs a value"),
    ] {
        let fail = adding(words).expect_err("refused");
        assert!(fail.message().contains(says), "{}", fail.message());
    }
}

#[test]
fn the_key_is_found_only_when_one_variable_of_the_preset_is_set() {
    let google = NewProvider::of(Preset::named("google").expect("a preset"));
    let env = |names: &[&str]| -> BTreeMap<String, String> {
        names
            .iter()
            .map(|name| ((*name).to_owned(), "v".to_owned()))
            .collect()
    };
    let found = found_key(&google, &env(&["GOOGLE_API_KEY"])).expect("one is set");
    assert_eq!(found.as_deref(), Some("GOOGLE_API_KEY"));
    let none = found_key(&google, &env(&[])).expect_err("none is set");
    assert!(none.message().contains("--key-stdin"), "{}", none.message());
    let both = found_key(&google, &env(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]));
    let both = both.expect_err("two are set");
    assert!(both.message().contains("both set"), "{}", both.message());
    let ollama = NewProvider::of(Preset::named("ollama").expect("a preset"));
    assert_eq!(found_key(&ollama, &env(&[])).expect("needs none"), None);
}

#[test]
fn an_add_says_where_the_key_is_and_what_was_checked() {
    let mut provider = NewProvider::of(Preset::named("opencode").expect("a preset"));
    provider.api_key_env = Some("OPENCODE_API_KEY".to_owned());
    provider.model = Some("missing".to_owned());
    let added = Added {
        endpoint: provider.endpoint().expect("whole"),
        path: "/c.json".to_owned(),
    };
    let adding = Adding {
        provider,
        key: None,
    };
    let check = ProviderCheck {
        listing: ModelListing::new(Some(vec![ListedModel::new("m")]), SystemTime::now()),
        key: KeyVerdict::NotChecked,
    };
    let said = said_of_add(&adding, &added, Some(&check));
    for part in [
        "Added opencode, asked over the API of each model's maker, in /c.json",
        "Its key is read from $OPENCODE_API_KEY",
        "It lists 1 model. It has no free way to check a key",
        "Use it with servo --model opencode/missing",
        "missing is not in its list",
    ] {
        assert!(said.contains(part), "{said}");
    }
    let unchecked = said_of_add(&adding, &added, None);
    assert!(unchecked.contains("Neither the address"), "{unchecked}");
}

#[test]
fn an_add_says_what_a_decision_model_is_for() {
    let said = |preset: &str, model: Option<&str>| {
        let mut provider = NewProvider::of(Preset::named(preset).expect("a preset"));
        provider.api_key_env = Some("A_KEY".to_owned());
        provider.model = model.map(str::to_owned);
        let added = Added {
            endpoint: provider.endpoint().expect("whole"),
            path: "/c.json".to_owned(),
        };
        let adding = Adding {
            provider,
            key: None,
        };
        said_of_add(&adding, &added, None)
    };
    for (preset, model, use_of_it) in [
        (
            "typesafe",
            Some("jev-1.16.0"),
            "setting model.permissions to typesafe/jev-1.16.0",
        ),
        (
            "typesafe",
            None,
            "setting model.permissions to typesafe/<model>",
        ),
        (
            "openrouter",
            Some("typesafe/jev-1.16"),
            "setting model.permissions to openrouter/typesafe/jev-1.16",
        ),
        (
            "openrouter",
            Some("typesafe/jev-router"),
            "Use it with servo --model openrouter/typesafe/jev-router",
        ),
        ("openrouter", None, "servo --model openrouter/<model>"),
    ] {
        let text = said(preset, model);
        assert!(text.contains(use_of_it), "{preset} {model:?}: {text}");
    }
}

#[test]
fn an_add_says_who_receives_the_commands_with_the_reviewer() {
    let said = |preset: Option<&str>, url: Option<&str>, model: &str| {
        let mut provider = match preset {
            Some(preset) => NewProvider::of(Preset::named(preset).expect("a preset")),
            None => NewProvider {
                name: "work".to_owned(),
                api: Some("chat_completions".to_owned()),
                preset: None,
                ..NewProvider::of(Preset::named("openai").expect("a preset"))
            },
        };
        provider.base_url = url.map(str::to_owned);
        provider.api_key_env = Some("A_KEY".to_owned());
        provider.model = Some(model.to_owned());
        provider.reviewer = Some(model.to_owned());
        let added = Added {
            endpoint: provider.endpoint().expect("whole"),
            path: "/c.json".to_owned(),
        };
        let adding = Adding {
            provider,
            key: None,
        };
        said_of_add(&adding, &added, None)
    };
    for (preset, url, model, goes) in [
        (
            Some("typesafe"),
            None,
            "jev-1.16.0",
            "goes to TypeSafe, with",
        ),
        (
            Some("openrouter"),
            None,
            "typesafe/jev-1.16",
            "goes to OpenRouter, which passes them on to TypeSafe, with",
        ),
        (
            None,
            Some("https://llm.test/v1"),
            "m",
            "goes to llm.test, with",
        ),
        (
            None,
            Some("http://localhost:1/v1"),
            "m",
            "They stay on this computer",
        ),
        (Some("ollama"), None, "m", "They stay on this computer"),
    ] {
        let text = said(preset, url, model);
        assert!(text.contains(goes), "{text}");
        assert!(
            text.contains(&format!("{model} reviews your commands")),
            "{text}"
        );
        assert!(!text.contains("model.permissions"), "{text}");
    }
}
