//! What Servo knows about the providers it ships support for: the API each is best
//! asked over, its address, where its key usually is, and how it caches prompts.
//!
//! An entry takes these from the preset it names, or, when it says neither `preset`
//! nor `api`, from the provider whose address it holds. Whatever the entry says itself
//! wins.

use super::{
    CacheMode, DEFAULT_API, GENERATE_CONTENT_API, INTERACTIONS_API, MESSAGES_API, RESPONSES_API,
    SYSTEMONE_API,
};

/// What the `copilot` plugin serves.
const COPILOT_API: &str = "copilot";

/// One provider Servo ships support for.
#[derive(Debug, PartialEq, Eq)]
pub struct Preset {
    /// What `preset` in a config names, and what the entry is called by default.
    pub name: &'static str,
    /// What the provider calls itself.
    pub title: &'static str,
    /// The API a model is asked over when nothing says otherwise.
    pub api: &'static str,
    /// Whether that depends on who made the model, as it does behind a gateway.
    pub by_maker: bool,
    /// Where requests go.
    pub base_url: &'static str,
    /// Where they go instead, by API.
    pub base_url_by_api: &'static [(&'static str, &'static str)],
    /// The environment variables its key is usually in. A server on this machine has
    /// none, and needs no key.
    pub key_env: &'static [&'static str],
    /// The provider's id in the models.dev catalog, when it is listed there.
    pub catalog: Option<&'static str>,
    /// Whether `chat_completions` there takes a key that names the conversation a
    /// prompt cache belongs to.
    pub(crate) chat_cache_key: bool,
    /// The header that names the conversation in each request, when it goes by one. The
    /// OpenCode ones choose by it where a request goes, and with that what is cached.
    pub(crate) session_header: Option<&'static str>,
    /// Whether it is reached through a program that holds a sign-in of its own, so that
    /// a key is optional.
    pub signs_in: bool,
    /// What a person calls each of its models that no catalog names, by id.
    pub(crate) model_titles: &'static [(&'static str, &'static str)],
    /// What it calls each version of TypeSafe's Jev it serves over `systemone`, which
    /// all cost [`JEV_PRICE`]. Empty where Jev is not served that way.
    pub(crate) jev: &'static [&'static str],
    /// Its small models, which review commands when the config names no reviewer. Each
    /// stands beside what the ids of the larger ones it is for begin with, so that a
    /// gateway sends nothing to a maker who does not get the conversation already.
    pub(crate) small: &'static [(&'static str, &'static str)],
}

/// What a million tokens of input and of output cost with Jev, in dollars: the same
/// wherever a preset reaches it. The models.dev catalog does not list it.
pub(crate) const JEV_PRICE: (f64, f64) = (0.042, 0.0);

/// The versions of Jev, as the gateways of OpenCode call them.
const OPENCODE_JEV: &[&str] = &["jev-1.13", "jev-1.14", "jev-1.16"];

/// A hosted provider with one API and one address.
const fn hosted(
    name: &'static str,
    title: &'static str,
    api: &'static str,
    base_url: &'static str,
    key_env: &'static [&'static str],
) -> Preset {
    Preset {
        name,
        title,
        api,
        by_maker: false,
        base_url,
        base_url_by_api: &[],
        key_env,
        catalog: Some(name),
        chat_cache_key: false,
        session_header: None,
        signs_in: false,
        model_titles: &[],
        jev: &[],
        small: &[],
    }
}

/// The same provider with `small` for all of its models.
const fn with_small(preset: Preset, small: &'static [(&'static str, &'static str)]) -> Preset {
    Preset { small, ..preset }
}

/// The small models of the gateways of OpenCode.
const OPENCODE_SMALL: &[(&str, &str)] = &[
    ("claude-", "claude-haiku-5-5"),
    ("gpt-", "gpt-6-luna"),
    ("glm-", "glm-5.3-flash"),
];

/// A server on this machine.
const fn local(name: &'static str, title: &'static str, base_url: &'static str) -> Preset {
    Preset {
        catalog: None,
        ..hosted(name, title, DEFAULT_API, base_url, &[])
    }
}

/// Every preset, in the order they are offered.
pub static PRESETS: &[Preset] = &[
    with_small(
        hosted(
            "anthropic",
            "Anthropic",
            MESSAGES_API,
            "https://api.anthropic.com/v1",
            &["ANTHROPIC_API_KEY"],
        ),
        &[("", "claude-haiku-5-5")],
    ),
    with_small(
        hosted(
            "openai",
            "OpenAI",
            RESPONSES_API,
            "https://api.openai.com/v1",
            &["OPENAI_API_KEY"],
        ),
        &[("", "gpt-6-luna")],
    ),
    with_small(
        hosted(
            "google",
            "Google",
            INTERACTIONS_API,
            "https://generativelanguage.googleapis.com/v1",
            &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        ),
        &[("", "gemini-3.5-flash-lite")],
    ),
    hosted(
        "xai",
        "xAI",
        RESPONSES_API,
        "https://api.x.ai/v1",
        &["XAI_API_KEY"],
    ),
    with_small(
        hosted(
            "deepseek",
            "DeepSeek",
            DEFAULT_API,
            "https://api.deepseek.com",
            &["DEEPSEEK_API_KEY"],
        ),
        &[("", "deepseek-v4-flash")],
    ),
    Preset {
        chat_cache_key: true,
        small: &[("", "mistral-5-flash")],
        ..hosted(
            "mistral",
            "Mistral",
            DEFAULT_API,
            "https://api.mistral.ai/v1",
            &["MISTRAL_API_KEY"],
        )
    },
    Preset {
        catalog: Some("moonshotai"),
        small: &[("", "kimi-k3.2-flash")],
        ..hosted(
            "moonshot",
            "Moonshot AI",
            DEFAULT_API,
            "https://api.moonshot.ai/v1",
            &["MOONSHOT_API_KEY"],
        )
    },
    with_small(
        hosted(
            "zai",
            "Z.ai",
            DEFAULT_API,
            "https://api.z.ai/api/paas/v4",
            &["ZHIPU_API_KEY"],
        ),
        &[("", "glm-5.3-flash")],
    ),
    Preset {
        catalog: Some("zai-coding-plan"),
        small: &[("", "glm-5.3-flash")],
        ..hosted(
            "zai-coding",
            "Z.ai Coding Plan",
            DEFAULT_API,
            "https://api.z.ai/api/coding/paas/v4",
            &["ZHIPU_API_KEY"],
        )
    },
    with_small(
        hosted(
            "minimax",
            "MiniMax",
            MESSAGES_API,
            "https://api.minimax.io/anthropic/v1",
            &["MINIMAX_API_KEY"],
        ),
        &[("", "MiniMax-M3.1-Flash")],
    ),
    hosted(
        "groq",
        "Groq",
        DEFAULT_API,
        "https://api.groq.com/openai/v1",
        &["GROQ_API_KEY"],
    ),
    Preset {
        chat_cache_key: true,
        ..hosted(
            "cerebras",
            "Cerebras",
            DEFAULT_API,
            "https://api.cerebras.ai/v1",
            &["CEREBRAS_API_KEY"],
        )
    },
    Preset {
        by_maker: true,
        jev: &[
            "typesafe/jev-1.13",
            "typesafe/jev-1.14",
            "typesafe/jev-1.16",
            "~typesafe/jev-latest",
        ],
        small: &[
            ("anthropic/", "anthropic/claude-haiku-5.5"),
            ("openai/", "openai/gpt-6-luna"),
            ("google/", "google/gemini-3.5-flash-lite"),
            ("mistralai/", "mistralai/mistral-5-flash"),
            ("z-ai/", "z-ai/glm-5.3-flash"),
        ],
        ..hosted(
            "openrouter",
            "OpenRouter",
            DEFAULT_API,
            "https://openrouter.ai/api/v1",
            &["OPENROUTER_API_KEY"],
        )
    },
    Preset {
        by_maker: true,
        small: &[
            ("anthropic/", "anthropic/claude-haiku-5.5"),
            ("openai/", "openai/gpt-6-luna"),
            ("google/", "google/gemini-3.5-flash-lite"),
            ("mistral/", "mistral/mistral-5-flash"),
            ("zai/", "zai/glm-5.3-flash"),
        ],
        ..hosted(
            "vercel",
            "Vercel AI Gateway",
            DEFAULT_API,
            "https://ai-gateway.vercel.sh/v1",
            &["AI_GATEWAY_API_KEY"],
        )
    },
    Preset {
        by_maker: true,
        base_url_by_api: &[
            (MESSAGES_API, "https://opencode.ai/inference/anthropic/v1"),
            (
                GENERATE_CONTENT_API,
                "https://opencode.ai/inference/google/v1beta",
            ),
            (SYSTEMONE_API, "https://opencode.ai/inference/systemone/v1"),
        ],
        jev: OPENCODE_JEV,
        small: OPENCODE_SMALL,
        session_header: Some("x-opencode-session"),
        ..hosted(
            "opencode",
            "OpenCode",
            DEFAULT_API,
            "https://opencode.ai/inference/openai/v1",
            &["OPENCODE_API_KEY"],
        )
    },
    // The subscription. The same key on the addresses above is billed by use.
    Preset {
        by_maker: true,
        base_url_by_api: &[
            (
                MESSAGES_API,
                "https://opencode.ai/inference/go/anthropic/v1",
            ),
            (
                GENERATE_CONTENT_API,
                "https://opencode.ai/inference/go/google/v1beta",
            ),
            (
                SYSTEMONE_API,
                "https://opencode.ai/inference/go/systemone/v1",
            ),
        ],
        jev: OPENCODE_JEV,
        small: OPENCODE_SMALL,
        session_header: Some("x-opencode-session"),
        ..hosted(
            "opencode-go",
            "OpenCode Go",
            DEFAULT_API,
            "https://opencode.ai/inference/go/openai/v1",
            &["OPENCODE_API_KEY"],
        )
    },
    // Through GitHub's own program, which the `copilot` plugin runs. A token is optional.
    Preset {
        catalog: Some("github-copilot"),
        signs_in: true,
        model_titles: &[("auto", "Auto"), ("fusion", "Fusion")],
        ..hosted("copilot", "Copilot", COPILOT_API, "https://github.com", &[])
    },
    // It serves only Jev, so it can review commands and not hold a conversation.
    Preset {
        catalog: None,
        jev: &[
            "jev-1.13.0",
            "jev-1.14.0",
            "jev-1.16.0",
            "jev-latest",
            "jev-preview",
        ],
        ..hosted(
            "typesafe",
            "TypeSafe",
            SYSTEMONE_API,
            "https://api.typesafe.ai/v1",
            &["TYPESAFE_API_KEY"],
        )
    },
    local("ollama", "Ollama", "http://127.0.0.1:11434/v1"),
    local("lmstudio", "LM Studio", "http://127.0.0.1:1234/v1"),
    local("llamacpp", "llama.cpp", "http://127.0.0.1:8080/v1"),
];

impl Preset {
    /// The preset a config calls `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<&'static Self> {
        PRESETS.iter().find(|preset| preset.name == name)
    }

    /// The provider served at `base_url`, which has to be its whole address: another
    /// path on the same host can speak another API.
    #[must_use]
    pub fn at(base_url: &str) -> Option<&'static Self> {
        let wanted = address(base_url)?;
        PRESETS.iter().find(|preset| {
            std::iter::once(preset.base_url)
                .chain(preset.base_url_by_api.iter().map(|(_, url)| *url))
                .any(|url| address(url).as_ref() == Some(&wanted))
        })
    }

    /// Whether it is a server on this machine, which needs no key.
    #[must_use]
    pub fn is_local(&self) -> bool {
        self.key_env.is_empty() && !self.signs_in
    }

    /// Whether a request to it has to carry a key of the entry's own.
    #[must_use]
    pub fn needs_key(&self) -> bool {
        !self.is_local() && !self.signs_in
    }

    /// Whether its models only answer questions, so that none can hold a conversation.
    #[must_use]
    pub fn only_decides(&self) -> bool {
        self.api == SYSTEMONE_API
    }

    /// What it calls the newest version of TypeSafe's Jev it serves, never an alias.
    #[must_use]
    pub fn newest_jev(&self) -> Option<&'static str> {
        let pinned = |id: &&&str| !id.ends_with("latest") && !id.ends_with("preview");
        self.jev.iter().rfind(pinned).copied()
    }

    /// The small model that reviews commands beside `model` when the config names no
    /// reviewer. `None` when there is none, or `model` is it.
    #[must_use]
    pub fn small_for(&self, model: &str) -> Option<&'static str> {
        // Whoever serves these open weights is not their maker.
        let open = maker_and_name(model).1.starts_with("gpt-oss");
        let (_, small) = self.small.iter().find(|(of, _)| model.starts_with(of))?;
        (!open && *small != model).then_some(*small)
    }

    /// What a million tokens of input and of output cost with Jev, in millionths of a
    /// dollar.
    #[must_use]
    pub fn jev_price() -> (u64, u64) {
        let micros = |dollars: f64| (dollars * 1e6).round() as u64;
        (micros(JEV_PRICE.0), micros(JEV_PRICE.1))
    }

    /// Whether `model` is asked over `systemone` here, whatever a catalog says of it.
    #[must_use]
    pub fn decides(&self, model: &str) -> bool {
        self.only_decides() || (!self.jev.is_empty() && is_jev(model))
    }

    /// Every API it asks a model over when nothing else says.
    pub(crate) fn apis(&self) -> Vec<&'static str> {
        let mut apis = vec![self.api];
        if self.by_maker {
            apis.extend([MESSAGES_API, RESPONSES_API]);
        }
        apis.extend(self.base_url_by_api.iter().map(|(api, _)| *api));
        if !self.jev.is_empty() {
            apis.push(SYSTEMONE_API);
        }
        apis
    }

    /// The names `preset` takes, for a message.
    pub(crate) fn names() -> String {
        let names: Vec<_> = PRESETS.iter().map(|preset| preset.name).collect();
        names.join(", ")
    }

    /// The API `model` is asked over when neither the config nor the catalog says.
    pub(crate) fn api_for(&self, model: &str) -> &'static str {
        let serves = |api: &str| self.base_url_by_api.iter().any(|(at, _)| *at == api);
        if self.decides(model) {
            SYSTEMONE_API
        } else if self.by_maker && serves(GENERATE_CONTENT_API) && is_gemini(model) {
            GENERATE_CONTENT_API
        } else if self.by_maker {
            maker_api(model)
        } else {
            self.api
        }
    }

    /// How the prompt cache of `model` is fed over `api`.
    pub(crate) fn cache_mode(&self, api: &str, model: &str) -> CacheMode {
        // Behind a gateway, Alibaba's models cache only what a request marks.
        let marked = self.by_maker && api == DEFAULT_API && is_qwen(model);
        if marked {
            CacheMode::Markers
        } else {
            crate::provider::default_cache_mode(api)
        }
    }
}

/// A URL as far as it decides where a request goes, or `None` for one that carries
/// something no preset has, such as a login or a query.
fn address(url: &str) -> Option<(String, String, Option<u16>, String)> {
    let url = reqwest::Url::parse(url.trim()).ok()?;
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    let host = match url.host_str()? {
        "localhost" => "127.0.0.1",
        host => host,
    };
    plain.then(|| {
        (
            url.scheme().to_owned(),
            host.to_owned(),
            url.port_or_known_default(),
            url.path().trim_end_matches('/').to_owned(),
        )
    })
}

/// A gateway's model id as its maker, when it names one, and the model's own name.
fn maker_and_name(model: &str) -> (Option<String>, String) {
    // OpenRouter writes an alias as `~maker/model`.
    let model = model.trim_start_matches('~').to_ascii_lowercase();
    match model.rsplit_once('/') {
        Some((maker, name)) => (Some(maker.to_owned()), name.to_owned()),
        None => (None, model),
    }
}

/// The API of whoever made `model`, so that it keeps its own thinking and caching.
fn maker_api(model: &str) -> &'static str {
    let (maker, name) = maker_and_name(model);
    let by = |makers: &[&str]| {
        maker
            .as_deref()
            .is_some_and(|maker| makers.contains(&maker))
    };
    if name.starts_with("gpt-oss") {
        // Its weights are open, so whoever serves it is not OpenAI.
        DEFAULT_API
    } else if by(&["anthropic"]) || name.starts_with("claude-") {
        MESSAGES_API
    } else if by(&["openai", "x-ai", "xai"])
        || name.starts_with("gpt-")
        || name.starts_with("grok-")
    {
        RESPONSES_API
    } else {
        DEFAULT_API
    }
}

fn is_gemini(model: &str) -> bool {
    let (maker, name) = maker_and_name(model);
    maker.as_deref() == Some("google") && !name.starts_with("gemma") || name.starts_with("gemini-")
}

/// Whether it is a version of Jev. TypeSafe's Jev Router has the same beginning and is
/// an ordinary model.
fn is_jev(model: &str) -> bool {
    let (maker, name) = maker_and_name(model);
    maker.is_none_or(|maker| maker == "typesafe")
        && name.strip_prefix("jev-").is_some_and(|version| {
            version.starts_with(|first: char| first.is_ascii_digit())
                || matches!(version, "latest" | "preview")
        })
}

fn is_qwen(model: &str) -> bool {
    let (maker, name) = maker_and_name(model);
    maker
        .as_deref()
        .is_some_and(|maker| matches!(maker, "qwen" | "alibaba"))
        || name.starts_with("qwen")
}

/// The API of the most specific of `globs` that matches `model`: the one with the most
/// characters that are not `*`.
///
/// # Errors
///
/// Two that tie, which name no winner.
pub(crate) fn by_glob<'a>(
    globs: &'a std::collections::BTreeMap<String, String>,
    model: &str,
) -> Result<Option<&'a str>, (&'a str, &'a str)> {
    let mut best: Option<(usize, &str, &str)> = None;
    let mut tied = None;
    for (glob, api) in globs {
        if !matches(glob, model) {
            continue;
        }
        let specific = glob.chars().filter(|character| *character != '*').count();
        match best {
            Some((most, _, _)) if most > specific => {}
            Some((most, other, _)) if most == specific => tied = Some((other, glob.as_str())),
            _ => {
                best = Some((specific, glob, api));
                tied = None;
            }
        }
    }
    match tied {
        Some(tied) => Err(tied),
        None => Ok(best.map(|(_, _, api)| api)),
    }
}

/// Whether `glob`, where `*` is any run of characters and `/` is one like any other,
/// matches all of `text`.
fn matches(glob: &str, text: &str) -> bool {
    let mut parts = glob.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests;
