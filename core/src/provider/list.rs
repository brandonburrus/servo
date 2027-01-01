//! The model lists the built-in APIs publish (ADR-0053).
//!
//! A list is asked for with one free request, or one for each of its pages. What it
//! says is untrusted: it is bounded in size, an id that cannot be printed
//! as it is is left out, and a fact that is missing or malformed is unknown, never a no.

use std::collections::BTreeSet;
use std::time::Duration;

use reqwest::Url;
use serde_json::Value;
use servo_agent_plugin_sdk::{
    EndpointSecrets, Error, ListedModel, ModelListFormat, ProviderEndpoint, ProviderError,
    ReasoningEffort, Result,
};

use super::http::{self, Decoder, build_headers, label};
use super::{generate_content, messages};
use crate::config::source::published_level;

/// How long the whole list may take, every page of it.
pub(super) const TIMEOUT: Duration = Duration::from_secs(30);

/// The most bytes read for one list, every page of it. A real one with every model
/// of a large gateway is under 2 MiB.
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// How many models a page is asked for: the most both paged APIs give.
const PAGE_SIZE: &str = "1000";

/// The most pages read, for an endpoint that never says a list is over.
const MAX_PAGES: usize = 50;

/// The most models kept of one list. The largest gateways have under a thousand.
const MAX_MODELS: usize = 20_000;

/// The shortest credential worth looking for in an id. A local server's key can be
/// any word, and a shorter one could be part of an honest name.
const MIN_SECRET_CHARS: usize = 8;

/// Every effort level a list can name, lowest first.
pub(super) const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// Whose list an API documents, which decides how it is asked for and read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Publisher {
    OpenAi,
    Anthropic,
    Google,
    /// Of a decision model's API.
    TypeSafe,
}

/// The format of the list at `base_url`, for an endpoint nothing else names one for.
pub(super) fn format_of(base_url: &str) -> ModelListFormat {
    let openrouter = Url::parse(base_url).is_ok_and(|url| {
        url.host_str()
            .is_some_and(|host| host == "openrouter.ai" || host.ends_with(".openrouter.ai"))
    });
    if openrouter {
        ModelListFormat::OpenRouter
    } else {
        ModelListFormat::Api
    }
}

/// Whose list is at `base_url`, and the address its path is added to.
///
/// Anthropic and Google also serve the OpenAI chat API, and there each has only its own
/// list: Anthropic refuses one asked for without its version header, and Google's own
/// address states the token limits that its OpenAI one leaves out.
fn publisher_at(publisher: Publisher, base_url: &str) -> (Publisher, String) {
    let own = Url::parse(base_url)
        .ok()
        .and_then(|mut url| match url.host_str()? {
            "api.anthropic.com" => Some((Publisher::Anthropic, base_url.to_owned())),
            "generativelanguage.googleapis.com" => {
                let path = url.path().trim_end_matches('/');
                let path = path.strip_suffix("/openai").unwrap_or(path).to_owned();
                url.set_path(&path);
                Some((Publisher::Google, url.to_string()))
            }
            _ => None,
        });
    own.unwrap_or_else(|| (publisher, base_url.to_owned()))
}

/// Whether the endpoint at `base_url` lists its models to anyone, so that an answer
/// says nothing about the key.
#[must_use]
pub fn model_list_is_public(base_url: &str) -> bool {
    format_of(base_url) == ModelListFormat::OpenRouter
        || Url::parse(base_url)
            .is_ok_and(|url| matches!(url.host_str(), Some("ai-gateway.vercel.sh" | "opencode.ai")))
}

/// The models `endpoint` lists, or `None` when it has no list.
pub(super) async fn models<D: Decoder>(
    publisher: Publisher,
    default_url: &str,
    endpoint: &ProviderEndpoint,
    format: ModelListFormat,
) -> Result<Option<Vec<ListedModel>>> {
    models_within::<D>(publisher, default_url, endpoint, format, TIMEOUT, MAX_BYTES).await
}

async fn models_within<D: Decoder>(
    publisher: Publisher,
    default_url: &str,
    endpoint: &ProviderEndpoint,
    format: ModelListFormat,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Option<Vec<ListedModel>>> {
    let base_url = endpoint.base_url.as_deref().unwrap_or(default_url);
    let (publisher, base_url) = publisher_at(publisher, base_url);
    let request = ListRequest {
        publisher,
        url: http::endpoint_url(&base_url, "/models"),
        endpoint,
        format,
        secrets: EndpointSecrets::from_endpoint(endpoint),
    };
    tokio::time::timeout(timeout, request.every_page::<D>(max_bytes))
        .await
        .unwrap_or_else(|_| {
            Err(ProviderError::Timeout(format!(
                "the model list took longer than {}s",
                timeout.as_secs_f32()
            ))
            .into())
        })
}

struct ListRequest<'a> {
    publisher: Publisher,
    url: String,
    endpoint: &'a ProviderEndpoint,
    format: ModelListFormat,
    secrets: EndpointSecrets,
}

impl ListRequest<'_> {
    async fn every_page<D: Decoder>(&self, max_bytes: usize) -> Result<Option<Vec<ListedModel>>> {
        let headers = build_headers(&self.endpoint.headers)?;
        let client = super::shared_http_client(&self.url)
            .map_err(|error| Error::Other(format!("could not build the http client: {error}")))?;
        let key = self.endpoint.api_key.as_deref().unwrap_or_default();
        let mut models = Vec::new();
        let mut cursors = BTreeSet::new();
        let mut cursor: Option<String> = None;
        let mut left = max_bytes;
        for _ in 0..MAX_PAGES {
            let request = client
                .get(self.page_url(cursor.as_deref())?)
                .headers(headers.clone())
                .header("accept", "application/json");
            // An API that is not the publisher's own lets the config set these.
            let request = match self.publisher {
                Publisher::OpenAi | Publisher::TypeSafe => request.headers(super::bearer(key)?),
                Publisher::Anthropic => {
                    let mut own = (messages::API.auth)(&self.url, &headers, key)?;
                    for name in headers.keys() {
                        own.remove(name);
                    }
                    request.headers(own)
                }
                Publisher::Google if headers.contains_key("x-goog-api-key") => request,
                Publisher::Google => {
                    request.headers((generate_content::API.auth)(&self.url, &headers, key)?)
                }
            };
            let Some(body) = self.page::<D>(request, &mut left).await? else {
                return Ok(None);
            };
            let listed = entries(&body).ok_or_else(|| self.not_a_list())?;
            models.extend(listed.iter().filter_map(|entry| self.model(entry)));
            match self.next_page(&body) {
                Some(next) if cursors.insert(next.clone()) => cursor = Some(next),
                _ => break,
            }
        }
        Ok(Some(models))
    }

    fn page_url(&self, cursor: Option<&str>) -> Result<Url> {
        let mut url = Url::parse(&self.url).map_err(|error| {
            Error::Invalid(format!(
                "the provider's base_url {} is not a URL: {error}",
                self.shown_url()
            ))
        })?;
        let (size, after) = match (self.publisher, self.format) {
            (Publisher::Anthropic, ModelListFormat::Api) => ("limit", "after_id"),
            (Publisher::Google, ModelListFormat::Api) => ("pageSize", "pageToken"),
            _ => return Ok(url),
        };
        url.query_pairs_mut().append_pair(size, PAGE_SIZE);
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair(after, cursor);
        }
        Ok(url)
    }

    /// One page, or `None` when the endpoint has no such address or method.
    async fn page<D: Decoder>(
        &self,
        request: reqwest::RequestBuilder,
        left: &mut usize,
    ) -> Result<Option<Value>> {
        let transport = |error| http::transport(error, &self.url, &self.secrets);
        let mut response = request.send().await.map_err(transport)?;
        let status = response.status();
        if matches!(status.as_u16(), 404 | 405 | 501) {
            return Ok(None);
        }
        let retry_after_ms = http::retry_after_ms(response.headers(), jiff::Timestamp::now());
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            *left = left.checked_sub(chunk.len()).ok_or_else(|| {
                ProviderError::Decode(format!(
                    "the model list at {} is larger than Servo reads",
                    self.shown_url()
                ))
            })?;
            body.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            let raw = String::from_utf8_lossy(&body);
            let (url, secrets) = (&self.url, &self.secrets);
            let status = status.as_u16();
            return Err(match self.publisher {
                Publisher::OpenAi | Publisher::TypeSafe => {
                    http::status_error::<D>(status, retry_after_ms, &raw, url, secrets)
                }
                Publisher::Anthropic => http::status_error::<messages::decode::Decoder>(
                    status,
                    retry_after_ms,
                    &raw,
                    url,
                    secrets,
                ),
                Publisher::Google => generate_content::name_the_invalid_key(http::status_error::<
                    generate_content::decode::Decoder,
                >(
                    status,
                    retry_after_ms,
                    &raw,
                    url,
                    secrets,
                )),
            });
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| self.not_a_list())
    }

    fn shown_url(&self) -> String {
        self.secrets
            .scrub(&servo_agent_plugin_sdk::redacted_url(&self.url))
    }

    fn not_a_list(&self) -> Error {
        ProviderError::Decode(format!(
            "{} did not answer with a list of models; check the provider's base_url",
            self.shown_url()
        ))
        .into()
    }

    /// The cursor of the page after `body`, when there is one.
    fn next_page(&self, body: &Value) -> Option<String> {
        let next = match (self.publisher, self.format) {
            (Publisher::Anthropic, ModelListFormat::Api) => {
                body.get("has_more")?.as_bool()?.then_some(())?;
                body.get("last_id")
            }
            (Publisher::Google, ModelListFormat::Api) => body.get("nextPageToken"),
            _ => None,
        };
        next?
            .as_str()
            .filter(|cursor| !cursor.is_empty())
            .map(str::to_owned)
    }

    /// One entry of the list, or `None` for one that names no usable model.
    fn model(&self, entry: &Value) -> Option<ListedModel> {
        let named = match self.publisher {
            Publisher::Google => entry.get("name").or_else(|| entry.get("id")),
            // A gateway or a local server that speaks it can answer as OpenAI does.
            Publisher::TypeSafe => entry.get("id").or_else(|| entry.get("name")),
            _ => entry.get("id"),
        }?
        .as_str()?;
        let id = match self.publisher {
            Publisher::Google => named.strip_prefix("models/").unwrap_or(named),
            _ => named,
        };
        // OpenCode's gateway lists these among the others, and says so.
        let decides = entry.get("type").and_then(Value::as_str) == Some("decision");
        let model = ListedModel::new(id).with_decides(decides);
        Some(match (self.format, self.publisher) {
            (ModelListFormat::OpenRouter, _) => openrouter_facts(model, entry),
            (_, Publisher::Anthropic) => anthropic_facts(model, entry),
            (_, Publisher::Google) => model
                .with_context_window(count(entry.get("inputTokenLimit")))
                .with_max_output_tokens(count(entry.get("outputTokenLimit"))),
            // The API documents an id and who owns it, and nothing about what the
            // model can do.
            (_, Publisher::OpenAi | Publisher::TypeSafe) => model,
        })
    }
}

/// What is kept of the `models` a provider listed: each once, without one whose id
/// could not be printed as it is or repeats a credential of the endpoint. An id
/// that had to be changed would name nothing the endpoint knows.
pub(super) fn kept(models: Vec<ListedModel>, secrets: &EndpointSecrets) -> Vec<ListedModel> {
    let holds_a_credential = |id: &str| {
        secrets
            .values()
            .iter()
            .any(|secret| secret.chars().count() >= MIN_SECRET_CHARS && id.contains(secret))
    };
    let mut named = BTreeSet::new();
    models
        .into_iter()
        .filter(|model| {
            let id = &model.id;
            !id.is_empty()
                && label(id) == *id
                && !holds_a_credential(id)
                && named.insert(id.clone())
        })
        .take(MAX_MODELS)
        .map(|mut model| {
            model.efforts = model
                .efforts
                .map(|efforts| levels(efforts.iter().map(ReasoningEffort::as_str)));
            model
        })
        .collect()
}

/// The entries of a list: under the name its API gives them, or the whole body, as
/// some servers of the OpenAI APIs answer.
fn entries(body: &Value) -> Option<&Vec<Value>> {
    body.get("data")
        .or_else(|| body.get("models"))
        .unwrap_or(body)
        .as_array()
}

/// A token count. Zero is how some lists say that they do not know.
fn count(value: Option<&Value>) -> Option<u64> {
    value?.as_u64().filter(|count| *count > 0)
}

fn anthropic_facts(model: ListedModel, entry: &Value) -> ListedModel {
    let supported = |fact: &Value| fact.get("supported").and_then(Value::as_bool);
    let capability = |name: &str| entry.get("capabilities")?.get(name);
    let takes = |name: &str| capability(name).and_then(supported);
    let efforts = capability("effort").and_then(|effort| match supported(effort)? {
        false => Some(Vec::new()),
        true => {
            let listed = LEVELS
                .into_iter()
                .filter(|level| effort.get(*level).and_then(supported) == Some(true));
            Some(levels(listed)).filter(|levels| !levels.is_empty())
        }
    });
    model
        .with_context_window(count(entry.get("max_input_tokens")))
        .with_max_output_tokens(count(entry.get("max_tokens")))
        .with_efforts(efforts)
        .with_image_input(takes("image_input"))
        .with_pdf_input(takes("pdf_input"))
        .with_structured_output(takes("structured_outputs"))
}

fn openrouter_facts(model: ListedModel, entry: &Value) -> ListedModel {
    let served = entry.get("top_provider");
    let words = |list: Option<&Value>| -> Option<Vec<String>> {
        let words: Vec<_> = list?
            .as_array()?
            .iter()
            .filter_map(|word| word.as_str().map(str::to_owned))
            .collect();
        (!words.is_empty()).then_some(words)
    };
    let inputs = words(
        entry
            .get("architecture")
            .and_then(|architecture| architecture.get("input_modalities")),
    );
    let takes = |kind: &str| {
        inputs
            .as_ref()
            .map(|inputs| inputs.iter().any(|input| input == kind))
    };
    let parameters = words(entry.get("supported_parameters"));
    let efforts = entry
        .get("reasoning")
        .filter(|reasoning| reasoning.is_object())
        .and_then(|reasoning| match reasoning.get("supported_efforts") {
            None => Some(Vec::new()),
            // It allows every level it knows.
            Some(Value::Null) => Some(levels(LEVELS.into_iter())),
            // Listed from the highest, where every other source starts with the lowest.
            Some(listed) => {
                let listed = levels(listed.as_array()?.iter().rev().filter_map(Value::as_str));
                (!listed.is_empty()).then_some(listed)
            }
        });
    model
        // A model can be served with a smaller window than it was made with.
        .with_context_window(
            count(served.and_then(|served| served.get("context_length")))
                .or_else(|| count(entry.get("context_length"))),
        )
        .with_max_output_tokens(count(
            served.and_then(|served| served.get("max_completion_tokens")),
        ))
        .with_efforts(efforts)
        .with_image_input(takes("image"))
        // OpenRouter converts a PDF for a model that cannot read one, so a list
        // without it says nothing.
        .with_pdf_input(takes("file").filter(|takes| *takes))
        .with_audio_input(takes("audio"))
        .with_structured_output(parameters.map(|parameters| {
            parameters
                .iter()
                .any(|parameter| parameter == "structured_outputs")
        }))
}

pub(super) fn levels<'a>(names: impl Iterator<Item = &'a str>) -> Vec<ReasoningEffort> {
    let mut levels = Vec::new();
    for level in names.filter_map(published_level) {
        if !levels.contains(&level) {
            levels.push(level);
        }
    }
    levels
}

#[cfg(test)]
mod tests;
