//! Asking an endpoint with paid requests what it rejects (ADR-0053).
//!
//! Only an explicit owner command gets here. A rejection that names what was asked
//! for is proof and is kept. An acceptance is not, because a gateway can accept a
//! field and ignore it, so it is reported and forgotten.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::{fmt, io};

use futures::StreamExt as _;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    CancellationToken, Error, Event, EventSink, Media, Message, ModelRef, ModelRequest, Provider,
    ReasoningEffort, Result, ToolDefinition, WireRequest,
};

use servo_agent_sdk::kept::{KeptUsage, PROBE_PURPOSE};

use super::{ConfiguredProviders, EFFORT_FIELDS, list, rejects_field};
use crate::config::{
    Endpoint, FactSource, KnownFacts, Rejections, RequestParam, ResolvedModel, published,
    servo_home,
};
use crate::metering::{Meter, Sending, side_id};
use crate::store::{keep, requests_of, today};

/// The most tokens one answer may hold. `responses` takes no lower limit.
const OUTPUT_LIMIT: u64 = 16;

/// One thing an endpoint is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeSubject {
    Effort(ReasoningEffort),
    Param(RequestParam),
}

impl fmt::Display for ProbeSubject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Effort(effort) => write!(f, "effort {effort}"),
            Self::Param(param) => f.write_str(param.as_str()),
        }
    }
}

impl ProbeSubject {
    /// What endpoints call it when they reject it, in lower case.
    fn fields(&self) -> &'static [&'static str] {
        match self {
            Self::Effort(_) => EFFORT_FIELDS,
            Self::Param(RequestParam::ToolChoice) => &[
                "tool_choice",
                "tool choice",
                "toolchoice",
                "function_calling_config",
                "functioncallingconfig",
            ],
            Self::Param(RequestParam::ParallelToolCalls) => {
                &["parallel_tool_calls", "disable_parallel_tool_use"]
            }
            Self::Param(RequestParam::ResponseFormat) => &[
                "response_format",
                "responseformat",
                "response_schema",
                "responseschema",
                "responsejsonschema",
                "json_schema",
                "text.format",
                "output_config.format",
            ],
            Self::Param(RequestParam::Seed) => &["seed"],
            Self::Param(RequestParam::StrictTools | RequestParam::MaxCompletionTokens) => &[],
        }
    }

    /// Add what is asked about to the plain request.
    fn put_in(&self, request: &mut ModelRequest) {
        let (param, value) = match self {
            Self::Effort(effort) => {
                request.reasoning_effort = Some(effort.clone());
                return;
            }
            // The mildest form of each, so that a rejection is of the field.
            Self::Param(RequestParam::ToolChoice) => (RequestParam::ToolChoice, json!("auto")),
            Self::Param(RequestParam::ResponseFormat) => {
                (RequestParam::ResponseFormat, answer_schema())
            }
            Self::Param(RequestParam::Seed) => (RequestParam::Seed, json!(1)),
            Self::Param(param) => (*param, json!(false)),
        };
        if param.needs_tool_calling() {
            request.tools = ToolDefinition::bash();
        }
        request.params.insert(param.as_str().to_owned(), value);
    }
}

/// A schema every API that takes one takes.
fn answer_schema() -> Value {
    json!({"type": "json_schema", "json_schema": {
        "name": "answer",
        "strict": true,
        "schema": {
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"],
            "additionalProperties": false,
        },
    }})
}

/// What an endpoint did with one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// It answered, which does not prove that it did anything with the field.
    Accepted,
    /// It rejected the request and named the field, in these words.
    Rejected(String),
    /// It rejected the request in words that do not name the field.
    Unclear(String),
}

/// One request of a probe and what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeAnswer {
    pub subject: ProbeSubject,
    pub outcome: ProbeOutcome,
}

/// What a probe found.
#[derive(Debug, Default)]
pub struct ProbeReport {
    pub answers: Vec<ProbeAnswer>,
    /// The failure that ended the probe before every request was sent.
    pub stopped: Option<Error>,
    /// Why what the requests used could not be written down, when it could not.
    pub unkept: Option<String>,
}

/// The requests that would settle what nothing states about a model, ready to be
/// sent.
pub struct Probe {
    config: Arc<crate::config::Config>,
    /// The servo home, where what the requests used is kept.
    home: Option<PathBuf>,
    endpoint: Endpoint,
    /// The name the config gives the provider.
    named: String,
    model: String,
    provider: Arc<dyn Provider>,
    plain: WireRequest,
    asks: Vec<(ProbeSubject, WireRequest)>,
}

impl fmt::Debug for Probe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Probe")
            .field("model", &self.model)
            .field("requests", &self.requests())
            .finish_non_exhaustive()
    }
}

impl ConfiguredProviders {
    /// Prepare to ask the endpoint about `model` for what neither the config nor the
    /// endpoint itself states. Nothing is sent until [`Probe::run`].
    ///
    /// This reads the provider's key.
    ///
    /// # Errors
    ///
    /// The provider is not configured or cannot be set up.
    pub async fn probe(&self, model: &ResolvedModel) -> Result<Probe> {
        let endpoint = self
            .config
            .model_endpoint(model, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let provider = self.lazy_provider(model.clone(), endpoint.clone())?;
        provider.prepare().await?;

        let profile = self.config.reasoning_profile_at(model, Some(&endpoint));
        let mut request = ModelRequest::new(
            String::new(),
            vec![Message::user("Reply with OK.")],
            Vec::new(),
            Map::from_iter([(
                RequestParam::MaxCompletionTokens.as_str().to_owned(),
                json!(OUTPUT_LIMIT),
            )]),
            None,
            false,
            Media::default(),
        );
        request.dialect = profile.dialect;
        let plain = provider.encode(&request)?;

        let facts = published(
            &self.config.catalog,
            &self.config.listings,
            (&model.provider, &self.config.provider(&model.provider)),
            Some(&endpoint),
            &model.id,
        );
        let asks = self
            .unsettled(model, &facts, profile.efforts_source)
            .into_iter()
            .filter_map(|subject| {
                let mut asking = request.clone();
                subject.put_in(&mut asking);
                let wire = provider.encode(&asking).ok()?;
                // An API without the field leaves it out, and asking would prove
                // nothing.
                let mut without = asking.clone();
                without.reasoning_effort = None;
                if let ProbeSubject::Param(param) = &subject {
                    without.params.remove(param.as_str());
                }
                let same = provider
                    .encode(&without)
                    .is_ok_and(|without| without.body == wire.body);
                (!same).then_some((subject, wire))
            })
            .collect();
        Ok(Probe {
            config: Arc::clone(&self.config),
            home: servo_home(&self.env),
            endpoint,
            named: model.provider.clone(),
            model: model.id.clone(),
            provider,
            plain,
            asks,
        })
    }

    /// What a probe of `model` would ask about: levels that only the catalog lists or
    /// nobody does, a schema, and the other parameters the config sends it.
    fn unsettled(
        &self,
        model: &ResolvedModel,
        facts: &KnownFacts,
        efforts_source: Option<FactSource>,
    ) -> Vec<ProbeSubject> {
        let efforts = match (&facts.efforts, efforts_source) {
            (_, Some(FactSource::Declared)) | (Some((_, FactSource::Endpoint)), _) => Vec::new(),
            (Some((levels, _)), _) => levels.clone(),
            (None, _) => list::levels(list::LEVELS.into_iter()),
        };
        let provider = self.config.providers.get(&model.provider);
        let profile = provider.and_then(|provider| provider.models.get(&model.id));
        let declared = profile
            .and_then(|profile| profile.capabilities.as_ref())
            .and_then(|capabilities| capabilities.request_params.as_ref())
            .or_else(|| {
                provider.and_then(|provider| provider.capabilities.request_params.as_ref())
            });
        let sent = profile
            .map(|profile| profile.request.configured())
            .unwrap_or_default();
        let params = [
            RequestParam::ResponseFormat,
            RequestParam::ToolChoice,
            RequestParam::ParallelToolCalls,
            RequestParam::Seed,
        ]
        .into_iter()
        // A declared list has to name every parameter that is sent, so beside one there
        // is nothing to ask.
        .filter(|_| declared.is_none())
        .filter(|param| match param {
            RequestParam::ResponseFormat => {
                let settled = [facts.takes_schema, facts.refuses_schema];
                !settled.contains(&Some(FactSource::Endpoint))
            }
            _ => sent.contains(param),
        });
        efforts
            .into_iter()
            .map(ProbeSubject::Effort)
            .chain(params.map(ProbeSubject::Param))
            .collect()
    }
}

impl Probe {
    /// The most requests [`run`](Self::run) sends: one for each subject, after a
    /// plain one that shows the endpoint answers at all. Zero when there is nothing
    /// to ask.
    #[must_use]
    pub fn requests(&self) -> usize {
        match self.asks.len() {
            0 => 0,
            asks => asks + 1,
        }
    }

    /// The most tokens each answer may hold.
    #[must_use]
    pub fn output_limit(&self) -> u64 {
        OUTPUT_LIMIT
    }

    /// Send the requests one after the other and keep what they prove. A failure that
    /// is not about the request itself stops the probe.
    ///
    /// # Errors
    ///
    /// What was found could not be saved.
    pub async fn run(self) -> Result<ProbeReport> {
        if self.asks.is_empty() {
            return Ok(ProbeReport::default());
        }
        let used = Arc::new(Used::default());
        let mut report = self.send_all(&Meter::alone(used.clone())).await;
        report.unkept = self.keep_usage(&used).err().map(|error| error.to_string());
        if !report.answers.is_empty() || report.stopped.is_none() {
            self.keep(&report)?;
        }
        Ok(report)
    }

    /// Send every request, and record on `meter` what each used.
    async fn send_all(&self, meter: &Meter) -> ProbeReport {
        let mut report = ProbeReport::default();
        if let Err(error) = self.ask(self.plain.clone(), meter).await {
            report.stopped = Some(error);
            return report;
        }
        for (subject, wire) in &self.asks {
            let outcome = match self.ask(wire.clone(), meter).await {
                Ok(()) => ProbeOutcome::Accepted,
                Err(error) if rejects_field(&error, subject.fields()) => {
                    ProbeOutcome::Rejected(error.to_string())
                }
                Err(
                    error @ Error::Status {
                        status: 400 | 422, ..
                    },
                ) => ProbeOutcome::Unclear(error.to_string()),
                Err(error) => {
                    report.stopped = Some(error);
                    break;
                }
            };
            report.answers.push(ProbeAnswer {
                subject: subject.clone(),
                outcome,
            });
        }
        report
    }

    /// Write down what the requests used, which no session has.
    fn keep_usage(&self, used: &Used) -> io::Result<()> {
        let requests = requests_of(&used.0.lock().unwrap_or_else(PoisonError::into_inner));
        match &self.home {
            Some(home) if !requests.is_empty() => keep(home, &KeptUsage::new(today(), requests)),
            _ => Ok(()),
        }
    }

    /// Send one request, and say whether the endpoint took it.
    async fn ask(&self, wire: WireRequest, meter: &Meter) -> Result<()> {
        let tried = meter.follow(Sending {
            req_id: side_id(),
            purpose: Some(PROBE_PURPOSE.to_owned()),
            model: ModelRef::new(&self.named, &self.model),
            cache_ttl: None,
            bytes: wire.body.len(),
        });
        let sent = async {
            let mut reply = self.provider.send(wire, CancellationToken::new()).await?;
            // The first of the answer is enough, and hanging up can save the rest.
            let first = reply.next().await.transpose()?;
            first.iter().for_each(|delta| tried.heard(delta));
            Ok(())
        };
        let sent = sent.await;
        if let Err(error) = &sent {
            tried.failed(error);
        }
        match sent {
            Err(error) if ran_out_of_room(&error) => Ok(()),
            answered => answered,
        }
    }

    /// Write down what was rejected. A finished probe replaces what an earlier one
    /// found, and one that was cut short replaces only what it got to.
    fn keep(&self, report: &ProbeReport) -> Result<()> {
        let mut rejections = match report.stopped {
            Some(_) => self.config.listings.rejections(&self.endpoint, &self.model),
            None => Rejections::default(),
        };
        for ProbeAnswer { subject, outcome } in &report.answers {
            let rejected = matches!(outcome, ProbeOutcome::Rejected(_));
            match subject {
                ProbeSubject::Effort(effort) => {
                    rejections.efforts.retain(|held| held != effort);
                    rejections.efforts.extend(rejected.then(|| effort.clone()));
                }
                ProbeSubject::Param(param) => {
                    rejections.params.retain(|held| held != param.as_str());
                    rejections
                        .params
                        .extend(rejected.then(|| param.as_str().to_owned()));
                }
            }
        }
        self.config
            .listings
            .save_rejections(&self.endpoint, &self.model, rejections)
            .map_err(|error| {
                Error::Other(format!("what the probe found could not be saved: {error}"))
            })
    }
}

/// What the requests of a probe used, as records.
#[derive(Default)]
struct Used(Mutex<Vec<Event>>);

impl EventSink for Used {
    fn write(&self, event: Event) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
        Ok(())
    }
}

/// Whether the endpoint took the request and then ran into the output limit, which
/// OpenAI answers with a 400 for a model that is still thinking when it does.
fn ran_out_of_room(error: &Error) -> bool {
    matches!(error, Error::Status { status: 400, message, .. }
        if message.contains("output limit was reached"))
}

#[cfg(test)]
mod tests;
