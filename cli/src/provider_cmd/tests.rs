use std::time::SystemTime;

use servo_agent_core::{Sources, load};
use servo_agent_sdk::{ApiError, ListedModel};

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
