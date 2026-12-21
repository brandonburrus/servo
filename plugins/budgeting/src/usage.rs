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

use serde_json::{Value, json};
use servo_agent_sdk::protocol::TurnId;
use servo_agent_sdk::{PriceTable, Pricing};

use crate::cost;
use crate::ledger;
use crate::totals::{group_digits, grouped};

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
}

/// What to report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub scope: Scope,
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
}

/// What one row, or the total, counts.
#[derive(Clone, Debug, PartialEq)]
struct Figures {
    turns: u64,
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    /// Input tokens served from the provider's cache; `None` when no request counted
    /// here reported it, which says nothing about whether a cache was used.
    cached_tokens: Option<u64>,
    /// Input tokens written into the provider's cache; `None` as `cached_tokens` is.
    cache_write_tokens: Option<u64>,
    /// The share of input tokens served from the cache, `0.0..=1.0`, over the
    /// requests that reported `cached_tokens`; `None` when none did or they sent no
    /// input.
    cache_hit_rate: Option<f64>,
    /// `None` when none of what this counts has a price.
    cost_usd: Option<f64>,
}

/// One day on one model.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    day: String,
    /// `provider/model`.
    model: String,
    figures: Figures,
}

/// What the report's first line names.
#[derive(Clone, Debug, PartialEq)]
enum Heading {
    Session { id: String, title: Option<String> },
    All,
}

/// What the sessions used, ready to print.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    heading: Heading,
    since: Option<Day>,
    /// The sessions whose logs were read.
    sessions: usize,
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
                let mut line = format!(
                    "Usage across all {}",
                    counted(self.sessions as u64, "session")
                );
                if let Some(since) = since {
                    line.push_str(&format!(" since {since}"));
                }
                line
            }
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
        };
        json!({
            "schema_version": 1,
            "scope": {
                "kind": kind,
                "session": session,
                "since": self.since.as_ref().map(Day::as_str),
                "sessions": self.sessions,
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
            "skipped_sessions": self.skipped.iter().map(|skipped| {
                json!({"id": skipped.id, "reason": skipped.reason})
            }).collect::<Vec<_>>(),
        })
    }
}

/// A cost as the table shows it: `-` for none, four places under a dollar and two
/// from a dollar up.
///
/// A request costs fractions of a cent, which two places would show as `$0.00` and
/// so as free; from a dollar up the cents are the whole of what is worth reading.
fn cost_cell(cost_usd: Option<f64>) -> String {
    let Some(usd) = cost_usd else {
        return "-".to_owned();
    };
    let places = if usd < 1.0 { 4 } else { 2 };
    let text = format!("{usd:.places$}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    format!("${}.{fraction}", group_digits(whole))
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

/// What one row, or the total, has counted so far.
#[derive(Default)]
struct Tally {
    /// A turn is told apart by its session too: ids are only unique within one.
    turns: HashSet<(usize, TurnId)>,
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    /// Cache read and write tokens, `None` until a request reports one: the provider
    /// sends them only sometimes, and a total with nothing behind it is not a zero.
    cached_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    /// What the hit rate is taken over: the cached tokens, held to the input they are
    /// part of, and the input, of the requests that reported cached tokens only.
    hit_cached: u64,
    hit_input: u64,
    /// Requests on a model with a price, and with none.
    priced: u64,
    unpriced: u64,
    /// Requests whose reply reported no tokens at all. A round with no reply (it was
    /// refused, failed, or interrupted) is not one: nothing was reported either way.
    no_usage: u64,
    /// What the priced requests cost, in [`cost`] units, so that a sum of any length
    /// is exact and becomes dollars once. The budget is enforced in the same units,
    /// so the report and the stop agree to the last unit.
    cost_units: u128,
}

impl Tally {
    fn add(&mut self, session: usize, record: &ledger::RequestRecord, price: Option<&Pricing>) {
        self.turns.insert((session, record.turn_id.clone()));
        self.requests += 1;
        let usage = record.usage.unwrap_or_default();
        if record
            .usage
            .is_some_and(|usage| usage.input_tokens == 0 && usage.output_tokens == 0)
        {
            self.no_usage += 1;
        }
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
        match price {
            Some(price) => {
                self.priced += 1;
                self.cost_units = self.cost_units.saturating_add(cost::of_usage(usage, price));
            }
            None => self.unpriced += 1,
        }
    }

    /// The cost of what was priced, or `None` when requests were counted and none
    /// of them could be: `$0.00` would claim they were free.
    fn cost_usd(&self) -> Option<f64> {
        (self.unpriced == 0 || self.priced > 0).then(|| cost::to_usd(self.cost_units))
    }

    fn figures(&self) -> Figures {
        Figures {
            turns: self.turns.len() as u64,
            requests: self.requests,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cached_tokens: self.cached_tokens,
            cache_write_tokens: self.cache_write_tokens,
            cache_hit_rate: (self.hit_input > 0)
                .then(|| self.hit_cached as f64 / self.hit_input as f64),
            cost_usd: self.cost_usd(),
        }
    }
}

/// Report on `query`, pricing every request at `prices`.
#[must_use]
pub fn report(query: &Query, prices: &PriceTable) -> Outcome {
    let (heading, sources) = match &query.scope {
        Scope::Session(session) => (
            Heading::Session {
                id: session.id.clone(),
                title: session.title.clone(),
            },
            std::slice::from_ref(session),
        ),
        Scope::All(sources) => (Heading::All, sources.as_slice()),
    };

    let mut rows: BTreeMap<(String, String), Tally> = BTreeMap::new();
    let mut total = Tally::default();
    let mut sessions = 0;
    let mut unreadable = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let ledger = match ledger::read(&source.log) {
            Ok(ledger) => ledger,
            Err(error) => {
                unreadable.push(Unreadable {
                    id: source.id.clone(),
                    reason: error.to_string(),
                });
                continue;
            }
        };
        sessions += 1;
        for mut record in ledger.requests {
            // The log's day is the UTC date of the request, so a plain comparison
            // of the two `YYYY-MM-DD` strings is the calendar's order.
            if query
                .since
                .as_ref()
                .is_some_and(|since| record.day.as_str() < since.as_str())
            {
                continue;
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
            let model = format!("{}/{}", record.provider, record.model);
            let price = prices.get(&record.provider, &record.model);
            let key = (record.day.clone(), model);
            rows.entry(key)
                .or_default()
                .add(index, &record, price.as_ref());
            total.add(index, &record, price.as_ref());
        }
    }

    Outcome {
        report: Report {
            heading,
            since: query.since.clone(),
            sessions,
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
