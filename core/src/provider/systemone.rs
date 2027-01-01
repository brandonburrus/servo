//! The API of decision models, such as TypeSafe's Jev.
//!
//! One `POST {base_url}/systemone` per request, with some content and yes or no
//! questions about it. The answer is one probability per question and no words.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::HeaderMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::{
    DecisionFactory, DecisionModel, DecisionRequest, EndpointSecrets, Error, ListedModel,
    ModelListFormat, Probabilities, Provider, ProviderEndpoint, ProviderFactory, Result, Usage,
};
use tokio_util::sync::CancellationToken;

use crate::config::SYSTEMONE_API;
use crate::decision::wire_names;
use crate::provider::http::{self, build_headers};
use crate::provider::{chat_completions, list};

/// Where the API is when an endpoint names no address.
const TYPESAFE_URL: &str = "https://api.typesafe.ai/v1";

/// How long one request may take. The caller usually gives up sooner.
const LIMIT: Duration = Duration::from_secs(60);

/// The built-in factory for `api = "systemone"`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemOneFactory;

impl DecisionFactory for SystemOneFactory {
    fn api(&self) -> &str {
        SYSTEMONE_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn DecisionModel>> {
        let base_url = endpoint
            .base_url
            .clone()
            .ok_or_else(|| Error::Invalid(format!("the {SYSTEMONE_API} api needs a base_url")))?;
        let api_key = endpoint.api_key.clone().unwrap_or_default();
        Ok(Arc::new(SystemOne {
            secrets: EndpointSecrets::from_endpoint(endpoint),
            headers: build_headers(&endpoint.headers)?,
            base_url,
            model: model.to_owned(),
            api_key,
            extra_body: endpoint.extra_body.clone(),
            client: super::shared_http_client(endpoint.base_url.as_deref().unwrap_or_default())
                .map_err(|error| {
                    Error::Other(format!("could not build the http client: {error}"))
                })?,
        }))
    }
}

/// Asks an endpoint of this API for its models, which is all it does as a provider: a
/// decision model holds no conversation.
#[derive(Clone, Copy, Debug)]
pub(super) struct SystemOneModels;

#[async_trait]
impl ProviderFactory for SystemOneModels {
    fn api(&self) -> &str {
        SYSTEMONE_API
    }

    fn create(&self, _endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        Err(Error::Invalid(format!(
            "{model} is a decision model, which cannot hold a conversation"
        )))
    }

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        list::models::<chat_completions::Reply>(
            list::Publisher::TypeSafe,
            TYPESAFE_URL,
            endpoint,
            format,
        )
        .await
    }
}

struct SystemOne {
    base_url: String,
    model: String,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: EndpointSecrets,
    client: reqwest::Client,
}

impl fmt::Debug for SystemOne {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemOne")
            .field("base_url", &servo_agent_plugin_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl DecisionModel for SystemOne {
    async fn decide(
        &self,
        request: &DecisionRequest,
        cancel: CancellationToken,
    ) -> Result<Probabilities> {
        let names = wire_names(&request.questions)?;
        let body = self.encode(request, &names)?;
        let url = http::endpoint_url(&self.base_url, "/systemone");
        let post = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .bearer_auth(&self.api_key);
        let answer = http::exchange(post, &url, body, &cancel, &self.secrets, LIMIT).await?;
        decode(&answer, request, &names).map_err(|error| http::redact_error(error, &self.secrets))
    }
}

impl SystemOne {
    fn encode(&self, request: &DecisionRequest, names: &[String]) -> Result<Vec<u8>> {
        let mut body = self.extra_body.clone();
        // It is what the content is read with, so it comes before it.
        let state = [request.instructions.trim(), request.state.trim()]
            .iter()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("\n\n");
        let questions: Map<String, Value> = names
            .iter()
            .zip(&request.questions)
            .map(|(name, question)| {
                let asked = json!({ "type": "noul", "instructions": question.text });
                (name.clone(), asked)
            })
            .collect();
        body.insert("model".to_owned(), json!(self.model));
        body.insert("state".to_owned(), json!(state));
        body.insert("questions".to_owned(), Value::Object(questions));
        serde_json::to_vec(&sorted(Value::Object(body)))
            .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))
    }
}

#[derive(Deserialize)]
struct Reply {
    answers: BTreeMap<String, Value>,
    #[serde(default)]
    usage: Option<ReplyUsage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ReplyUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    input_tokens_details: Option<InputDetails>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct InputDetails {
    cached_tokens: Option<u64>,
}

/// The probabilities in `body`, one for every question of `request`.
fn decode(body: &[u8], request: &DecisionRequest, names: &[String]) -> Result<Probabilities> {
    let reply: Reply = serde_json::from_slice(body)
        .map_err(|error| Error::Decode(format!("the decision model's answer: {error}")))?;
    let mut by_question = BTreeMap::new();
    for (name, question) in names.iter().zip(&request.questions) {
        let id = &question.id;
        let answer = reply.answers.get(name);
        if answer.is_some_and(|answer| answer["type"] == "refusal") {
            return Err(Error::Decode(format!(
                "the decision model refused to answer {id}"
            )));
        }
        let probability = answer
            .and_then(|answer| answer.get("noul")?.as_f64())
            .filter(|probability| (0.0..=1.0).contains(probability))
            .ok_or_else(|| {
                Error::Decode(format!(
                    "the decision model gave no probability from 0 to 1 for {id}"
                ))
            })?;
        by_question.insert(id.clone(), probability);
    }
    let usage = reply.usage.unwrap_or_default();
    let usage = Usage::new(
        usage.input_tokens.unwrap_or_default(),
        usage.output_tokens.unwrap_or_default(),
        usage
            .input_tokens_details
            .and_then(|details| details.cached_tokens),
        None,
    );
    Ok(Probabilities::new(by_question, usage))
}

#[cfg(test)]
mod tests;
