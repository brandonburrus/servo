//! What each step took and cost, and what they come to together.

use servo_agent_plugin_sdk::{
    COMPACTION_PURPOSE, COST_UNITS_PER_USD, CacheTtl, EventPayload, InspectedStep, PriceTable,
    QuestionId, REVIEW_PURPOSE, ReqId, StepKind, StoredRecord, Usage, cost_of_reply,
};

pub(super) use crate::text::many;

/// Time and money.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Figures {
    /// What the model took to answer.
    pub(super) model_ms: u64,
    /// What commands took to run.
    pub(super) run_ms: u64,
    /// What the person took to answer a question.
    pub(super) wait_ms: u64,
    /// What reviews of commands took.
    pub(super) review_ms: u64,
    /// What the summaries of compactions took.
    pub(super) compact_ms: u64,
    /// What the working model was sent and answered, and Servo's own requests.
    pub(super) model: Spent,
    /// The same of the reviewer.
    pub(super) review: Spent,
    /// The same of the summaries of compactions.
    pub(super) compact: Spent,
}

/// What requests used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Spent {
    pub(super) requests: u64,
    pub(super) input: u64,
    pub(super) cached: u64,
    pub(super) output: u64,
    /// Trillionths of a dollar.
    pub(super) cost: u128,
    /// The requests to a model with no known price, which `cost` leaves out.
    pub(super) unpriced: u64,
    /// How often a request was cut off. What that used is an estimate.
    pub(super) cut: u64,
    /// The ones of these to a model with a known price.
    priced_cut: u64,
}

impl Figures {
    /// What `step` took and cost. Of the steps that one reply made, `first` says whether
    /// this is the one that has the reply's share.
    pub(super) fn of(step: &InspectedStep, first: bool, prices: &PriceTable) -> Self {
        let mut figures = Self::default();
        let mut asked = None;
        // One that was cut off has its count in the record that says so.
        let cut: Vec<&ReqId> = step
            .events
            .iter()
            .filter_map(|event| match &event.payload {
                EventPayload::ModelUnfinished { req_id, .. } => Some(req_id),
                _ => None,
            })
            .collect();
        let mut waits: Vec<Option<u64>> = Vec::new();
        for (event, record) in step.events.iter().zip(&step.records) {
            match &event.payload {
                EventPayload::ModelRequest {
                    provider,
                    model,
                    cache_ttl,
                    ..
                } => asked = Some((provider, model, *cache_ttl)),
                EventPayload::ModelResponse {
                    req_id,
                    usage,
                    latency_ms,
                    ..
                } if first => {
                    figures.model_ms += latency_ms;
                    if cut.contains(&req_id) {
                        figures.model.requests += 1;
                    } else if let Some((provider, model, ttl)) = asked {
                        figures.model.bill(prices, provider, model, *usage, ttl);
                    }
                }
                EventPayload::ModelUnfinished {
                    purpose,
                    provider,
                    model,
                    usage,
                    cache_ttl,
                    ..
                } => {
                    let spent = match purpose.as_deref() {
                        Some(REVIEW_PURPOSE) => &mut figures.review,
                        Some(COMPACTION_PURPOSE) => &mut figures.compact,
                        _ => &mut figures.model,
                    };
                    spent.cut_off(prices, provider, model, *usage, *cache_ttl);
                }
                // How long it took is in the record of the review, with the tries that failed.
                EventPayload::ModelSideRequest {
                    purpose,
                    provider,
                    model,
                    usage,
                    cache_ttl,
                    ..
                } if purpose == REVIEW_PURPOSE => {
                    figures
                        .review
                        .bill(prices, provider, model, *usage, *cache_ttl);
                }
                EventPayload::ModelSideRequest {
                    purpose,
                    provider,
                    model,
                    usage,
                    cache_ttl,
                    ..
                } if purpose == COMPACTION_PURPOSE => {
                    figures
                        .compact
                        .bill(prices, provider, model, *usage, *cache_ttl);
                }
                EventPayload::PermissionReviewed { latency_ms, .. } => {
                    figures.review_ms += latency_ms;
                }
                EventPayload::ModelSideRequest {
                    provider,
                    model,
                    usage,
                    latency_ms,
                    cache_ttl,
                    ..
                } => {
                    figures.model_ms += latency_ms;
                    figures
                        .model
                        .bill(prices, provider, model, *usage, *cache_ttl);
                }
                EventPayload::ToolFinished { outcome, .. }
                | EventPayload::ShellFinished { outcome, .. } => {
                    figures.run_ms += outcome.duration_ms;
                }
                EventPayload::PermissionRequested { .. }
                | EventPayload::ApprovalRequested { .. }
                | EventPayload::QuestionRequested { later: false, .. } => {
                    waits.push(record.at_ms);
                }
                EventPayload::QuestionResolved { question_id, .. }
                    if !is_waited_for(step, question_id) => {}
                EventPayload::PermissionResolved { .. }
                | EventPayload::ApprovalResolved { .. }
                | EventPayload::QuestionResolved { .. } => {
                    let asked = waits.pop().flatten();
                    figures.wait_ms += asked
                        .zip(record.at_ms)
                        .map_or(0, |(from, to)| to.saturating_sub(from));
                }
                _ => {}
            }
        }
        figures.compact_ms = covered(summarizing(step).collect());
        // A command that asked while it ran, as `ask-user` does, was running all that time.
        figures.run_ms = figures.run_ms.saturating_sub(asked_within(step));
        figures
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.model_ms += other.model_ms;
        self.run_ms += other.run_ms;
        self.wait_ms += other.wait_ms;
        self.review_ms += other.review_ms;
        self.compact_ms += other.compact_ms;
        self.model.add(&other.model);
        self.review.add(&other.review);
        self.compact.add(&other.compact);
    }

    /// How long the step took, whatever it was spent on.
    pub(super) fn ms(&self) -> u64 {
        self.model_ms + self.run_ms + self.wait_ms + self.review_ms + self.compact_ms
    }

    /// What every request of it used, whatever it was for.
    pub(super) fn spent(&self) -> Spent {
        let mut spent = self.model;
        spent.add(&self.review);
        spent.add(&self.compact);
        spent
    }
}

impl Spent {
    fn bill(
        &mut self,
        prices: &PriceTable,
        provider: &str,
        model: &str,
        usage: Usage,
        ttl: Option<CacheTtl>,
    ) {
        self.requests += 1;
        if !self.charge(prices, provider, model, usage, ttl) {
            self.unpriced += 1;
        }
    }

    /// Count a try that was cut off, which is no request of its own.
    fn cut_off(
        &mut self,
        prices: &PriceTable,
        provider: &str,
        model: &str,
        usage: Usage,
        ttl: Option<CacheTtl>,
    ) {
        self.cut += 1;
        self.priced_cut += u64::from(self.charge(prices, provider, model, usage, ttl));
    }

    /// Add what was used, and answer whether it has a price.
    fn charge(
        &mut self,
        prices: &PriceTable,
        provider: &str,
        model: &str,
        usage: Usage,
        ttl: Option<CacheTtl>,
    ) -> bool {
        self.input += usage.input_tokens;
        self.cached += usage.cached_tokens.unwrap_or(0);
        self.output += usage.output_tokens;
        let cost = cost_of_reply(usage, ttl, prices.get(provider, model).as_ref());
        self.cost += cost.unwrap_or(0);
        cost.is_some()
    }

    fn add(&mut self, other: &Self) {
        self.requests += other.requests;
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
        self.cost += other.cost;
        self.unpriced += other.unpriced;
        self.cut += other.cut;
        self.priced_cut += other.priced_cut;
    }

    /// Whether nothing was asked.
    pub(super) fn is_none(&self) -> bool {
        self.requests == 0 && self.cut == 0
    }

    /// The cost, or nothing when no request of it has a price.
    pub(super) fn money(&self) -> Option<String> {
        (self.requests > self.unpriced || self.priced_cut > 0).then(|| money(self.cost))
    }

    /// How much of the input the provider had read before, as a share of it.
    pub(super) fn cached_share(&self) -> Option<String> {
        (self.input > 0 && self.cached > 0).then(|| {
            format!(
                "{}% from cache",
                self.cached.min(self.input) * 100 / self.input
            )
        })
    }
}

/// Whether a call of `step` stood still until question `id` was answered.
fn is_waited_for(step: &InspectedStep, id: &QuestionId) -> bool {
    step.events.iter().any(|event| {
        matches!(&event.payload, EventPayload::QuestionRequested { question_id, later: false, .. }
            if question_id == id)
    })
}

/// How long the command of `step` waited for the person or a reviewer while it ran.
fn asked_within(step: &InspectedStep) -> u64 {
    let started = step
        .events
        .iter()
        .position(|event| matches!(event.payload, EventPayload::ToolStarted { .. }));
    let Some(started) = started else {
        return 0;
    };
    let mut from = None;
    let mut waited = 0;
    for (event, record) in step.events.iter().zip(&step.records).skip(started) {
        match &event.payload {
            EventPayload::QuestionRequested { later: false, .. }
            | EventPayload::ApprovalRequested { .. } => {
                from = record.at_ms;
            }
            // Of a command that a script of it called.
            EventPayload::PermissionReviewed { latency_ms, .. } => waited += latency_ms,
            EventPayload::QuestionResolved { question_id, .. }
                if !is_waited_for(step, question_id) => {}
            EventPayload::QuestionResolved { .. } | EventPayload::ApprovalResolved { .. } => {
                waited += from
                    .take()
                    .zip(record.at_ms)
                    .map_or(0, |(from, to)| to.saturating_sub(from));
            }
            _ => {}
        }
    }
    waited
}

/// From when to when, in milliseconds since the Unix epoch.
pub(super) type Span = (u64, u64);

/// When each message of `steps` was worked on, by the message's place.
///
/// A message is worked on until its turn ends or another message joins the turn, so the
/// spans of a log never overlap and come to the time the session worked.
pub(super) fn spans(steps: &[InspectedStep]) -> Vec<Option<Span>> {
    let mut spans = vec![None; steps.len()];
    let heads: Vec<usize> = (0..steps.len())
        .filter(|at| steps[*at].kind == StepKind::Message)
        .collect();
    // Until when the turn goes that the message before it is part of.
    let mut turn: Option<u64> = None;
    for (index, &at) in heads.iter().enumerate() {
        let Some(from) = steps[at].at_ms else {
            continue;
        };
        let next = heads.get(index + 1).copied();
        let last = (at..next.unwrap_or(steps.len()))
            .flat_map(|at| steps[at].records.iter().filter_map(|record| record.at_ms))
            .max()
            .unwrap_or(from);
        let begins = when(&steps[at], |payload| {
            matches!(payload, EventPayload::TurnStarted { .. })
        });
        let ends = when(&steps[at], |payload| {
            matches!(payload, EventPayload::TurnFinished { .. })
        });
        if begins.is_some() || turn.is_some_and(|end| end < from) {
            turn = ends;
        }
        let joined = next.and_then(|next| steps[next].at_ms);
        let to = match (turn, joined) {
            (Some(end), Some(joined)) => end.min(joined),
            (Some(end), None) => end,
            // It never ended, or goes on now.
            (None, _) => last,
        };
        spans[at] = Some((from, to.max(from)));
    }
    spans
}

/// When each summary of a compaction was waited for. Several are at once, and one that the
/// person asked for between two turns is in the span of neither.
pub(super) fn summarizing(step: &InspectedStep) -> impl Iterator<Item = Span> {
    let pairs = step.events.iter().zip(&step.records);
    pairs.filter_map(|(event, record)| match &event.payload {
        EventPayload::ModelSideRequest {
            purpose,
            latency_ms,
            ..
        } if purpose == COMPACTION_PURPOSE => {
            let ended = record.at_ms?;
            Some((ended.saturating_sub(*latency_ms), ended))
        }
        _ => None,
    })
}

fn when(step: &InspectedStep, is: impl Fn(&EventPayload) -> bool) -> Option<u64> {
    let mut pairs = step.events.iter().zip(&step.records);
    let (_, record): (_, &StoredRecord) = pairs.find(|(event, _)| is(&event.payload))?;
    record.at_ms
}

/// How much time `spans` cover, counting what overlaps once.
pub(super) fn covered(mut spans: Vec<Span>) -> u64 {
    spans.sort_unstable();
    let mut total = 0;
    let mut until = 0;
    for (from, to) in spans {
        total += to.saturating_sub(from.max(until));
        until = until.max(to);
    }
    total
}

/// `820ms`, `16.0s`, `4m 05s`, or `2h 03m`.
pub(super) fn time(ms: u64) -> String {
    let seconds = ms / 1_000;
    match ms {
        0..1_000 => format!("{ms}ms"),
        1_000..60_000 => format!("{seconds}.{}s", ms % 1_000 / 100),
        60_000..3_600_000 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds % 3_600 / 60),
    }
}

/// `$0.0214` for less than ten cents, and `$1.52` for more.
pub(super) fn money(cost: u128) -> String {
    #[allow(clippy::cast_precision_loss)]
    let dollars = cost as f64 / COST_UNITS_PER_USD;
    match dollars {
        dollars if dollars < 0.1 => format!("${dollars:.4}"),
        dollars => format!("${dollars:.2}"),
    }
}

/// `820`, `12.3k`, or `1.2M`.
pub(super) fn count(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{}.{}k", tokens / 1_000, tokens % 1_000 / 100),
        _ => format!("{}.{}M", tokens / 1_000_000, tokens % 1_000_000 / 100_000),
    }
}

/// The tokens that `text` is about, at four bytes each.
pub(super) fn tokens(bytes: usize) -> String {
    format!("~{} tokens", count(bytes as u64 / 4))
}

/// `part` of `whole` in thousandths.
pub(super) fn share(part: u64, whole: u64) -> u16 {
    let whole = whole.max(1);
    u16::try_from(part.min(whole).saturating_mul(1_000) / whole).unwrap_or(1_000)
}
