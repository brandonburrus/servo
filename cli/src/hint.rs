//! The hint under a model-endpoint failure.
//!
//! A failure line alone says what broke, not what to change: `http 404: Not
//! Found` is the same message whether the host is wrong, the path is wrong, or
//! the gateway routes something else. The hint names the config key that
//! decided it, because that is the only thing the person can act on.

/// The resolved endpoint, as the CLI prints it back in a hint.
#[derive(Clone, Debug)]
pub(crate) struct Context {
    /// The provider name, which is the key under `providers`.
    pub provider: String,
    /// The api the encoder speaks.
    pub api: String,
    /// The configured prefix, before the dialect's own path.
    pub base_url: String,
    /// Where the key is read from: a variable or a keychain secret name.
    pub key: KeyHint,
}

/// Where a provider's key comes from, as a hint names it.
#[derive(Clone, Debug)]
pub(crate) enum KeyHint {
    /// An environment variable.
    Env(String),
    /// A keychain secret; `default` is the implicit `provider/<name>` source.
    Secret { name: String, default: bool },
}

impl Context {
    fn key(&self) -> String {
        format!("providers.{}.", self.provider)
    }
}

/// The next step for a `model.error`, or `None` when the failure says nothing
/// about the configuration.
pub(crate) fn model_error(kind: &str, status: Option<u16>, context: &Context) -> Option<String> {
    let key = context.key();
    let hint = match (kind, status) {
        ("http_status", Some(401 | 403)) => match &context.key {
            KeyHint::Env(variable) => format!(
                "`{key}api_key_env` names `${variable}`: check that it is set in this shell and holds a current key"
            ),
            KeyHint::Secret { name, default } => {
                let setting = if *default {
                    format!("`{key}api_key_secret` defaults to the keychain secret `{name}`")
                } else {
                    format!("`{key}api_key_secret` names the keychain secret `{name}`")
                };
                format!(
                    "{setting}: check it exists and is current, or store it with `servo secret set {name}`"
                )
            }
        },
        ("http_status", Some(404 | 405)) => format!(
            "`{}base_url` is `{}`: it has to end where the endpoint's own `/chat/completions` begins",
            key, context.base_url
        ),
        ("http_status", Some(400 | 422)) => format!(
            "the endpoint rejected the request body: check `{}model` and any `extra_body`",
            key
        ),
        ("http_status", Some(429)) => {
            "the endpoint is rate limiting and servo has already retried: wait, or raise the account's limit"
                .to_owned()
        }
        ("http_status", Some(500..=599)) => {
            "the endpoint failed and servo has already retried: check the provider's status page"
                .to_owned()
        }
        ("http_status", _) => return None,
        ("quota", _) => {
            let source = match &context.key {
                KeyHint::Env(variable) => format!("`{key}api_key_env` (`${variable}`)"),
                KeyHint::Secret { name, .. } => format!("`{key}api_key_secret` (`{name}`)"),
            };
            format!(
                "the account is out of quota or credit, so servo did not retry: add credit or raise the limit with the provider, or point {source} at another key"
            )
        }
        ("context_length", _) => {
            "the request is longer than the model's context window: summarize older messages with `/compact` in the terminal UI, or pick a model with a larger window with `-m` or the `model` config key"
                .to_owned()
        }
        ("connect" | "timeout", _) => format!(
            "check the host in `{}base_url` (`{}`) and that the network reaches it",
            key, context.base_url
        ),
        ("decode" | "stream", _) => format!(
            "the endpoint answered outside the `{}` dialect: check what `{}base_url` serves",
            context.api, key
        ),
        _ => return None,
    };
    Some(hint)
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::ErrorKind;

    use super::*;

    fn context() -> Context {
        Context {
            provider: "gw".to_owned(),
            api: "chat_completions".to_owned(),
            base_url: "https://gw.example/openai/v1".to_owned(),
            key: KeyHint::Env("GW_API_KEY".to_owned()),
        }
    }

    fn hint(kind: &str, status: Option<u16>) -> String {
        model_error(kind, status, &context()).expect("a hint")
    }

    #[test]
    fn a_wrong_path_points_at_the_base_url_that_decided_it() {
        let hint = hint("http_status", Some(404));
        assert!(hint.contains("providers.gw.base_url"), "{hint}");
        assert!(hint.contains("https://gw.example/openai/v1"), "{hint}");
    }

    #[test]
    fn a_rejected_key_names_the_variable_and_not_the_key() {
        let hint = hint("http_status", Some(401));
        assert!(hint.contains("$GW_API_KEY"), "{hint}");
        assert!(hint.contains("providers.gw.api_key_env"), "{hint}");
        assert!(!hint.contains("sk-"), "{hint}");
    }

    #[test]
    fn a_rejected_keychain_key_names_the_secret_and_the_command() {
        let mut context = context();
        context.key = KeyHint::Secret {
            name: "provider/gw".to_owned(),
            default: true,
        };
        let hint = model_error("http_status", Some(401), &context).expect("a hint");
        assert!(hint.contains("providers.gw.api_key_secret"), "{hint}");
        assert!(hint.contains("provider/gw"), "{hint}");
        assert!(hint.contains("servo secret set provider/gw"), "{hint}");

        context.key = KeyHint::Secret {
            name: "team/gw".to_owned(),
            default: false,
        };
        let hint = model_error("http_status", Some(403), &context).expect("a hint");
        assert!(hint.contains("team/gw"), "{hint}");
        assert!(hint.contains("servo secret set team/gw"), "{hint}");
    }

    #[test]
    fn a_body_the_endpoint_refuses_points_at_the_model() {
        for status in [400, 422] {
            let hint = hint("http_status", Some(status));
            assert!(hint.contains("providers.gw.model"), "{hint}");
        }
    }

    #[test]
    fn unreachable_and_slow_endpoints_point_at_the_host() {
        for kind in ["connect", "timeout"] {
            let hint = hint(kind, None);
            assert!(hint.contains("https://gw.example/openai/v1"), "{hint}");
        }
    }

    #[test]
    fn a_retry_that_already_failed_says_where_to_look_next() {
        let limited = hint("http_status", Some(429));
        assert!(limited.contains("rate limiting"), "{limited}");
        assert!(limited.contains("already retried"), "{limited}");

        let failed = hint("http_status", Some(503));
        assert!(failed.contains("provider's status page"), "{failed}");
    }

    #[test]
    fn an_answer_outside_the_dialect_names_the_api_and_the_base_url() {
        for kind in ["decode", "stream"] {
            let hint = hint(kind, None);
            assert!(hint.contains("chat_completions"), "{hint}");
            assert!(hint.contains("providers.gw.base_url"), "{hint}");
        }
    }

    /// A spent quota is filed under its own kind, so it needs its own line:
    /// waiting does not bring credit back.
    #[test]
    fn a_spent_quota_names_the_key_whose_account_ran_out() {
        let said = hint(ErrorKind::QUOTA, Some(429));
        assert!(said.contains("quota"), "{said}");
        assert!(said.contains("providers.gw.api_key_env"), "{said}");
        assert!(said.contains("$GW_API_KEY"), "{said}");
        assert!(!said.contains("already retried"), "{said}");

        let mut context = context();
        context.key = KeyHint::Secret {
            name: "team/gw".to_owned(),
            default: false,
        };
        let said = model_error(ErrorKind::QUOTA, Some(429), &context).expect("a hint");
        assert!(said.contains("providers.gw.api_key_secret"), "{said}");
        assert!(said.contains("team/gw"), "{said}");
    }

    /// A request past the window is not fixed by checking the body, so the line
    /// says what makes room.
    #[test]
    fn an_over_long_request_says_how_to_make_room() {
        for status in [Some(400), Some(413), None] {
            let said = hint(ErrorKind::CONTEXT_LENGTH, status);
            assert!(said.contains("context window"), "{said}");
            assert!(said.contains("/compact"), "{said}");
            assert!(said.contains("-m"), "{said}");
        }
    }

    #[test]
    fn an_unexplained_failure_gets_no_hint_rather_than_a_wrong_one() {
        assert_eq!(model_error("http_status", Some(418), &context()), None);
        assert_eq!(model_error("other", None, &context()), None);
        assert_eq!(model_error("process", None, &context()), None);
    }
}
