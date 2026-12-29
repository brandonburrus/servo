use serde_json::json;

use super::*;

fn read(settings: Value) -> Result<Settings> {
    let Value::Object(settings) = settings else {
        panic!("an object");
    };
    Settings::read(&PluginConfig::new(settings))
}

#[test]
fn a_key_is_the_stored_secret_of_its_service_without_a_setting() {
    let settings = read(json!({
        "strategy": "tavily",
        "exa": { "api_key_env": "EXA" },
        "firecrawl": { "api_key_secret": "mine" },
    }))
    .expect("settings");
    assert_eq!(settings.strategy, Some(Service::Tavily));
    assert_eq!(
        settings.key(Service::Tavily),
        Some(KeyPlace::Secret("search/tavily"))
    );
    assert_eq!(settings.key(Service::Exa), Some(KeyPlace::Variable("EXA")));
    assert_eq!(
        settings.key(Service::Firecrawl),
        Some(KeyPlace::Secret("mine"))
    );
    assert_eq!(settings.key(Service::Searxng), None);
    assert_eq!(settings.variables().collect::<Vec<_>>(), ["EXA"]);
}

#[test]
fn settings_that_cannot_work_are_refused() {
    let refused = [
        (json!({"strategy": "bing"}), "bing"),
        (json!({"strategy": "exa-free"}), "exa-free"),
        (
            json!({"exa": {"api_key_env": "A", "api_key_secret": "b"}}),
            "ambiguous",
        ),
        (json!({"exa": {"api_key_env": " "}}), "names no key"),
        (json!({"searxng": {"url": "ftp://a"}}), "https://"),
        (json!({"other": 1}), "other"),
    ];
    for (settings, why) in refused {
        let error = read(settings).expect_err("refused").to_string();
        assert!(error.contains(why), "{error}");
    }
    assert!(Settings::of(Map::from_iter([("other".to_owned(), json!(1))])).is_none());
}

#[test]
fn an_address_of_a_server_has_nothing_that_should_not_be_sent() {
    assert_eq!(
        server(" http://192.168.1.4:8080/searx/ ").as_deref(),
        Ok("http://192.168.1.4:8080/searx")
    );
    for typed in [
        "search.example.com",
        "file:///etc",
        "https://me@a.com",
        "https://me:pw@a.com",
        "https://a.com/?q=1",
        "https://a.com/#x",
    ] {
        assert!(server(typed).is_err(), "{typed}");
    }
}
