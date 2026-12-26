//! Asking a model yes or no questions, whichever kind of model it is.
//!
//! An ordinary model is told how to answer and its reply is read as JSON. A decision
//! model gives one probability per question, and a cutoff turns each into a yes or a
//! no. Whoever asks gets the same [`Decision`] from both. The contract is
//! `spec/tech/auto-permissions.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    Answer, CommittedPayload, Decider, Decision, DecisionModel, DecisionRequest, Error,
    FinishReason, Media, Message, ModelRef, ModelRequest, Provider, Question, ReasoningEffort,
    ReqId, Result, Usage, estimate_tokens,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use crate::backup::{no_backup_worked, too_small};
use crate::config::{CacheMode, Cutoff, ReasoningProfile};
use crate::events::Emitter;
use crate::permissions::plain_error;
use crate::plugins::RedactionBoundary;
use crate::retry::{RetryPolicy, attempt_with_retry};
use crate::session::ModelChoice;
use crate::side_request::send;
use crate::tree::Bill;

/// How long one try of a decision model may take.
const DECISION_TRY: Duration = Duration::from_secs(10);
/// How long one try of an ordinary model may take.
const ORDINARY_TRY: Duration = Duration::from_secs(20);

/// A model that answers questions, ready to be asked.
#[derive(Clone)]
pub(crate) struct Judge {
    pub(crate) choice: ModelChoice,
    pub(crate) kind: JudgeKind,
    pub(crate) retry: RetryPolicy,
}

#[derive(Clone)]
pub(crate) enum JudgeKind {
    Ordinary {
        provider: Arc<dyn Provider>,
        profile: Box<ReasoningProfile>,
        /// It holds its answer to a JSON schema.
        structured: bool,
    },
    Decision {
        model: Arc<dyn DecisionModel>,
        cutoff: Cutoff,
        /// The config sets the cutoff. Otherwise it is Servo's estimate.
        cutoff_set: bool,
        window: Option<u64>,
    },
}

impl fmt::Debug for Judge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Judge")
            .field("choice", &self.choice)
            .finish_non_exhaustive()
    }
}

impl Judge {
    /// `provider/model`.
    fn name(&self) -> String {
        format!("{}/{}", self.choice.provider, self.choice.model)
    }

    /// The cutoff of a decision model, and whether the config sets it.
    pub(crate) fn cutoff(&self) -> Option<(Cutoff, bool)> {
        match &self.kind {
            JudgeKind::Ordinary { .. } => None,
            JudgeKind::Decision {
                cutoff, cutoff_set, ..
            } => Some((*cutoff, *cutoff_set)),
        }
    }

    /// How many tokens it can read at once, when that is known.
    pub(crate) fn window(&self) -> Option<u64> {
        match &self.kind {
            JudgeKind::Ordinary { profile, .. } => profile.context_window,
            JudgeKind::Decision { window, .. } => *window,
        }
    }
}

/// A backup of a [`Judge`], which is made ready when it is needed: that may read the
/// secret store.
#[derive(Clone)]
pub(crate) struct Standby {
    /// `provider/model`.
    pub(crate) name: String,
    pub(crate) judge: Arc<dyn Fn() -> Result<Judge> + Send + Sync>,
}

/// A judge with its backups. Once one of them has answered, it is asked first.
pub(crate) struct Judges {
    main: Judge,
    standbys: Vec<Standby>,
    in_use: Mutex<Option<Judge>>,
}

impl fmt::Debug for Judges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Judges")
            .field("in_use", &self.in_use())
            .field("standbys", &self.standbys.len())
            .finish_non_exhaustive()
    }
}

impl Judges {
    pub(crate) fn new(main: Judge, standbys: Vec<Standby>) -> Self {
        let main_name = main.name();
        Self {
            main,
            standbys: standbys
                .into_iter()
                .filter(|standby| standby.name != main_name)
                .collect(),
            in_use: Mutex::new(None),
        }
    }

    /// The one that is asked next.
    pub(crate) fn in_use(&self) -> Judge {
        let in_use = self.in_use.lock().unwrap_or_else(PoisonError::into_inner);
        in_use.as_ref().unwrap_or(&self.main).clone()
    }

    fn go_on_with(&self, judge: Judge) {
        *self.in_use.lock().unwrap_or_else(PoisonError::into_inner) = Some(judge);
    }

    /// The others, in the order they are tried when `failed` cannot be reached.
    fn others(&self, failed: &Judge) -> Vec<Standby> {
        let main = self.main.clone();
        let main = Standby {
            name: self.main.name(),
            judge: Arc::new(move || Ok(main.clone())),
        };
        let failed = failed.name();
        std::iter::once(main)
            .chain(self.standbys.iter().cloned())
            .filter(|standby| standby.name != failed)
            .collect()
    }
}

/// [`Judges`] asked on behalf of one session.
pub(crate) struct Asking<'a> {
    pub(crate) judges: &'a Judges,
    pub(crate) redaction: &'a RedactionBoundary,
    pub(crate) emitter: &'a Emitter,
    /// Told what each answered request used.
    pub(crate) spent: &'a (dyn Fn(Bill) + Send + Sync),
    /// The folder that keeps what was asked, for whoever takes the answers apart later.
    pub(crate) keep: Option<&'a Path>,
}

/// What a model was asked, as it is kept in a file named by the `req_id` of its record.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub(crate) instructions: String,
    pub(crate) state: String,
    pub(crate) questions: Vec<KeptQuestion>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct KeptQuestion {
    pub(crate) id: String,
    pub(crate) text: String,
}

/// Where what was asked as `req_id` is kept, or `None` for an id that is no file name.
pub(crate) fn kept_at(folder: &Path, req_id: &ReqId) -> Option<PathBuf> {
    let name = req_id.to_string();
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    (!name.is_empty() && name.chars().all(plain)).then(|| folder.join(format!("{name}.json")))
}

#[async_trait]
impl Decider for Asking<'_> {
    async fn decide(&self, request: DecisionRequest) -> Result<Decision> {
        if request.questions.is_empty() {
            return Ok(Decision::default());
        }
        let first = self.judges.in_use();
        let others = self.judges.others(&first);
        let error = match self.one(&first, !others.is_empty()).decide(&request).await {
            Err(error) if error.is_retryable() && !others.is_empty() => error,
            answered => return answered,
        };
        let mut unusable = Vec::new();
        for other in others {
            match self.instead(&other, &request).await {
                Ok((judge, decision)) => {
                    self.judges.go_on_with(judge);
                    return Ok(decision);
                }
                Err(why) => {
                    let why = plain_error(&self.redaction.redact_error(why));
                    unusable.push(format!("{}: {why}", other.name));
                }
            }
        }
        Err(no_backup_worked(error, &unusable))
    }
}

impl Asking<'_> {
    fn one<'a>(&'a self, judge: &'a Judge, hurried: bool) -> One<'a> {
        One {
            judge,
            redaction: self.redaction,
            emitter: self.emitter,
            spent: self.spent,
            keep: self.keep,
            hurried,
        }
    }

    async fn instead(
        &self,
        standby: &Standby,
        request: &DecisionRequest,
    ) -> Result<(Judge, Decision)> {
        let ready = Arc::clone(&standby.judge);
        let judge = tokio::task::spawn_blocking(move || ready())
            .await
            .map_err(|error| Error::Other(format!("it could not be made ready: {error}")))??;
        let asks: usize = request.questions.iter().map(|asked| asked.text.len()).sum();
        let holds = estimate_tokens(request.instructions.len() + request.state.len() + asks);
        if let Some(why) = too_small(judge.window(), holds) {
            return Err(Error::Invalid(why));
        }
        let decision = self.one(&judge, true).decide(request).await?;
        Ok((judge, decision))
    }
}

/// One [`Judge`] asked on behalf of one session.
struct One<'a> {
    judge: &'a Judge,
    redaction: &'a RedactionBoundary,
    emitter: &'a Emitter,
    spent: &'a (dyn Fn(Bill) + Send + Sync),
    keep: Option<&'a Path>,
    /// Another can be asked in its place, and somebody waits for the answer: it is tried
    /// twice, and once when it does not answer in time.
    hurried: bool,
}

impl One<'_> {
    async fn decide(&self, request: &DecisionRequest) -> Result<Decision> {
        match &self.judge.kind {
            JudgeKind::Ordinary {
                provider,
                profile,
                structured,
            } => {
                // It reads all its questions together, so what a project wrote goes
                // in a request of its own.
                let (theirs, ours): (Vec<_>, Vec<_>) = request
                    .questions
                    .iter()
                    .cloned()
                    .partition(|question| question.untrusted);
                let ask = |questions: Vec<Question>| {
                    self.ordinary(provider, profile, *structured, request, questions)
                };
                let (mut decision, second) = tokio::try_join!(ask(ours), ask(theirs))?;
                decision.answers.extend(second.answers);
                decision.req_ids.extend(second.req_ids);
                // Where nothing else said why, this did.
                if decision.reason.is_none() {
                    decision.reason = second.reason;
                }
                Ok(decision)
            }
            JudgeKind::Decision { model, cutoff, .. } => {
                self.probabilities(model, *cutoff, request).await
            }
        }
    }

    async fn probabilities(
        &self,
        model: &Arc<dyn DecisionModel>,
        cutoff: Cutoff,
        request: &DecisionRequest,
    ) -> Result<Decision> {
        let started = Instant::now();
        let attempt = |cancel: CancellationToken| async move {
            model.prepare().await?;
            let mut request = request.clone();
            if let Some(pass) = self.redaction.pass() {
                pass.text(&mut request.instructions);
                pass.text(&mut request.state);
                for question in &mut request.questions {
                    pass.text(&mut question.text);
                }
            }
            model.decide(&request, cancel).await
        };
        let answered = self.retried(DECISION_TRY, attempt).await?;
        let req_id = self.record(request, None, answered.usage, started);
        self.keep(&req_id, request, &request.questions).await;
        let answers = request
            .questions
            .iter()
            .map(|question| {
                let probability = answered
                    .by_question
                    .get(&question.id)
                    .copied()
                    .filter(|probability| probability.is_finite())
                    .ok_or_else(|| {
                        Error::Decode(format!("there is no answer to {}", question.id))
                    })?;
                // It has to be surer to excuse something than to raise a concern.
                let from = if question.excuses {
                    1.0 - cutoff.get()
                } else {
                    cutoff.get()
                };
                Ok(Answer::new(
                    question.id.clone(),
                    probability >= from,
                    Some(probability),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Decision::new(answers, None, vec![req_id]))
    }

    async fn ordinary(
        &self,
        provider: &Arc<dyn Provider>,
        profile: &ReasoningProfile,
        structured: bool,
        request: &DecisionRequest,
        questions: Vec<Question>,
    ) -> Result<Decision> {
        if questions.is_empty() {
            return Ok(Decision::default());
        }
        let names = wire_names(&questions)?;
        let wanted = ordinary_request(profile, structured, request, &questions, &names);
        let started = Instant::now();
        let wanted = &wanted;
        let attempt = |cancel: CancellationToken| async move {
            // First, because the key a provider resolves on first use is a secret to
            // scrub from then on.
            provider.prepare().await?;
            let mut wanted = wanted.clone();
            if let Some(pass) = self.redaction.pass() {
                pass.request(&mut wanted);
            }
            let said = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(Error::Other("cancelled".to_owned())),
                said = send(&**provider, &wanted) => said?,
            };
            if said.finish.is_none() {
                return Err(Error::Stream(
                    "the reply ended before saying why it stopped".to_owned(),
                ));
            }
            Ok(said)
        };
        let said = self.retried(ORDINARY_TRY, attempt).await?;
        let declined = said.declined();
        let req_id = self.record(request, said.finish, said.usage, started);
        self.keep(&req_id, request, &questions).await;
        if declined {
            return Err(Error::Other("the model declined to answer".to_owned()));
        }
        let (answers, reason) = read_answers(&said.text, &questions, &names)?;
        let reason = reason.map(|reason| self.redaction.redact_text(&reason));
        Ok(Decision::new(answers, reason, vec![req_id]))
    }

    /// Run `attempt`, each try within `limit`, until one works.
    async fn retried<T, F: Future<Output = Result<T>>>(
        &self,
        limit: Duration,
        attempt: impl Fn(CancellationToken) -> F,
    ) -> Result<T> {
        // Whoever stops waiting drops this future, and the request with it.
        let never = CancellationToken::new();
        // What ends the tries is `Ok`: an answer, or a wait that is not worth another.
        let one = || async {
            let cancel = CancellationToken::new();
            let _stop = cancel.clone().drop_guard();
            match tokio::time::timeout(limit, attempt(cancel)).await {
                Ok(answered) => answered.map(Ok),
                Err(_) => {
                    let error =
                        Error::Timeout(format!("there was no answer within {} s", limit.as_secs()));
                    if self.hurried {
                        Ok(Err(error))
                    } else {
                        Err(error)
                    }
                }
            }
        };
        let policy = if self.hurried {
            self.judge.retry.of_backup()
        } else {
            self.judge.retry
        };
        attempt_with_retry(&policy, &never, one, |_| {})
            .await
            .and_then(|answered| {
                answered.ok_or_else(|| Error::Other("the request was cancelled".to_owned()))?
            })
            .map_err(|error| self.redaction.redact_error(error))
    }

    /// Keep what was asked as `req_id`. The log does not hold it, and what it was made of can
    /// change.
    async fn keep(&self, req_id: &ReqId, request: &DecisionRequest, questions: &[Question]) {
        let Some((folder, file)) = self
            .keep
            .and_then(|folder| Some((folder, kept_at(folder, req_id)?)))
        else {
            return;
        };
        let pass = self.redaction.pass();
        let scrubbed = |text: &str| {
            let mut text = text.to_owned();
            if let Some(pass) = &pass {
                pass.text(&mut text);
            }
            text
        };
        let kept = Kept {
            instructions: scrubbed(&request.instructions),
            state: scrubbed(&request.state),
            questions: questions
                .iter()
                .map(|question| KeptQuestion {
                    id: question.id.clone(),
                    text: scrubbed(&question.text),
                })
                .collect(),
        };
        let written = async {
            // It holds what the owner said and what a command would do.
            let mut private = tokio::fs::DirBuilder::new();
            private.recursive(true).mode(0o700).create(folder).await?;
            let kept = serde_json::to_vec_pretty(&kept)?;
            let mut options = tokio::fs::OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            let mut file = options.open(&file).await?;
            file.write_all(&kept).await?;
            file.flush().await
        };
        if let Err(error) = written.await {
            self.emitter.commit(CommittedPayload::Warning {
                code: "review_kept".to_owned(),
                message: format!("what a review was asked could not be kept: {error}"),
                hint: None,
            });
        }
    }

    /// Record an answered request and what it used.
    fn record(
        &self,
        request: &DecisionRequest,
        finish: Option<FinishReason>,
        usage: Usage,
        started: Instant,
    ) -> ReqId {
        let choice = &self.judge.choice;
        (self.spent)(Bill {
            model: ModelRef::new(&choice.provider, &choice.model),
            usage,
        });
        let req_id = ReqId::from(format!("side_{}", crate::id::new_id_string()));
        self.emitter.commit(CommittedPayload::ModelSideRequest {
            req_id: req_id.clone(),
            purpose: request.purpose.clone(),
            provider: choice.provider.clone(),
            model: choice.model.clone(),
            finish_reason: finish.unwrap_or_else(|| FinishReason::new(FinishReason::STOP)),
            usage,
            latency_ms: started.elapsed().as_millis() as u64,
        });
        req_id
    }
}

/// Each question's name on the wire, which has only letters, digits, and `_`, in the
/// order of the questions.
pub(crate) fn wire_names(questions: &[Question]) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    questions
        .iter()
        .map(|question| {
            let name: String = question
                .id
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            if name.is_empty() || !seen.insert(name.clone()) {
                return Err(Error::Invalid(format!(
                    "the id {:?} of a question is empty, or another question has it",
                    question.id
                )));
            }
            Ok(name)
        })
        .collect()
}

/// The request for a model that writes prose. What stays the same from one request to
/// the next comes first, so that its cache is used.
fn ordinary_request(
    profile: &ReasoningProfile,
    structured: bool,
    request: &DecisionRequest,
    questions: &[Question],
    names: &[String],
) -> ModelRequest {
    let mut system = format!("{}\n\nQuestions:\n", request.instructions.trim());
    for (name, question) in names.iter().zip(questions) {
        system.push_str(&format!("- {name}: {}\n", question.text));
    }
    system.push_str(
        "\nReply with one JSON object and nothing else: \
         {\"reason\": \"one sentence that explains the most important answer\", \
         \"answers\": {\"<question>\": true or false}}. \
         Answer every question by its name, true for yes and false for no.",
    );
    let mut params = profile.request.clone();
    params.remove("tool_choice");
    params.remove("parallel_tool_calls");
    // A `null` keeps the encoder from adding a format of the endpoint's own.
    let format = if structured {
        answer_schema(names)
    } else {
        Value::Null
    };
    params.insert("response_format".to_owned(), format);
    let mut wanted = ModelRequest::new(
        system,
        vec![Message::user(request.state.clone())],
        Vec::new(),
        params,
        profile
            .default
            .clone()
            .or_else(|| least_effort(&profile.supported)),
        profile.caching == CacheMode::Markers,
        Media::default(),
    );
    wanted.dialect = profile.dialect;
    wanted.max_output_tokens = profile.max_output_tokens;
    wanted.cache_ttl = profile.cache_ttl;
    wanted
}

fn answer_schema(names: &[String]) -> Value {
    let answers: Map<String, Value> = names
        .iter()
        .map(|name| (name.clone(), json!({ "type": "boolean" })))
        .collect();
    json!({
        "type": "json_schema",
        "json_schema": {
            "name": "answers",
            "strict": true,
            "schema": {
                "type": "object",
                "properties": {
                    "reason": { "type": "string" },
                    "answers": {
                        "type": "object",
                        "properties": answers,
                        "required": names,
                        "additionalProperties": false,
                    },
                },
                "required": ["reason", "answers"],
                "additionalProperties": false,
            },
        },
    })
}

/// The lowest level that still thinks. A level nobody here knows counts as higher than
/// those that are known, in the order the config lists them.
fn least_effort(supported: &[ReasoningEffort]) -> Option<ReasoningEffort> {
    const KNOWN: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];
    supported
        .iter()
        .filter(|effort| effort.as_str() != "none")
        .min_by_key(|effort| {
            KNOWN
                .iter()
                .position(|known| *known == effort.as_str())
                .unwrap_or(KNOWN.len())
        })
        .cloned()
}

/// Read the answers from what a model wrote. Anything but a yes or no for every
/// question is no answer at all.
fn read_answers(
    text: &str,
    questions: &[Question],
    names: &[String],
) -> Result<(Vec<Answer>, Option<String>)> {
    #[derive(serde::Deserialize)]
    struct Written {
        answers: BTreeMap<String, bool>,
        #[serde(default)]
        reason: Option<String>,
    }
    let unfit = |why: String| Error::Decode(format!("the answer does not fit the format: {why}"));
    // Some models put the object in a code block however they are asked.
    let object = text
        .find('{')
        .zip(text.rfind('}'))
        .and_then(|(start, end)| text.get(start..=end))
        .ok_or_else(|| unfit("it holds no JSON object".to_owned()))?;
    let written: Written =
        serde_json::from_str(object).map_err(|error| unfit(error.to_string()))?;
    let answers = names
        .iter()
        .zip(questions)
        .map(|(name, question)| {
            written
                .answers
                .get(name)
                .map(|yes| Answer::new(question.id.clone(), *yes, None))
                .ok_or_else(|| unfit(format!("{name} is not answered")))
        })
        .collect::<Result<_>>()?;
    let reason = written
        .reason
        .map(|reason| reason.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|reason| !reason.is_empty());
    Ok((answers, reason))
}

#[cfg(test)]
mod tests;
