//! The usage report: what stored sessions say they used, by day and model.
//!
//! This reads the same records the budget is rebuilt from, and prices them at the
//! prices in force now (the config's, else the models.dev catalog's), so it can
//! answer for sessions that ended long ago without asking a provider anything. The CLI resolves which sessions to report
//! on and hands over where their logs are; reading, grouping, pricing, and the
//! text and JSON the report is printed as all live here, so they are testable
//! without a CLI.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::kept::KeptUsage;
use servo_agent_plugin_sdk::protocol::{CacheTtl, TurnId};
use servo_agent_plugin_sdk::usage_file;
use servo_agent_plugin_sdk::{Estimated, PriceTable, Pricing};

use crate::cost;
use crate::ledger;
use crate::totals::{grouped, usd};

/// A stored session to report on: what to call it, and where its log is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSource {
    pub id: String,
    pub title: Option<String>,
    /// The session's `events.jsonl`.
    pub log: PathBuf,
}

/// A UTC calendar date, `YYYY-MM-DD`, that exists.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day(String);

impl Day {
    /// A date written `YYYY-MM-DD`, or `None` when it is not one or is not on the
    /// calendar (`2026-02-30`).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        // Digits are checked as ASCII, so the length in bytes is the length in
        // characters and the slices below cannot split one.
        let shaped = text.len() == 10
            && text.bytes().enumerate().all(|(index, byte)| match index {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            });
        if !shaped {
            return None;
        }
        let year: u32 = text[..4].parse().ok()?;
        let month: u32 = text[5..7].parse().ok()?;
        let day: u32 = text[8..].parse().ok()?;
        (1..=days_in(year, month)?)
            .contains(&day)
            .then(|| Self(text.to_owned()))
    }

    /// The date as written, `YYYY-MM-DD`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How many days `month` has in `year`, or `None` for a month that does not exist.
fn days_in(year: u32, month: u32) -> Option<u32> {
    Some(match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return None,
    })
}

/// What a report covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// One session, named in the report's first line.
    Session(SessionSource),
    /// Every session given, which the caller chose to be all that are stored.
    All(Vec<SessionSource>),
    /// The sessions of one project, which the caller chose, under the folder that
    /// names it.
    Here {
        root: String,
        sessions: Vec<SessionSource>,
    },
}

/// What to report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub scope: Scope,
    /// What is kept of the deleted sessions the scope covers, and of what no session used.
    pub deleted: Vec<KeptUsage>,
    /// Count only requests sent on this UTC day or later.
    pub since: Option<Day>,
    /// Whether the report may show, and be priced by, what the provider's cache
    /// served. When false every request is read as one that reported no cache
    /// tokens: the cache figures are `None` and the cost prices all input at the
    /// input rate, so the report is the same whether a request hit or not.
    pub cache_visible: bool,
}

/// A session whose log could not be read, so it is not in the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreadable {
    pub id: String,
    pub reason: String,
}

/// The report, and the sessions it had to leave out.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub report: Report,
    pub unreadable: Vec<Unreadable>,
    /// Sessions whose full log was read because no saved usage described it.
    pub from_log: Vec<String>,
}

/// What one row, or the total, counts.
#[derive(Clone, Debug, PartialEq)]
pub struct Figures {
    pub(crate) turns: u64,
    pub(crate) requests: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    /// Input tokens served from the provider's cache; `None` when no request counted
    /// here reported it, which says nothing about whether a cache was used.
    pub(crate) cached_tokens: Option<u64>,
    /// Input tokens written into the provider's cache; `None` as `cached_tokens` is.
    pub(crate) cache_write_tokens: Option<u64>,
    /// The share of input tokens served from the cache, `0.0..=1.0`, over the
    /// requests that reported `cached_tokens`; `None` when none did or they sent no
    /// input.
    cache_hit_rate: Option<f64>,
    /// `None` when none of what this counts has a price.
    cost_usd: Option<f64>,
    cost_units: Option<u128>,
    estimated: Estimated,
}

impl Figures {
    #[must_use]
    pub fn turns(&self) -> u64 {
        self.turns
    }

    #[must_use]
    pub fn requests(&self) -> u64 {
        self.requests
    }

    #[must_use]
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }

    #[must_use]
    pub fn output_tokens(&self) -> u64 {
        self.output_tokens
    }

    #[must_use]
    pub fn cached_tokens(&self) -> Option<u64> {
        self.cached_tokens
    }

    #[must_use]
    pub fn cache_write_tokens(&self) -> Option<u64> {
        self.cache_write_tokens
    }

    #[must_use]
    pub fn cache_hit_rate(&self) -> Option<f64> {
        self.cache_hit_rate
    }

    #[must_use]
    pub fn cost_usd(&self) -> Option<f64> {
        self.cost_usd
    }

    /// The same cost in trillionths of a dollar, which add up exactly.
    #[must_use]
    pub fn cost_units(&self) -> Option<u64> {
        self.cost_units
            .map(|units| u64::try_from(units).unwrap_or(u64::MAX))
    }

    /// What of all this is an estimate, because a request was cut off.
    #[must_use]
    pub fn estimated(&self) -> Estimated {
        self.estimated
    }
}

/// One day on one model.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    day: String,
    /// `provider/model`.
    model: String,
    figures: Figures,
}

impl Row {
    /// The UTC day the row covers, as `YYYY-MM-DD`.
    #[must_use]
    pub fn day(&self) -> &str {
        &self.day
    }

    /// The `provider/model` the row covers.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    #[must_use]
    pub fn figures(&self) -> &Figures {
        &self.figures
    }
}

/// What the report's first line names.
#[derive(Clone, Debug, PartialEq)]
pub enum Heading {
    Session { id: String, title: Option<String> },
    All,
    Here { root: String },
}

/// What the sessions used, ready to print.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    heading: Heading,
    since: Option<Day>,
    /// The sessions whose logs were read.
    sessions: usize,
    /// The deleted sessions that are counted.
    deleted: usize,
    rows: Vec<Row>,
    total: Figures,
    /// Requests on a model neither the config nor the catalog has a price for.
    unpriced_requests: u64,
    /// Requests whose reply reported no input and no output tokens.
    no_usage_requests: u64,
    /// Sessions that were asked about and could not be read, so are not counted.
    skipped: Vec<Unreadable>,
}

impl Report {
    /// The report, also naming sessions the caller could not list, so a report that
    /// leaves them out says so.
    #[must_use]
    pub fn with_skipped(mut self, more: impl IntoIterator<Item = Unreadable>) -> Self {
        self.skipped.extend(more);
        self.skipped.sort_by(|a, b| a.id.cmp(&b.id));
        self
    }

    /// What the report's first line names.
    #[must_use]
    pub fn heading(&self) -> &Heading {
        &self.heading
    }

    /// The earliest UTC day counted, when the query asked for one.
    #[must_use]
    pub fn since(&self) -> Option<&Day> {
        self.since.as_ref()
    }

    /// How many sessions' logs were read.
    #[must_use]
    pub fn sessions(&self) -> usize {
        self.sessions
    }

    /// How many deleted sessions are counted.
    #[must_use]
    pub fn deleted(&self) -> usize {
        self.deleted
    }

    /// The per-day, per-model rows, in day and model order.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The totals over every row.
    #[must_use]
    pub fn total(&self) -> &Figures {
        &self.total
    }

    /// Requests on a model neither the config nor the catalog has a price for.
    #[must_use]
    pub fn unpriced_requests(&self) -> u64 {
        self.unpriced_requests
    }

    /// Requests whose reply reported no input and no output tokens.
    #[must_use]
    pub fn no_usage_requests(&self) -> u64 {
        self.no_usage_requests
    }

    /// Sessions that were asked about and could not be read.
    #[must_use]
    pub fn skipped(&self) -> &[Unreadable] {
        &self.skipped
    }

    /// The report as text: the scope line, then `draw_table` for the table, then
    /// any notes.
    ///
    /// The table is the caller's to draw, so the report looks like the caller's
    /// other listings without this crate knowing how they are drawn.
    #[must_use]
    pub fn render_text(
        &self,
        draw_table: impl FnOnce(Vec<String>, Vec<Vec<String>>) -> String,
    ) -> String {
        let mut text = self.scope_line();
        text.push('\n');
        if self.rows.is_empty() {
            text.push_str("No usage recorded.\n");
        } else {
            let headers = [
                "DAY (UTC)",
                "MODEL",
                "TURNS",
                "REQUESTS",
                "INPUT",
                "OUTPUT",
                "CACHE READ",
                "CACHE WRITE",
                "HIT RATE",
                "COST",
            ]
            .map(str::to_owned)
            .to_vec();
            let mut rows: Vec<Vec<String>> = self
                .rows
                .iter()
                .map(|row| cells(&row.day, &row.model, &row.figures))
                .collect();
            rows.push(cells("TOTAL", "", &self.total));
            text.push_str(&draw_table(headers, rows));
        }
        // An empty report still has notes: "no usage" over sessions that could not
        // be read is not the same statement as "no usage".
        let notes = self.notes();
        if !notes.is_empty() {
            text.push('\n');
            for note in notes {
                text.push_str(&note);
                text.push('\n');
            }
        }
        text
    }

    /// The first line: what the report covers.
    fn scope_line(&self) -> String {
        let since = self.since.as_ref().map(Day::as_str);
        match &self.heading {
            Heading::Session { id, title } => {
                let mut line = format!("Usage for session {}", printable(id));
                if let Some(title) = title {
                    line.push_str(&format!(" \"{}\"", printable(title)));
                }
                if let Some(since) = since {
                    line.push_str(&format!(", since {since}"));
                }
                line
            }
            Heading::All => {
                let mut line = format!("Usage across all {}", self.counted_sessions());
                if let Some(since) = since {
                    line.push_str(&format!(" since {since}"));
                }
                line
            }
            Heading::Here { root } => {
                let mut line = format!(
                    "Usage across {} in {}",
                    self.counted_sessions(),
                    printable(root)
                );
                if let Some(since) = since {
                    line.push_str(&format!(" since {since}"));
                }
                line
            }
        }
    }

    /// `212 sessions and 38 deleted ones`.
    fn counted_sessions(&self) -> String {
        let stored = counted(self.sessions as u64, "session");
        match self.deleted {
            0 => stored,
            deleted => format!("{stored} and {}", counted(deleted as u64, "deleted one")),
        }
    }

    /// What the table cannot say for itself, one line each.
    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        let in_rows: u64 = self.rows.iter().map(|row| row.figures.turns).sum();
        if in_rows != self.total.turns {
            notes.push(
                "A turn that sent requests on more than one day or model is counted in each \
                 row, so TURNS adds up to more than the total."
                    .to_owned(),
            );
        }
        match self.unpriced_requests {
            0 => {}
            1 => notes.push(
                "1 request used a model with no known price; its cost is not counted".to_owned(),
            ),
            count => notes.push(format!(
                "{} requests used models with no known price; their cost is not counted",
                grouped(count)
            )),
        }
        match self.no_usage_requests {
            0 => {}
            1 => notes.push(
                "1 request recorded no token usage, so its tokens and cost are not counted"
                    .to_owned(),
            ),
            count => notes.push(format!(
                "{} requests recorded no token usage, so their tokens and cost are not counted",
                grouped(count)
            )),
        }
        notes.extend(self.total.estimated.note());
        let ids = |skipped: &[Unreadable]| {
            skipped
                .iter()
                .map(|skipped| printable(&skipped.id))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self.skipped.as_slice() {
            [] => {}
            [one] => notes.push(format!(
                "1 session could not be read and is not counted: {}",
                ids(std::slice::from_ref(one))
            )),
            many => notes.push(format!(
                "{} sessions could not be read and are not counted: {}",
                grouped(many.len() as u64),
                ids(many)
            )),
        }
        notes
    }

    /// The report as one JSON object, `schema_version` 1.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let (kind, session) = match &self.heading {
            Heading::Session { id, title } => ("session", json!({"id": id, "title": title})),
            Heading::All => ("all", Value::Null),
            Heading::Here { .. } => ("here", Value::Null),
        };
        let mut report = json!({
            "schema_version": 1,
            "scope": {
                "kind": kind,
                "session": session,
                "since": self.since.as_ref().map(Day::as_str),
                "sessions": self.sessions,
                "deleted_sessions": self.deleted,
            },
            "rows": self.rows.iter().map(|row| {
                let mut object = json!({"day": row.day, "model": row.model});
                object
                    .as_object_mut()
                    .expect("a JSON object")
                    .extend(figures_json(&row.figures));
                object
            }).collect::<Vec<_>>(),
            "total": figures_json(&self.total),
            "unpriced_requests": self.unpriced_requests,
            "no_usage_requests": self.no_usage_requests,
            "estimated_requests": self.total.estimated.requests,
            "estimated_cost_usd": self.total.estimated.cost.map(|units| cost::to_usd(units.into())),
            "skipped_sessions": self.skipped.iter().map(|skipped| {
                json!({"id": skipped.id, "reason": skipped.reason})
            }).collect::<Vec<_>>(),
        });
        if let Heading::Here { root } = &self.heading {
            report["scope"]["root"] = json!(root);
        }
        servo_agent_plugin_sdk::json::sorted(report)
    }
}

/// A cost as the table shows it: `-` for none, else the shared money formatter.
fn cost_cell(cost_usd: Option<f64>) -> String {
    cost_usd.map_or_else(|| "-".to_owned(), usd)
}

/// A token count the provider may not have reported, as the table shows it: `-`
/// for none, so it is not read as a count of zero.
fn count_cell(count: Option<u64>) -> String {
    count.map_or_else(|| "-".to_owned(), grouped)
}

/// A hit rate as the table shows it: `-` for none, else a percentage to a tenth.
fn hit_rate_cell(rate: Option<f64>) -> String {
    rate.map_or_else(|| "-".to_owned(), |rate| format!("{:.1}%", rate * 100.0))
}

/// Text a terminal cannot act on, spelled out: a session's title is whatever its
/// first message said, and a control character in it could clear the screen or
/// end the line the report's scope is named on.
fn printable(text: &str) -> String {
    let mut spelled = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            spelled.push_str(&format!("\\u{{{:x}}}", ch as u32));
        } else {
            spelled.push(ch);
        }
    }
    spelled
}

/// `1 session`, `2 sessions`.
fn counted(count: u64, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {noun}{plural}", grouped(count))
}

/// The numbers of a row or the total, as JSON keys.
fn figures_json(figures: &Figures) -> serde_json::Map<String, Value> {
    let Value::Object(map) = json!({
        "turns": figures.turns,
        "requests": figures.requests,
        "input_tokens": figures.input_tokens,
        "output_tokens": figures.output_tokens,
        "cached_tokens": figures.cached_tokens,
        "cache_write_tokens": figures.cache_write_tokens,
        "cache_hit_rate": figures.cache_hit_rate,
        "cost_usd": figures.cost_usd,
    }) else {
        unreachable!("a JSON object literal is an object")
    };
    map
}

/// One table row's cells.
fn cells(day: &str, model: &str, figures: &Figures) -> Vec<String> {
    vec![
        day.to_owned(),
        model.to_owned(),
        grouped(figures.turns),
        grouped(figures.requests),
        grouped(figures.input_tokens),
        grouped(figures.output_tokens),
        count_cell(figures.cached_tokens),
        count_cell(figures.cache_write_tokens),
        hit_rate_cell(figures.cache_hit_rate),
        cost_cell(figures.cost_usd),
    ]
}

/// What one row, the total, or a live session has counted so far.
///
/// This is the one accumulator behind both the stored-session report and the
/// budget enforcement: every request is tallied through [`Self::record`] (or
/// [`Self::add_request`] and [`Self::add_reply`] live), and both paths price in
/// [`cost`] units, so the report and the stop agree to the last unit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    /// Turns that sent at least one request. A turn is told apart by its session
    /// in [`Self::record`]: ids are only unique within one.
    pub(crate) turns: u64,
    pub(crate) turn_ids: HashSet<(usize, TurnId)>,
    pub(crate) requests: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    /// Cache read and write tokens, `None` until a request reports one: the provider
    /// sends them only sometimes, and a total with nothing behind it is not a zero.
    pub(crate) cached_tokens: Option<u64>,
    pub(crate) cache_write_tokens: Option<u64>,
    /// What the hit rate is taken over: the cached tokens, held to the input they are
    /// part of, and the input, of the requests that reported cached tokens only.
    pub(crate) hit_cached: u64,
    pub(crate) hit_input: u64,
    /// Requests on a model with a price, and with none.
    pub(crate) priced: u64,
    pub(crate) unpriced: u64,
    /// Requests whose reply reported no tokens at all. A round with no reply (it was
    /// refused, failed, or interrupted) is not one: nothing was reported either way.
    pub(crate) no_usage: u64,
    /// What the priced requests cost, in [`cost`] units, so that a sum of any length
    /// is exact and becomes dollars once.
    pub(crate) cost_units: u128,
    /// The part of it all that requests which were cut off used.
    pub(crate) estimated: Estimated,
}

impl Tally {
    /// What a session's log says it used, at the prices in force today.
    ///
    /// A request on a model with no price adds its tokens and nothing to the cost.
    pub(crate) fn from_ledger(ledger: &ledger::Ledger, prices: &PriceTable) -> Self {
        let mut tally = Self::default();
        for record in &ledger.requests {
            let price = prices.get(&record.provider, &record.model);
            tally.record(0, record, price.as_ref());
        }
        tally
    }

    /// One more request is going out, the first of its turn when `opens_turn`.
    pub fn add_request(&mut self, opens_turn: bool) {
        self.requests += 1;
        self.turns += u64::from(opens_turn);
    }

    /// A reply came back with `usage`, from a model priced at `price` or not at all.
    ///
    /// The bytes are counted once: the cached and written tokens are parts of the
    /// input, so only the cost tells them apart.
    pub fn add_reply(
        &mut self,
        usage: servo_agent_plugin_sdk::protocol::Usage,
        price: Option<&Pricing>,
    ) {
        self.accumulate(usage, None, price);
    }

    pub(crate) fn record(
        &mut self,
        session: usize,
        record: &ledger::RequestRecord,
        price: Option<&Pricing>,
    ) {
        if let Some(turn_id) = &record.turn_id
            && self.turn_ids.insert((session, turn_id.clone()))
        {
            self.turns += 1;
        }
        self.requests += u64::from(record.counted());
        let usage = record.usage.unwrap_or_default();
        if record.usage.is_some_and(|usage| usage.says_nothing()) {
            self.no_usage += 1;
        }
        let cost = self.accumulate(usage, record.cache_ttl, price);
        if record.estimated {
            let cost = cost.map(|cost| u64::try_from(cost).unwrap_or(u64::MAX));
            self.estimated.add(&Estimated::new(1, cost));
        }
        // Its round is counted as one without a price already.
        if record.is_try() && cost.is_none() {
            self.unpriced -= 1;
        }
    }

    /// Add what one reply used, and answer what it cost.
    fn accumulate(
        &mut self,
        usage: servo_agent_plugin_sdk::protocol::Usage,
        ttl: Option<CacheTtl>,
        price: Option<&Pricing>,
    ) -> Option<u128> {
        self.input_tokens = self.input_tokens.saturating_add(usage.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(usage.output_tokens);
        if let Some(cached) = usage.cached_tokens {
            self.cached_tokens = Some(self.cached_tokens.unwrap_or(0).saturating_add(cached));
            // The count is part of the input, so a share cannot pass all of it.
            self.hit_cached = self
                .hit_cached
                .saturating_add(cached.min(usage.input_tokens));
            self.hit_input = self.hit_input.saturating_add(usage.input_tokens);
        }
        if let Some(written) = usage.cache_write_tokens {
            self.cache_write_tokens =
                Some(self.cache_write_tokens.unwrap_or(0).saturating_add(written));
        }
        let cost = cost::of_usage(usage, ttl, price);
        match cost {
            Some(cost) => {
                self.priced += 1;
                self.cost_units = self.cost_units.saturating_add(cost);
            }
            None => self.unpriced += 1,
        }
        cost
    }

    /// Turns that sent at least one request.
    #[must_use]
    pub fn turns(&self) -> u64 {
        self.turns
    }

    /// Model rounds, however many attempts each took.
    #[must_use]
    pub fn requests(&self) -> u64 {
        self.requests
    }

    #[must_use]
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }

    #[must_use]
    pub fn output_tokens(&self) -> u64 {
        self.output_tokens
    }

    /// Input plus output tokens the providers reported.
    #[must_use]
    pub fn tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    #[must_use]
    pub fn cached_tokens(&self) -> Option<u64> {
        self.cached_tokens
    }

    #[must_use]
    pub fn cache_write_tokens(&self) -> Option<u64> {
        self.cache_write_tokens
    }

    #[must_use]
    pub fn cache_hit_rate(&self) -> Option<f64> {
        (self.hit_input > 0).then(|| self.hit_cached as f64 / self.hit_input as f64)
    }

    /// The cost of what was priced, or `None` when requests were counted and none
    /// of them could be: `$0.00` would claim they were free.
    #[must_use]
    pub fn cost_usd(&self) -> Option<f64> {
        self.is_priced().then(|| cost::to_usd(self.cost_units))
    }

    fn is_priced(&self) -> bool {
        self.unpriced == 0 || self.priced > 0
    }

    /// Requests on a model with no known price.
    #[must_use]
    pub fn unpriced_requests(&self) -> u64 {
        self.unpriced
    }

    /// Requests whose reply reported no input and no output tokens.
    #[must_use]
    pub fn no_usage_requests(&self) -> u64 {
        self.no_usage
    }

    /// The tally as the report's numbers.
    #[must_use]
    pub fn figures(&self) -> Figures {
        Figures {
            turns: self.turns,
            requests: self.requests,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cached_tokens: self.cached_tokens,
            cache_write_tokens: self.cache_write_tokens,
            cache_hit_rate: self.cache_hit_rate(),
            cost_usd: self.cost_usd(),
            cost_units: self.is_priced().then_some(self.cost_units),
            estimated: self.estimated,
        }
    }
}

/// The rows and the total, while they are added up.
#[derive(Default)]
struct Sums {
    rows: BTreeMap<(String, String), Tally>,
    total: Tally,
}

impl Sums {
    /// Add `record` of the session at `index`, unless `query` is about later days.
    fn add(
        &mut self,
        query: &Query,
        prices: &PriceTable,
        index: usize,
        mut record: ledger::RequestRecord,
    ) {
        // The log's day is the UTC date of the request, so a plain comparison
        // of the two `YYYY-MM-DD` strings is the calendar's order.
        if query
            .since
            .as_ref()
            .is_some_and(|since| record.day.as_str() < since.as_str())
        {
            return;
        }
        // Stripped before anything is tallied, so the count, the hit rate, and
        // the cost all read a request that reported no cache tokens: the cost
        // is the input rate for all of the input, the same whether it hit or not.
        if !query.cache_visible
            && let Some(usage) = record.usage.as_mut()
        {
            usage.cached_tokens = None;
            usage.cache_write_tokens = None;
        }
        let price = prices.get(&record.provider, &record.model);
        let key = (
            record.day.clone(),
            format!("{}/{}", record.provider, record.model),
        );
        let row = self.rows.entry(key).or_default();
        row.record(index, &record, price.as_ref());
        self.total.record(index, &record, price.as_ref());
    }
}

/// The requests of `source`: what it saved with its log, when that still describes it,
/// else every request read from the log.
fn read_source(
    source: &SessionSource,
) -> Result<(Vec<ledger::RequestRecord>, bool), ledger::LedgerError> {
    let dir = source
        .log
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    if let Some(saved) = usage_file::read_for(dir, &source.log) {
        return Ok((
            saved.requests.iter().map(ledger::from_kept).collect(),
            false,
        ));
    }
    ledger::read(&source.log).map(|ledger| (ledger.requests, true))
}

/// Report on `query`, pricing every request at `prices`.
#[must_use]
pub fn report(query: &Query, prices: &PriceTable) -> Outcome {
    report_while(query, prices, |_| true)
}

/// How many logs are read at once at the most. The disk has no more to give after that.
const MOST_READERS: usize = 8;

/// [`report`], which says before each session how many are done and stops once `goes_on`
/// answers no. What it has by then is of no use, since it is only a part.
pub fn report_while(
    query: &Query,
    prices: &PriceTable,
    mut goes_on: impl FnMut(usize) -> bool,
) -> Outcome {
    let (heading, sources) = match &query.scope {
        Scope::Session(session) => (
            Heading::Session {
                id: session.id.clone(),
                title: session.title.clone(),
            },
            std::slice::from_ref(session),
        ),
        Scope::All(sources) => (Heading::All, sources.as_slice()),
        Scope::Here { root, sessions } => {
            (Heading::Here { root: root.clone() }, sessions.as_slice())
        }
    };

    let mut sums = Sums::default();
    let mut sessions = 0;
    let mut unreadable = Vec::new();
    let mut from_log = Vec::new();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        // Room for as many as there are readers, so what is read is soon added up.
        let readers = std::thread::available_parallelism().map_or(1, usize::from);
        let readers = readers.min(MOST_READERS).min(sources.len());
        let (send, read) = mpsc::sync_channel(readers);
        for _ in 0..readers {
            let (send, next) = (send.clone(), &next);
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(source) = sources.get(index) else {
                        break;
                    };
                    // Nobody takes it once the report was given up.
                    if send.send((index, read_source(source))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        for done in 0..sources.len() {
            if !goes_on(done) {
                break;
            }
            // A reader that panicked sends nothing more, and the scope passes that on.
            let Ok((index, records)) = read.recv() else {
                break;
            };
            match records {
                Ok((records, read_log)) => {
                    sessions += 1;
                    if read_log {
                        from_log.push((index, sources[index].id.clone()));
                    }
                    for record in records {
                        sums.add(query, prices, index, record);
                    }
                }
                Err(error) => unreadable.push((index, error.to_string())),
            }
        }
    });
    unreadable.sort_unstable();
    let unreadable: Vec<_> = unreadable
        .into_iter()
        .map(|(index, reason)| Unreadable {
            id: sources[index].id.clone(),
            reason,
        })
        .collect();
    for (index, usage) in query.deleted.iter().enumerate() {
        for record in ledger::kept(usage) {
            sums.add(query, prices, sources.len() + index, record);
        }
    }
    let Sums { rows, total } = sums;

    from_log.sort_by_key(|(index, _)| *index);
    let from_log = from_log.into_iter().map(|(_, id)| id).collect();
    Outcome {
        from_log,
        report: Report {
            heading,
            since: query.since.clone(),
            sessions,
            deleted: query
                .deleted
                .iter()
                .filter(|it| it.session.is_some())
                .count(),
            rows: rows
                .into_iter()
                .map(|((day, model), tally)| Row {
                    day,
                    model,
                    figures: tally.figures(),
                })
                .collect(),
            total: total.figures(),
            unpriced_requests: total.unpriced,
            no_usage_requests: total.no_usage,
            skipped: unreadable.clone(),
        },
        unreadable,
    }
}

#[cfg(test)]
mod tests;
