//! What a model endpoint implements.

use crate::protocol::{ModelDelta, ModelRequest, ReasoningEffort, WireRequest};
use async_trait::async_trait;
use futures::stream::BoxStream;
use tokio_util::sync::CancellationToken;

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::Result;

/// One endpoint a provider factory is asked to serve.
///
/// The host resolves keys and config into this type so a plugin never depends on
/// the host's configuration types.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderEndpoint {
    /// The configured `api` dialect id this endpoint speaks.
    pub api: String,
    /// The base URL, without the client's trailing path.
    pub base_url: Option<String>,
    /// The resolved API key, when the endpoint requires one.
    pub api_key: Option<String>,
    /// Provider-specific knobs passed through to the wire body.
    pub extra_body: Map<String, Value>,
    /// Additional request headers.
    pub headers: BTreeMap<String, String>,
}

impl ProviderEndpoint {
    /// An endpoint speaking `api` with defaults for the rest.
    #[must_use]
    pub fn new(api: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            base_url: None,
            api_key: None,
            extra_body: Map::new(),
            headers: BTreeMap::new(),
        }
    }
}

const REDACTED: &str = "[redacted]";

/// `url` as it may be printed: its userinfo, query, and fragment can each hold a
/// credential, so only the scheme, host, and path survive.
#[doc(hidden)]
#[must_use]
pub fn redacted_url(url: &str) -> String {
    let (scheme, rest) = url.split_at(url.find("://").map_or(0, |at| at + 3));
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let authority = match authority.rsplit_once('@') {
        Some((_, host)) => format!("{REDACTED}@{host}"),
        None => authority.to_owned(),
    };
    let path = match path.find(['?', '#']) {
        Some(at) => format!("{}{REDACTED}", &path[..=at]),
        None => path.to_owned(),
    };
    format!("{scheme}{authority}{path}")
}

/// Every credential an endpoint can expose, derived once for error, log, and
/// session redaction.
///
/// The derivation covers URL userinfo, query, and fragment tails, the resolved
/// API key, header values, and string leaves in `extra_body`. Values shorter
/// than the shared thresholds are ignored so ordinary words are not mangled.
#[derive(Clone, Debug, Default)]
pub struct EndpointSecrets {
    replacements: Vec<(String, String)>,
    values: Vec<String>,
}

impl EndpointSecrets {
    /// Derive the secrets carried by one configured endpoint.
    #[must_use]
    pub fn derive<'a, I>(
        base_url: Option<&str>,
        api_key: Option<&str>,
        header_values: I,
        extra_body: &Map<String, Value>,
    ) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut map = BTreeMap::<String, String>::new();
        let mut put = |secret: &str, floor: usize, replacement: &str| {
            if secret.is_empty() || secret == REDACTED || secret == "[redacted-url]" {
                return;
            }
            if secret.chars().count() < floor {
                return;
            }
            map.entry(secret.to_owned())
                .or_insert_with(|| replacement.to_owned());
        };
        if let Some(url) = base_url {
            let redacted = redacted_url(url);
            if redacted != url {
                put(url, 1, &redacted);
            }
            let (before_fragment, fragment) = url
                .split_once('#')
                .map_or((url, None), |(before, fragment)| (before, Some(fragment)));
            if let Some(fragment) = fragment {
                put(fragment, 8, REDACTED);
            }
            let (before_query, query) = before_fragment
                .split_once('?')
                .map_or((before_fragment, None), |(before, query)| {
                    (before, Some(query))
                });
            if let Some(query) = query {
                put(query, 8, REDACTED);
                for pair in query.split('&') {
                    if let Some((_, value)) = pair.split_once('=') {
                        put(value, 8, REDACTED);
                    }
                }
            }
            let rest = before_query
                .split_once("://")
                .map_or(before_query, |(_, rest)| rest);
            let authority = rest
                .split_once('/')
                .map_or(rest, |(authority, _)| authority);
            if let Some((userinfo, _)) = authority.rsplit_once('@') {
                put(userinfo, 1, REDACTED);
                if let Some((_, password)) = userinfo.split_once(':') {
                    put(password, 4, REDACTED);
                }
            }
        }
        if let Some(key) = api_key {
            put(key, 1, REDACTED);
        }
        for value in header_values {
            put(value, 4, REDACTED);
        }
        for value in extra_body.values() {
            collect_json_strings(value, &mut |value| put(value, 8, REDACTED));
        }
        let mut replacements: Vec<(String, String)> = map.into_iter().collect();
        replacements.sort_by(|a, b| {
            b.0.chars()
                .count()
                .cmp(&a.0.chars().count())
                .then_with(|| a.0.cmp(&b.0))
        });
        let values = replacements
            .iter()
            .map(|(value, _)| value.clone())
            .collect();
        Self {
            replacements,
            values,
        }
    }

    /// Derive the secrets carried by a provider endpoint.
    #[must_use]
    pub fn from_endpoint(endpoint: &ProviderEndpoint) -> Self {
        Self::derive(
            endpoint.base_url.as_deref(),
            endpoint.api_key.as_deref(),
            endpoint.headers.values().map(String::as_str),
            &endpoint.extra_body,
        )
    }

    /// Replace every credential occurrence in `text`.
    #[must_use]
    pub fn scrub(&self, text: &str) -> String {
        if self.replacements.is_empty() || text.is_empty() {
            return text.to_owned();
        }
        let pattern = self
            .replacements
            .iter()
            .map(|(secret, _)| regex::escape(secret))
            .collect::<Vec<_>>()
            .join("|");
        let regex = regex::Regex::new(&pattern).expect("escaped secret alternation is valid");
        regex
            .replace_all(text, |caps: &regex::Captures<'_>| {
                let matched = &caps[0];
                self.replacements
                    .iter()
                    .find(|(secret, _)| secret == matched)
                    .map_or_else(
                        || matched.to_owned(),
                        |(_, replacement)| replacement.clone(),
                    )
            })
            .into_owned()
    }

    /// The raw credential values, longest first, for session and log redaction.
    #[must_use]
    pub fn values(&self) -> &[String] {
        &self.values
    }
}

fn collect_json_strings(value: &Value, visit: &mut impl FnMut(&str)) {
    match value {
        Value::String(text) => visit(text),
        Value::Array(items) => {
            for item in items {
                collect_json_strings(item, visit);
            }
        }
        Value::Object(object) => {
            for item in object.values() {
                collect_json_strings(item, visit);
            }
        }
        _ => {}
    }
}

/// The key, the base URL, header values, and body values can all carry
/// credentials, so a plugin that logs an endpoint shows only what names them.
impl fmt::Debug for ProviderEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderEndpoint")
            .field("api", &self.api)
            .field("base_url", &self.base_url.as_deref().map(redacted_url))
            .field("api_key", &self.api_key.as_ref().map(|_| REDACTED))
            .field(
                "extra_body",
                &self
                    .extra_body
                    .keys()
                    .map(|name| (name, REDACTED))
                    .collect::<BTreeMap<_, _>>(),
            )
            .field(
                "headers",
                &self
                    .headers
                    .keys()
                    .map(|name| (name, REDACTED))
                    .collect::<BTreeMap<_, _>>(),
            )
            .finish()
    }
}

/// A plugin-supplied encoder implementation selected by `providers.*.api`.
pub trait ProviderFactory: Send + Sync {
    /// The `api` value this factory implements.
    fn api(&self) -> &str;

    /// Build a provider serving one configured endpoint and model.
    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>>;
}

/// One endpoint dialect, encoding the canonical transcript for the wire.
///
/// A provider is a thin encoder plus a transport. It does not decide the
/// conversation, does not retry (the harness wraps `send` for that), and holds no
/// session state: the canonical transcript belongs to servo, and the provider
/// only ever sees the [`ModelRequest`] it is handed.
///
/// The same implementation serves many endpoints. `providers.<name>.api` in the
/// config picks the implementation, and `id` returns the `api` value, so two
/// configured endpoints sharing a dialect share an `id` but not a `base_url`.
#[async_trait]
pub trait Provider: Send + Sync {
    /// The `api` value this implementation answers to, e.g. `chat_completions`.
    fn id(&self) -> &str;

    /// Encode the canonical request into wire bytes.
    ///
    /// Deterministic: the same request and `encoder_version` must produce
    /// identical bytes, so a stored `body_sha256` can be checked by re-encoding.
    /// That rules out unordered maps and timestamps in anything this touches.
    fn encode(&self, req: &ModelRequest) -> Result<WireRequest>;

    /// Bumped whenever `encode` output changes. Bump it in the same commit as any
    /// change that would alter bytes, so stored hashes stay interpretable.
    fn encoder_version(&self) -> u32;

    /// Whether this dialect can ask for `effort` on the wire.
    ///
    /// The default accepts every level: a model's configured capabilities
    /// decide what is offered, and a dialect that has no such knob refuses
    /// before the request is built.
    fn accepts_reasoning_effort(&self, _effort: &ReasoningEffort) -> Result<()> {
        Ok(())
    }

    /// Send an encoded request and stream deltas back.
    ///
    /// The stream ends after a [`ModelDelta::Finish`]. Cancelling the token must
    /// stop the request promptly, and a stream that is simply dropped must not
    /// leave a task running. `'static` on the stream lets the caller hold it
    /// across turns without borrowing the provider.
    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>>;
}

#[cfg(test)]
mod tests {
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
            Some(
                "https://user:p4ssword@gateway.test/v1?api-key=query-secret&mode=fast#frag-secret",
            ),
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
    fn endpoint_secrets_ignore_short_values_and_keep_the_full_credential_url() {
        let secrets = EndpointSecrets::derive(
            Some("https://user:secret@host.test/v1"),
            None,
            ["abc"],
            &serde_json::json!({"short": "1234567", "long": "long-enough"})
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
}
