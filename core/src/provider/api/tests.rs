use std::collections::BTreeMap;

use serde_json::Map;
use servo_agent_plugin_sdk::{Error, Provider as _, WireRequest};
use tokio_util::sync::CancellationToken;

use super::*;

/// Nothing listens here, so a request that left would fail to connect.
const NOWHERE: &str = "http://127.0.0.1:1/v1";

fn provider(api: &'static Api, key: &str) -> HttpProvider {
    HttpProvider::new(api, NOWHERE, &Map::new(), &BTreeMap::new(), "m", key).expect("builds")
}

/// The headers that hold the key, which the API's version header is not.
fn keyed(api: &Api, base_url: &str, key: &str) -> Vec<(String, bool)> {
    (api.auth)(base_url, &HeaderMap::new(), key)
        .expect("headers")
        .iter()
        .filter(|(name, _)| *name != "anthropic-version")
        .map(|(name, value)| (name.to_string(), value.is_sensitive()))
        .collect()
}

#[test]
fn every_api_marks_its_key_sensitive_and_leaves_an_empty_one_out() {
    for api in BUILT_IN {
        let sent = keyed(api, NOWHERE, "sk-test");
        assert_eq!(sent.len(), 1, "{}: {sent:?}", api.name);
        assert!(sent[0].1, "{}: {sent:?}", api.name);
        assert_eq!(keyed(api, NOWHERE, ""), [], "{}", api.name);
    }
    let both = keyed(&messages::API, "https://openrouter.ai/api/v1", "sk-test");
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both.iter().all(|(_, sensitive)| *sensitive), "{both:?}");
}

#[tokio::test]
async fn a_key_no_header_can_hold_is_refused_before_anything_is_sent() {
    for api in BUILT_IN {
        let sent = provider(api, "sk-test\r")
            .send(WireRequest::new(Vec::new()), CancellationToken::new())
            .await;
        let Err(error) = sent else {
            panic!("{}: refused", api.name);
        };
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("provider's key")),
            "{}: {error:?}",
            api.name
        );
        assert!(!error.to_string().contains("sk-test"), "{error}");
    }
}

#[test]
fn printing_a_provider_names_no_key_and_no_place_it_came_from() {
    for api in BUILT_IN {
        let printed = format!("{:?}", provider(api, "sk-test"));
        assert!(printed.starts_with(api.type_name), "{printed}");
        assert!(!printed.contains("sk-test"), "{printed}");
        assert!(!printed.contains("API_KEY"), "{printed}");
    }
}
