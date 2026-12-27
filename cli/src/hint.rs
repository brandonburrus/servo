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
    /// The configured prefix, before the dialect's own path, without the userinfo,
    /// query, and fragment that can hold credentials.
    pub base_url: String,
    /// Where the key is read from: a variable or a keychain secret name.
    pub key: KeyHint,
}

/// Where a provider's key comes from, as a hint names it.
#[derive(Clone, Debug)]
pub(crate) enum KeyHint {
    /// None, for a server on this machine.
    Unneeded,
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

/// The API that is a program on this machine and not an address.
const COPILOT: &str = "copilot";

/// The next step for a failure of GitHub Copilot, which has no address or key to check.
fn copilot_error(kind: &str, status: Option<u16>) -> Option<&'static str> {
    Some(match (kind, status) {
        ("invalid_key", _) | (_, Some(401)) => "sign in again with copilot login",
        ("quota", _) => {
            "the account has no AI credits left: see github.com/settings/copilot for when they \
             reset, or pick a model of another provider with -m"
        }
        ("rate_limit", _) | (_, Some(429)) => {
            "GitHub is limiting this account: wait, or pick another model with -m"
        }
        (_, Some(403)) => {
            "the account's plan or its organization may not allow this model: check \
             github.com/settings/copilot, or pick another model with -m"
        }
        ("context_length", _) => {
            "the request is longer than the model's context window: summarize older messages with \
             /compact in the terminal UI, or pick a model with a larger window with -m"
        }
        ("connect" | "timeout" | "process", _) => {
            "check that copilot works by itself in this terminal, and update it with copilot update"
        }
        _ => return None,
    })
}

/// The next step for a `model.error`, or `None` when the failure says nothing
/// about the configuration.
pub(crate) fn model_error(kind: &str, status: Option<u16>, context: &Context) -> Option<String> {
    let key = context.key();
    if context.api == COPILOT {
        return copilot_error(kind, status).map(str::to_owned);
    }
    let hint = match (kind, status) {
        ("invalid_key", _) | ("http_status" | "invalid_request", Some(401 | 403)) => match &context.key {
            KeyHint::Unneeded => format!(
                "servo sends this server no key: if it wants one, name the variable that holds it in {key}api_key_env"
            ),
            KeyHint::Env(variable) => format!(
                "{key}api_key_env names ${variable}: check that it is set in this shell and holds a current key"
            ),
            KeyHint::Secret { name, default } => {
                let setting = if *default {
                    format!("{key}api_key_secret defaults to the keychain secret {name}")
                } else {
                    format!("{key}api_key_secret names the keychain secret {name}")
                };
                format!(
                    "{setting}: check it exists and is current, or store it with servo secret set {name}"
                )
            }
        },
        ("http_status" | "invalid_request", Some(404 | 405)) => {
            let ending = match api_path(&context.api) {
                Some(path) => format!("it has to end where the endpoint's own {path} begins"),
                None => format!("check that it is what the {} api expects", context.api),
            };
            format!(
                "{key}base_url is {}: {ending}; if it does, check that the endpoint has this model",
                context.base_url
            )
        }
        ("http_status" | "invalid_request", Some(400 | 422)) => format!(
            "the endpoint rejected the request body: check {}model and any extra_body",
            key
        ),
        ("rate_limit", _) | ("http_status", Some(429)) => {
            "the endpoint is limiting this account: wait for the limit to reset, raise it with the provider, or pick another model with -m"
                .to_owned()
        }
        ("overloaded", _) => {
            "the endpoint is overloaded and servo has already retried: try again later, or pick another model with -m"
                .to_owned()
        }
        ("server", _) | ("http_status", Some(500..=599)) => {
            "the endpoint failed and servo has already retried: check the provider's status page"
                .to_owned()
        }
        ("quota", _) => {
            let source = match &context.key {
                KeyHint::Unneeded => format!("{key}api_key_env"),
                KeyHint::Env(variable) => format!("{key}api_key_env (${variable})"),
                KeyHint::Secret { name, .. } => format!("{key}api_key_secret ({name})"),
            };
            format!(
                "the account is out of quota or credit, so servo did not retry: add credit or raise the limit with the provider, or point {source} at another key"
            )
        }
        ("context_length", _) => {
            "the request is longer than the model's context window: summarize older messages with /compact in the terminal UI, or pick a model with a larger window with -m or the model config key"
                .to_owned()
        }
        ("connect" | "timeout", _) => format!(
            "check the host in {}base_url ({}) and that the network reaches it",
            key, context.base_url
        ),
        ("decode" | "stream", _) => format!(
            "the endpoint answered outside the {} dialect: check what {}base_url serves",
            context.api, key
        ),
        _ => return None,
    };
    Some(hint)
}

/// What a built-in API adds after `base_url`, or `None` for a plugin's API.
fn api_path(api: &str) -> Option<&'static str> {
    Some(match api {
        "chat_completions" => "/chat/completions",
        "messages" => "/messages",
        "responses" => "/responses",
        "generate_content" => "/models",
        "interactions" => "/interactions",
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
