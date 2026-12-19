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
mod tests {
    use super::*;

    #[test]
    fn a_date_written_year_month_day_is_a_day() {
        for text in ["2026-12-18", "2026-01-01", "1999-12-31", "2026-07-31"] {
            assert_eq!(Day::parse(text).expect(text).as_str(), text);
        }
    }

    #[test]
    fn text_that_is_not_in_the_form_is_not_a_day() {
        for text in [
            "",
            "today",
            "2026",
            "2026-12",
            "26-12-18",
            "2026/12/18",
            "2026-1-18",
            "2026-12-8",
            "2026-12-18T00:00:00Z",
            "2026-12-18 ",
            " 2026-12-18",
            "+026-12-18",
            "２０２６-12-18",
        ] {
            assert_eq!(Day::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_date_that_is_not_on_the_calendar_is_not_a_day() {
        for text in [
            "2026-00-10",
            "2026-13-01",
            "2026-12-00",
            "2026-12-32",
            "2026-04-31",
            "2026-02-30",
            "2026-02-29",
        ] {
            assert_eq!(Day::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_leap_day_is_on_the_calendar_only_in_a_leap_year() {
        assert!(Day::parse("2024-02-29").is_some());
        assert!(Day::parse("2000-02-29").is_some(), "divisible by 400");
        assert!(
            Day::parse("2100-02-29").is_none(),
            "divisible by 100 and not 400"
        );
        assert!(Day::parse("2026-02-29").is_none());
        assert!(Day::parse("2026-02-28").is_some());
    }

    #[test]
    fn days_order_by_the_calendar() {
        let early = Day::parse("2026-12-09").unwrap();
        let late = Day::parse("2026-12-18").unwrap();
        assert!(early < late);
        assert!(Day::parse("2025-12-31").unwrap() < Day::parse("2026-01-01").unwrap());
    }

    use crate::ledger::fixtures::{Log, request_record};
    use serde_json::json;

    /// Session logs in a scratch directory, one per id.
    struct Sessions {
        dir: tempfile::TempDir,
    }

    impl Sessions {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn source(&self, id: &str, title: Option<&str>, log: &Log) -> SessionSource {
            let path = self.dir.path().join(id).join("events.jsonl");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, log.text()).unwrap();
            SessionSource {
                id: id.to_owned(),
                title: title.map(str::to_owned),
                log: path,
            }
        }
    }

    /// A round on `model` at `ts`, answered with `input` and `output` tokens.
    fn round(
        log: Log,
        turn: &str,
        req: &str,
        model: &str,
        ts: &str,
        (input, output): (u64, u64),
    ) -> Log {
        let mut record = request_record(turn, req, 1, "openai", model);
        record["ts"] = json!(ts);
        log.push(record).reply(req, input, output)
    }

    fn all(sources: Vec<SessionSource>, since: Option<&str>) -> Query {
        Query {
            scope: Scope::All(sources),
            since: since.map(|day| Day::parse(day).unwrap()),
            cache_visible: true,
        }
    }

    fn rows(report: &Report) -> Vec<(&str, &str, u64, u64, u64, u64)> {
        report
            .rows
            .iter()
            .map(|row| {
                (
                    row.day.as_str(),
                    row.model.as_str(),
                    row.figures.turns,
                    row.figures.requests,
                    row.figures.input_tokens,
                    row.figures.output_tokens,
                )
            })
            .collect()
    }

    #[test]
    fn requests_are_grouped_by_day_and_model_and_listed_by_day_then_model() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-19T09:00:00.000Z",
            (100, 10),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "gpt-5-mini",
            "2026-12-18T09:00:00.000Z",
            (20, 2),
        );
        let log = round(
            log,
            "turn_1",
            "req_3",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (300, 30),
        );
        let log = round(
            log,
            "turn_1",
            "req_4",
            "gpt-5",
            "2026-12-18T11:00:00.000Z",
            (400, 40),
        );
        let query = all(vec![sessions.source("s1", None, &log)], None);

        let outcome = report(&query, &PriceTable::new());

        assert_eq!(
            rows(&outcome.report),
            [
                ("2026-12-18", "openai/gpt-5", 1, 2, 700, 70),
                ("2026-12-18", "openai/gpt-5-mini", 1, 1, 20, 2),
                ("2026-12-19", "openai/gpt-5", 1, 1, 100, 10),
            ]
        );
        assert_eq!(outcome.report.total.requests, 4);
        assert_eq!(outcome.report.total.input_tokens, 820);
        assert_eq!(outcome.report.total.output_tokens, 82);
        assert_eq!(outcome.report.sessions, 1);
        assert!(outcome.unreadable.is_empty());
    }

    #[test]
    fn a_turn_counts_once_in_each_row_it_sent_a_request_in_and_once_in_the_total() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T23:59:00.000Z",
            (1, 1),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "gpt-5",
            "2026-12-19T00:01:00.000Z",
            (1, 1),
        );
        let log = round(
            log,
            "turn_1",
            "req_3",
            "gpt-5-mini",
            "2026-12-19T00:02:00.000Z",
            (1, 1),
        );
        let log = log.turn("turn_2");
        let log = round(
            log,
            "turn_2",
            "req_4",
            "gpt-5",
            "2026-12-19T00:03:00.000Z",
            (1, 1),
        );
        let query = all(vec![sessions.source("s1", None, &log)], None);

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(
            rows(&report),
            [
                ("2026-12-18", "openai/gpt-5", 1, 1, 1, 1),
                ("2026-12-19", "openai/gpt-5", 2, 2, 2, 2),
                ("2026-12-19", "openai/gpt-5-mini", 1, 1, 1, 1),
            ],
            "the turn is in all three rows, and turn_2 only in the second"
        );
        assert_eq!(
            report.total.turns, 2,
            "two distinct turns, not the 4 the rows add to"
        );
        assert_eq!(report.total.requests, 4);
    }

    #[test]
    fn since_includes_its_own_day_from_utc_midnight_and_drops_what_came_before() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-17T23:59:59.999Z",
            (1, 1),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "gpt-5",
            "2026-12-18T00:00:00.000Z",
            (10, 1),
        );
        let log = round(
            log,
            "turn_1",
            "req_3",
            "gpt-5",
            "2026-12-19T12:00:00.000Z",
            (100, 1),
        );
        let query = all(vec![sessions.source("s1", None, &log)], Some("2026-12-18"));

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(
            rows(&report),
            [
                ("2026-12-18", "openai/gpt-5", 1, 1, 10, 1),
                ("2026-12-19", "openai/gpt-5", 1, 1, 100, 1),
            ]
        );
        assert_eq!(report.total.requests, 2);
        assert_eq!(report.total.turns, 1);
        assert_eq!(report.since, Some(Day::parse("2026-12-18").unwrap()));
    }

    #[test]
    fn a_since_after_everything_leaves_no_rows_and_a_zero_total() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (5, 5),
        );
        let query = all(vec![sessions.source("s1", None, &log)], Some("2027-01-01"));

        let report = report(&query, &PriceTable::new()).report;

        assert!(report.rows.is_empty());
        assert_eq!(
            (
                report.total.turns,
                report.total.requests,
                report.total.input_tokens
            ),
            (0, 0, 0)
        );
        assert_eq!(
            report.sessions, 1,
            "the session was read, it just has nothing in range"
        );
    }

    #[test]
    fn a_round_that_got_no_reply_is_a_request_with_no_tokens() {
        let sessions = Sessions::new();
        let log = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1);
        let query = all(vec![sessions.source("s1", None, &log)], None);

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(rows(&report), [("2026-12-18", "openai/gpt-5", 1, 1, 0, 0)]);
    }

    use servo_agent_sdk::{PriceCatalog, Pricing, Rates, Tier};

    /// `openai/gpt-5` at $1 per million tokens in and $10 per million out.
    fn priced() -> PriceTable {
        PriceTable::new().with_model("openai", "gpt-5", Pricing::per_mtok(1.0, 10.0).unwrap())
    }

    fn one_session(sessions: &Sessions, log: &Log) -> Query {
        all(vec![sessions.source("s1", None, log)], None)
    }

    /// A round like [`round`] whose reply also says how much of its input the
    /// provider's cache served and took in, for the providers that say.
    fn cached_round(
        log: Log,
        (turn, req): (&str, &str),
        ts: &str,
        (input, output): (u64, u64),
        (cached, written): (Option<u64>, Option<u64>),
    ) -> Log {
        let mut record = request_record(turn, req, 1, "openai", "gpt-5");
        record["ts"] = json!(ts);
        log.push(record)
            .reply_with_cache(req, input, output, cached, written)
    }

    const NOON: &str = "2026-12-18T12:00:00.000Z";

    #[test]
    fn cache_reads_and_writes_are_summed_per_row_and_the_hit_rate_is_cached_over_input() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(
            log,
            ("turn_1", "req_1"),
            NOON,
            (1_000, 10),
            (Some(600), Some(100)),
        );
        let log = cached_round(
            log,
            ("turn_1", "req_2"),
            NOON,
            (3_000, 10),
            (Some(1_800), Some(200)),
        );

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        let row = &report.rows[0].figures;
        assert_eq!(row.cached_tokens, Some(2_400));
        assert_eq!(row.cache_write_tokens, Some(300));
        assert_eq!(row.cache_hit_rate, Some(0.6), "2,400 of 4,000 input tokens");
        assert_eq!(report.total.cached_tokens, Some(2_400));
        assert_eq!(report.total.cache_hit_rate, Some(0.6));
    }

    /// A provider that never reports cache counts says nothing about its cache, so
    /// the report shows nothing and not a zero that claims it was never hit.
    #[test]
    fn a_row_where_no_request_reported_cache_counts_has_none_and_no_hit_rate() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(log, "turn_1", "req_1", "gpt-5", NOON, (1_000, 10));

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        for figures in [&report.rows[0].figures, &report.total] {
            assert_eq!(figures.cached_tokens, None);
            assert_eq!(figures.cache_write_tokens, None);
            assert_eq!(figures.cache_hit_rate, None);
        }
    }

    /// The rate is over the requests that said, so a request that did not report
    /// cannot drag it down: the figure is what the provider reported, not a guess
    /// about the rest.
    #[test]
    fn a_row_mixing_requests_that_reported_cache_counts_and_ones_that_did_not_uses_the_reporting_ones()
     {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(log, ("turn_1", "req_1"), NOON, (1_000, 10), (None, None));
        let log = cached_round(
            log,
            ("turn_1", "req_2"),
            NOON,
            (3_000, 10),
            (Some(1_800), None),
        );

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        let row = &report.rows[0].figures;
        assert_eq!(row.cached_tokens, Some(1_800));
        assert_eq!(row.cache_write_tokens, None, "no request reported writes");
        assert_eq!(
            row.cache_hit_rate,
            Some(0.6),
            "1,800 of the 3,000 that reported, not of all 4,000"
        );
    }

    /// A reply that reported `0` cached tokens did say, so the count is a zero; with
    /// no input there is nothing to take a share of.
    #[test]
    fn a_reporting_request_with_no_input_has_a_zero_count_and_no_hit_rate() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(log, ("turn_1", "req_1"), NOON, (0, 10), (Some(0), Some(0)));

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        let row = &report.rows[0].figures;
        assert_eq!(row.cached_tokens, Some(0));
        assert_eq!(row.cache_write_tokens, Some(0));
        assert_eq!(row.cache_hit_rate, None, "0 of 0 is not a rate");
    }

    /// A cache count past the input is a provider's bad number: the count is shown as
    /// reported but the rate is a share, which cannot pass all of the input.
    #[test]
    fn a_hit_rate_never_passes_one_whatever_a_provider_reports() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(
            log,
            ("turn_1", "req_1"),
            NOON,
            (1_000, 10),
            (Some(5_000), None),
        );

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        assert_eq!(report.total.cached_tokens, Some(5_000));
        assert_eq!(report.total.cache_hit_rate, Some(1.0));
    }

    #[test]
    fn cache_counts_at_the_top_of_their_range_saturate_and_keep_the_rate_a_share() {
        let sessions = Sessions::new();
        let mut log = Log::default().created().turn("turn_1");
        for req in ["req_1", "req_2"] {
            log = cached_round(
                log,
                ("turn_1", req),
                NOON,
                (u64::MAX, 0),
                (Some(u64::MAX), Some(u64::MAX)),
            );
        }

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        assert_eq!(report.total.cached_tokens, Some(u64::MAX));
        assert_eq!(report.total.cache_write_tokens, Some(u64::MAX));
        assert_eq!(report.total.cache_hit_rate, Some(1.0));
    }

    #[test]
    fn a_priced_row_costs_its_tokens_at_the_configured_rates() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (1_000_000, 100_000),
        );

        let report = report(&one_session(&sessions, &log), &priced()).report;

        // $1.00 for the million in and $1.00 for the hundred thousand out.
        assert_eq!(report.rows[0].figures.cost_usd, Some(2.0));
        assert_eq!(report.total.cost_usd, Some(2.0));
        assert_eq!(report.unpriced_requests, 0);
    }

    #[test]
    fn a_model_with_no_price_has_no_cost_and_the_total_counts_only_what_is_priced() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (1_000_000, 0),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "mystery",
            "2026-12-18T10:01:00.000Z",
            (9_000_000, 9_000_000),
        );
        let log = round(
            log,
            "turn_1",
            "req_3",
            "mystery",
            "2026-12-18T10:02:00.000Z",
            (1, 1),
        );

        let report = report(&one_session(&sessions, &log), &priced()).report;

        let costs: Vec<_> = report
            .rows
            .iter()
            .map(|row| (row.model.as_str(), row.figures.cost_usd))
            .collect();
        assert_eq!(
            costs,
            [("openai/gpt-5", Some(1.0)), ("openai/mystery", None)]
        );
        assert_eq!(report.total.cost_usd, Some(1.0), "the priced request only");
        assert_eq!(report.unpriced_requests, 2);
        assert_eq!(
            report.total.input_tokens, 10_000_001,
            "tokens are counted whether or not they can be priced"
        );
    }

    /// An endpoint that ignores `stream_options.include_usage` answers every request
    /// with zero tokens, so the table would show real requests with no tokens or cost
    /// and nothing to say why.
    #[test]
    fn a_reply_that_reported_no_tokens_is_counted_and_a_round_with_no_reply_is_not() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (0, 0),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "gpt-5",
            "2026-12-18T10:01:00.000Z",
            (0, 0),
        );
        // A request that was refused, failed or interrupted has no response at all.
        let log = log.push(request_record("turn_1", "req_3", 1, "openai", "gpt-5"));
        let log = round(
            log,
            "turn_1",
            "req_4",
            "gpt-5",
            "2026-12-18T10:03:00.000Z",
            (100, 10),
        );

        let report = report(&one_session(&sessions, &log), &priced()).report;

        assert_eq!(report.total.requests, 4);
        assert_eq!(report.no_usage_requests, 2);
    }

    #[test]
    fn a_reply_that_reported_only_input_or_only_output_did_record_usage() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (7, 0),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "gpt-5",
            "2026-12-18T10:01:00.000Z",
            (0, 7),
        );

        let report = report(&one_session(&sessions, &log), &priced()).report;

        assert_eq!(report.no_usage_requests, 0);
    }

    #[test]
    fn no_usage_requests_are_counted_across_sessions_and_only_since_the_day_asked() {
        let sessions = Sessions::new();
        let old = round(
            Log::default().created().turn("turn_1"),
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-01T10:00:00.000Z",
            (0, 0),
        );
        let recent = |req: &str| {
            round(
                Log::default().created().turn("turn_1"),
                "turn_1",
                req,
                "gpt-5",
                "2026-12-18T10:00:00.000Z",
                (0, 0),
            )
        };
        let query = all(
            vec![
                sessions.source("s1", None, &old),
                sessions.source("s2", None, &recent("req_2")),
                sessions.source("s3", None, &recent("req_3")),
            ],
            Some("2026-12-10"),
        );

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(
            report.no_usage_requests, 2,
            "the December 1st one is before"
        );
    }

    #[test]
    fn a_free_model_costs_zero_dollars_and_is_not_unpriced() {
        let sessions = Sessions::new();
        let free = PriceTable::new().with_provider("openai", Pricing::per_mtok(0.0, 0.0).unwrap());
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "qwen",
            "2026-12-18T10:00:00.000Z",
            (5_000_000, 5_000_000),
        );

        let report = report(&one_session(&sessions, &log), &free).report;

        assert_eq!(report.rows[0].figures.cost_usd, Some(0.0));
        assert_eq!(report.total.cost_usd, Some(0.0));
        assert_eq!(report.unpriced_requests, 0);
    }

    #[test]
    fn a_report_where_nothing_has_a_price_has_no_total_cost() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "mystery",
            "2026-12-18T10:00:00.000Z",
            (5, 5),
        );

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        assert_eq!(report.total.cost_usd, None, "$0.00 would claim it was free");
        assert_eq!(report.unpriced_requests, 1);
    }

    #[test]
    fn a_report_with_no_requests_costs_nothing_rather_than_nothing_priced() {
        let sessions = Sessions::new();
        let log = Log::default().created();

        let report = report(&one_session(&sessions, &log), &PriceTable::new()).report;

        assert_eq!(report.total.cost_usd, Some(0.0));
        assert_eq!(report.unpriced_requests, 0);
    }

    /// Adding the cost of each request as a float drifts: three requests of
    /// $0.10 make $0.30000000000000004, which would reach the JSON as it is.
    #[test]
    fn costs_are_summed_exactly_before_they_become_dollars() {
        let sessions = Sessions::new();
        let tenth = PriceTable::new().with_provider("openai", Pricing::per_mtok(0.1, 0.0).unwrap());
        let mut log = Log::default().created().turn("turn_1");
        for index in 0..3 {
            log = round(
                log,
                "turn_1",
                &format!("req_{index}"),
                "gpt-5",
                "2026-12-18T10:00:00.000Z",
                (1_000_000, 0),
            );
        }

        let report = report(&one_session(&sessions, &log), &tenth).report;

        assert_eq!(report.total.cost_usd, Some(0.3));
        assert_eq!(report.rows[0].figures.cost_usd, Some(0.3));
    }

    #[test]
    fn a_model_price_beats_its_providers_and_a_provider_price_covers_the_rest() {
        let sessions = Sessions::new();
        let prices = PriceTable::new()
            .with_provider("openai", Pricing::per_mtok(1.0, 0.0).unwrap())
            .with_model("openai", "gpt-5", Pricing::per_mtok(5.0, 0.0).unwrap());
        let log = Log::default().created().turn("turn_1");
        let log = round(
            log,
            "turn_1",
            "req_1",
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (1_000_000, 0),
        );
        let log = round(
            log,
            "turn_1",
            "req_2",
            "gpt-5-mini",
            "2026-12-18T10:01:00.000Z",
            (1_000_000, 0),
        );

        let report = report(&one_session(&sessions, &log), &prices).report;

        assert_eq!(report.rows[0].figures.cost_usd, Some(5.0));
        assert_eq!(report.rows[1].figures.cost_usd, Some(1.0));
    }

    /// A catalog that prices `openai/gpt-5` and nothing else.
    fn catalog_of(price: Pricing) -> PriceTable {
        PriceTable::new().with_catalog(PriceCatalog::new(BTreeMap::from([(
            "openai".to_owned(),
            BTreeMap::from([("gpt-5".to_owned(), Some(price))]),
        )])))
    }

    /// One `openai/gpt-5` round answered with `usage`, the way `report` reads it.
    fn one_round(sessions: &Sessions, input: u64, output: u64, cache: (u64, u64)) -> Query {
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(
            log,
            ("turn_1", "req_1"),
            NOON,
            (input, output),
            (Some(cache.0), Some(cache.1)),
        );
        one_session(sessions, &log)
    }

    #[test]
    fn a_cached_and_a_written_part_of_the_input_cost_their_own_rates_in_the_report() {
        let sessions = Sessions::new();
        let prices = PriceTable::new().with_model(
            "openai",
            "gpt-5",
            Pricing::new(Rates::per_mtok(1.0, 10.0, Some(0.1), Some(1.25)).unwrap()),
        );

        let report = report(
            &one_round(&sessions, 1_000_000, 0, (600_000, 100_000)),
            &prices,
        )
        .report;

        // 0.3M fresh at $1, 0.6M cached at $0.10, 0.1M written at $1.25.
        assert_eq!(report.total.cost_usd, Some(0.485));
        assert_eq!(report.rows[0].figures.cost_usd, Some(0.485));
    }

    /// The same tokens at a price with no cache rates cost the input rate for all
    /// of it: what a report said before cache rates existed.
    #[test]
    fn with_no_cache_rates_stated_the_cached_part_costs_the_input_rate_as_before() {
        let sessions = Sessions::new();

        let report = report(
            &one_round(&sessions, 1_000_000, 0, (600_000, 100_000)),
            &priced(),
        )
        .report;

        assert_eq!(report.total.cost_usd, Some(1.0));
    }

    /// `query` as an agent's bash call asks for it: what the cache served is not
    /// reported, so nothing the model reads can depend on whether a request hit.
    fn hidden(query: Query) -> Query {
        Query {
            cache_visible: false,
            ..query
        }
    }

    /// `openai/gpt-5` at $1 per million in, $10 out, $0.10 for a cache read and
    /// $1.25 for a cache write.
    fn priced_with_cache_rates() -> PriceTable {
        PriceTable::new().with_model(
            "openai",
            "gpt-5",
            Pricing::new(Rates::per_mtok(1.0, 10.0, Some(0.1), Some(1.25)).unwrap()),
        )
    }

    #[test]
    fn with_the_cache_hidden_a_request_that_reported_cache_tokens_costs_the_input_rate_for_all_of_its_input()
     {
        let sessions = Sessions::new();
        let query = one_round(&sessions, 1_000_000, 0, (600_000, 100_000));

        let shown = report(&query, &priced_with_cache_rates()).report;
        let withheld = report(&hidden(query.clone()), &priced_with_cache_rates()).report;
        let no_cache_price = report(&hidden(query), &priced()).report;

        // 0.3M fresh at $1, 0.6M read at $0.10, 0.1M written at $1.25.
        assert_eq!(shown.total.cost_usd, Some(0.485));
        assert_eq!(
            withheld.total.cost_usd,
            Some(1.0),
            "all 1M at the input rate"
        );
        assert_eq!(withheld.rows[0].figures.cost_usd, Some(1.0));
        assert_eq!(
            withheld.total.cost_usd, no_cache_price.total.cost_usd,
            "the no-cache cost, as if the provider had reported nothing"
        );
    }

    #[test]
    fn with_the_cache_hidden_reads_writes_and_the_hit_rate_are_none_in_every_row_and_the_total() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(
            log,
            ("turn_1", "req_1"),
            "2026-12-18T10:00:00.000Z",
            (1_000, 10),
            (Some(600), Some(100)),
        );
        let log = cached_round(
            log,
            ("turn_1", "req_2"),
            "2026-12-19T10:00:00.000Z",
            (3_000, 10),
            (Some(1_800), Some(200)),
        );

        let report = report(&hidden(one_session(&sessions, &log)), &PriceTable::new()).report;

        assert_eq!(report.rows.len(), 2);
        for figures in [
            &report.rows[0].figures,
            &report.rows[1].figures,
            &report.total,
        ] {
            assert_eq!(figures.cached_tokens, None);
            assert_eq!(figures.cache_write_tokens, None);
            assert_eq!(figures.cache_hit_rate, None);
        }
        assert_eq!(
            report.total.input_tokens, 4_000,
            "what was sent is still counted"
        );
        assert_eq!(report.total.output_tokens, 20);
    }

    /// The guarantee behind the flag: two runs that differ only in what the cache
    /// served produce the same report, so a hit cannot move anything the model reads.
    #[test]
    fn with_the_cache_hidden_the_report_is_the_same_whatever_the_cache_served() {
        // Two stores: one scratch directory holds one log per session id.
        let (hit_sessions, miss_sessions) = (Sessions::new(), Sessions::new());
        let prices = priced_with_cache_rates();
        let hit = one_round(&hit_sessions, 1_000_000, 10_000, (900_000, 50_000));
        let miss = one_round(&miss_sessions, 1_000_000, 10_000, (0, 0));

        assert_ne!(
            report(&hit, &prices).report,
            report(&miss, &prices).report,
            "a person sees the difference"
        );
        assert_eq!(
            report(&hidden(hit), &prices).report,
            report(&hidden(miss), &prices).report,
            "an agent does not"
        );
    }

    #[test]
    fn with_the_cache_hidden_requests_that_reported_and_requests_that_did_not_are_priced_alike() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(
            log,
            ("turn_1", "req_1"),
            NOON,
            (1_000_000, 0),
            (Some(600_000), Some(100_000)),
        );
        let log = cached_round(log, ("turn_1", "req_2"), NOON, (1_000_000, 0), (None, None));
        let log = cached_round(
            log,
            ("turn_1", "req_3"),
            NOON,
            (1_000_000, 0),
            (Some(0), Some(0)),
        );
        let query = one_session(&sessions, &log);

        let shown = report(&query, &priced_with_cache_rates()).report;
        let withheld = report(&hidden(query), &priced_with_cache_rates()).report;

        assert_eq!(shown.total.cost_usd, Some(2.485), "0.485 + 1.0 + 1.0");
        assert_eq!(withheld.total.cost_usd, Some(3.0), "3M at the input rate");
        assert_eq!(withheld.total.requests, 3);
        assert_eq!(withheld.total.cached_tokens, None, "not a reported zero");
        assert_eq!(withheld.total.cache_write_tokens, None);
        assert_eq!(withheld.total.cache_hit_rate, None);
    }

    /// Counts past the input and at the top of the range are a provider's bad
    /// numbers; hiding them must not leave a path where they still reach the cost.
    #[test]
    fn with_the_cache_hidden_counts_past_the_input_or_at_the_top_of_the_range_cannot_reach_the_cost()
     {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = cached_round(
            log,
            ("turn_1", "req_1"),
            NOON,
            (1_000_000, 0),
            (Some(5_000_000), Some(u64::MAX)),
        );
        let log = cached_round(
            log,
            ("turn_1", "req_2"),
            NOON,
            (1_000_000, 0),
            (Some(u64::MAX), Some(u64::MAX)),
        );
        let query = one_session(&sessions, &log);

        let withheld = report(&hidden(query), &priced_with_cache_rates()).report;

        assert_eq!(withheld.total.cost_usd, Some(2.0), "2M at the input rate");
        assert_eq!(withheld.total.cached_tokens, None);
        assert_eq!(withheld.total.cache_hit_rate, None);
    }

    /// A round that got no reply has no usage to strip: it still counts as a
    /// request and does not fail the report.
    #[test]
    fn with_the_cache_hidden_a_round_with_no_reply_is_still_one_request() {
        let sessions = Sessions::new();
        let log = Log::default().created().turn("turn_1");
        let log = log.push(request_record("turn_1", "req_1", 1, "openai", "gpt-5"));
        let log = cached_round(
            log,
            ("turn_1", "req_2"),
            NOON,
            (1_000_000, 0),
            (Some(600_000), None),
        );

        let report = report(&hidden(one_session(&sessions, &log)), &priced()).report;

        assert_eq!(report.total.requests, 2);
        assert_eq!(report.total.cost_usd, Some(1.0));
        assert_eq!(report.total.cached_tokens, None);
    }

    #[test]
    fn with_the_cache_hidden_the_text_shows_a_dash_and_the_json_null_for_the_same_three_figures() {
        let sessions = Sessions::new();
        let query = hidden(one_round(&sessions, 1_000_000, 0, (600_000, 100_000)));

        let report = report(&query, &priced_with_cache_rates()).report;

        let text = report.render_text(draw);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines[2], "2026-12-18 | openai/gpt-5 | 1 | 1 | 1,000,000 | 0 | - | - | - | $1.00",
            "{text}"
        );
        assert_eq!(
            lines[3], "TOTAL |  | 1 | 1 | 1,000,000 | 0 | - | - | - | $1.00",
            "{text}"
        );
        let json = report.to_json();
        for figures in [&json["rows"][0], &json["total"]] {
            assert_eq!(figures["cached_tokens"], Value::Null);
            assert_eq!(figures["cache_write_tokens"], Value::Null);
            assert_eq!(figures["cache_hit_rate"], Value::Null);
            assert_eq!(figures["cost_usd"], 1.0);
        }
        assert_eq!(json["schema_version"], 1, "the shape is the same");
    }

    #[test]
    fn a_model_only_the_catalog_prices_is_costed_and_not_counted_as_unpriced() {
        let sessions = Sessions::new();
        let catalog = catalog_of(Pricing::per_mtok(1.0, 10.0).unwrap());
        let log = round(
            Log::default().created().turn("turn_1"),
            "turn_1",
            "req_1",
            "gpt-5",
            NOON,
            (1_000_000, 100_000),
        );

        let report = report(&one_session(&sessions, &log), &catalog).report;

        assert_eq!(report.total.cost_usd, Some(2.0));
        assert_eq!(report.unpriced_requests, 0);
    }

    #[test]
    fn a_model_in_neither_the_config_nor_the_catalog_is_unpriced_beside_one_the_catalog_knows() {
        let sessions = Sessions::new();
        let catalog = catalog_of(Pricing::per_mtok(1.0, 10.0).unwrap());
        let log = round(
            Log::default().created().turn("turn_1"),
            "turn_1",
            "req_1",
            "gpt-5",
            NOON,
            (1_000_000, 0),
        );
        let log = round(log, "turn_1", "req_2", "mystery", NOON, (1_000_000, 0));

        let report = report(&one_session(&sessions, &log), &catalog).report;

        assert_eq!(report.total.cost_usd, Some(1.0), "the catalog's model only");
        assert_eq!(report.unpriced_requests, 1);
        assert_eq!(report.rows[1].figures.cost_usd, None);
    }

    /// A price the config states, even a free one, is the whole price: nothing of the
    /// catalog's output rate, cache rates, or tiers is kept.
    #[test]
    fn a_price_the_config_states_replaces_the_catalogs_in_the_report() {
        let sessions = Sessions::new();
        let catalog = catalog_of(Pricing::per_mtok(1.0, 10.0).unwrap()).with_model(
            "openai",
            "gpt-5",
            Pricing::per_mtok(0.0, 0.0).unwrap(),
        );

        let report = report(&one_round(&sessions, 1_000_000, 100_000, (0, 0)), &catalog).report;

        assert_eq!(report.total.cost_usd, Some(0.0), "free, not the catalog's");
        assert_eq!(report.unpriced_requests, 0);
    }

    #[test]
    fn a_request_past_a_catalog_tier_is_costed_at_the_tier_and_one_at_the_threshold_is_not() {
        let sessions = Sessions::new();
        let tiered = Pricing::per_mtok(1.0, 10.0).unwrap().with_tiers([Tier {
            over_input_tokens: 200_000,
            rates: Rates::per_mtok(2.0, 15.0, None, None).unwrap(),
        }]);
        let at = round(
            Log::default().created().turn("turn_1"),
            "turn_1",
            "req_1",
            "gpt-5",
            NOON,
            (200_000, 10_000),
        );
        let past = round(
            Log::default().created().turn("turn_1"),
            "turn_1",
            "req_1",
            "gpt-5",
            NOON,
            (200_001, 10_000),
        );

        let costs: Vec<_> = [at, past]
            .iter()
            .map(|log| {
                report(&one_session(&sessions, log), &catalog_of(tiered.clone()))
                    .report
                    .total
                    .cost_usd
            })
            .collect();

        // $0.20 + $0.10, then $0.400002 + $0.15.
        assert_eq!(costs, [Some(0.3), Some(0.550_002)]);
    }

    use crate::ledger::fixtures::fork_through;

    fn simple(turn: &str, req: &str, input: u64) -> Log {
        round(
            Log::default().created().turn(turn),
            turn,
            req,
            "gpt-5",
            "2026-12-18T10:00:00.000Z",
            (input, 1),
        )
    }

    #[test]
    fn every_session_given_is_summed_and_a_turn_id_in_two_sessions_is_two_turns() {
        let sessions = Sessions::new();
        // Both sessions call their turn `turn_1`: ids are only unique within one.
        let query = all(
            vec![
                sessions.source("s1", None, &simple("turn_1", "req_1", 10)),
                sessions.source("s2", None, &simple("turn_1", "req_2", 20)),
            ],
            None,
        );

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(rows(&report), [("2026-12-18", "openai/gpt-5", 2, 2, 30, 2)]);
        assert_eq!(report.total.turns, 2);
        assert_eq!(report.sessions, 2);
        assert_eq!(report.heading, Heading::All);
    }

    #[test]
    fn a_forks_copied_prefix_is_not_counted_twice_across_the_source_and_the_fork() {
        let sessions = Sessions::new();
        let source = Log::default()
            .created()
            .turn("turn_1")
            .request("turn_1", "req_1", 1)
            .reply("req_1", 900, 100)
            .finished("turn_1");
        let fork = fork_through(&source, 5)
            .turn("turn_2")
            .request("turn_2", "req_2", 1)
            .reply("req_2", 40, 4)
            .finished("turn_2");
        let query = all(
            vec![
                sessions.source("source", None, &source),
                sessions.source("fork", None, &fork),
            ],
            None,
        );

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(
            report.total.requests, 2,
            "the source's one and the fork's one"
        );
        assert_eq!(report.total.input_tokens, 940);
    }

    #[test]
    fn a_log_that_cannot_be_read_is_named_and_left_out_and_the_rest_still_report() {
        let sessions = Sessions::new();
        let good = sessions.source("good", None, &simple("turn_1", "req_1", 10));
        let mut corrupt_text = simple("turn_1", "req_9", 99).text();
        corrupt_text.push_str("{not json}\n");
        corrupt_text.push_str(&simple("turn_1", "req_8", 99).text());
        let corrupt = SessionSource {
            id: "corrupt".to_owned(),
            title: None,
            log: sessions.dir.path().join("corrupt.jsonl"),
        };
        std::fs::write(&corrupt.log, corrupt_text).unwrap();
        let missing = SessionSource {
            id: "missing".to_owned(),
            title: None,
            log: sessions.dir.path().join("nowhere.jsonl"),
        };

        let outcome = report(&all(vec![corrupt, good, missing], None), &PriceTable::new());

        assert_eq!(outcome.report.sessions, 1);
        assert_eq!(outcome.report.total.input_tokens, 10);
        let named: Vec<_> = outcome
            .unreadable
            .iter()
            .map(|skipped| skipped.id.as_str())
            .collect();
        assert_eq!(named, ["corrupt", "missing"]);
        assert!(
            outcome.unreadable[0].reason.starts_with("line "),
            "{}",
            outcome.unreadable[0].reason
        );
    }

    #[test]
    fn a_session_the_report_could_not_read_is_named_in_the_report_itself() {
        let sessions = Sessions::new();
        let good = sessions.source("good", None, &simple("turn_1", "req_1", 10));
        let missing = SessionSource {
            id: "missing".to_owned(),
            title: None,
            log: sessions.dir.path().join("nowhere.jsonl"),
        };

        let report = report(&all(vec![missing, good], None), &PriceTable::new()).report;

        assert_eq!(report.sessions, 1, "the count stays the readable ones");
        let ids: Vec<_> = report.skipped.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["missing"]);
    }

    #[test]
    fn sessions_the_caller_could_not_list_are_added_and_all_are_kept_in_id_order() {
        let mut report = simple_report();
        report.skipped = vec![Unreadable {
            id: "zzz".to_owned(),
            reason: "line 3: bad".to_owned(),
        }];

        let report = report.with_skipped([
            Unreadable {
                id: "aaa".to_owned(),
                reason: "no session.created".to_owned(),
            },
            Unreadable {
                id: "mmm".to_owned(),
                reason: "torn".to_owned(),
            },
        ]);

        let ids: Vec<_> = report.skipped.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["aaa", "mmm", "zzz"]);
        assert_eq!(report.sessions, 3, "what was read is not changed");
    }

    /// The store does not follow a link for a log, so a report that did would count
    /// the session the link points at twice. The linked session is named as one the
    /// report left out, and the real one is counted once.
    #[cfg(unix)]
    #[test]
    fn a_log_that_is_a_link_to_another_sessions_log_is_left_out_and_not_counted_twice() {
        let sessions = Sessions::new();
        let real = sessions.source("real", None, &simple("turn_1", "req_1", 10));
        let linked = SessionSource {
            id: "linked".to_owned(),
            title: None,
            log: sessions.dir.path().join("linked-events.jsonl"),
        };
        std::os::unix::fs::symlink(&real.log, &linked.log).unwrap();

        let outcome = report(&all(vec![real, linked], None), &PriceTable::new());

        assert_eq!(outcome.report.sessions, 1);
        assert_eq!(outcome.report.total.input_tokens, 10, "once, not twice");
        let skipped: Vec<_> = outcome
            .report
            .skipped
            .iter()
            .map(|s| (s.id.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(
            skipped,
            [(
                "linked",
                "the log is a symbolic link, which is not followed"
            )]
        );
    }

    #[test]
    fn a_complete_last_line_that_does_not_parse_leaves_the_session_out_with_its_line() {
        let sessions = Sessions::new();
        let mut text = simple("turn_1", "req_1", 10).text();
        text.push_str("{not json}\n");
        let source = SessionSource {
            id: "corrupt".to_owned(),
            title: None,
            log: sessions.dir.path().join("corrupt.jsonl"),
        };
        std::fs::write(&source.log, text).unwrap();

        let outcome = report(&all(vec![source], None), &PriceTable::new());

        assert_eq!(outcome.report.sessions, 0);
        assert_eq!(outcome.unreadable.len(), 1);
        assert!(
            outcome.unreadable[0].reason.starts_with("line "),
            "{}",
            outcome.unreadable[0].reason
        );
    }

    #[test]
    fn a_log_whose_last_line_was_torn_by_a_crash_still_reports_what_precedes_it() {
        let sessions = Sessions::new();
        let source = sessions.source("torn", None, &simple("turn_1", "req_1", 10));
        let mut text = std::fs::read_to_string(&source.log).unwrap();
        text.push_str("{\"type\":\"model.requ");
        std::fs::write(&source.log, text).unwrap();

        let outcome = report(&all(vec![source], None), &PriceTable::new());

        assert!(outcome.unreadable.is_empty());
        assert_eq!(outcome.report.total.requests, 1);
    }

    #[test]
    fn one_session_scope_names_the_session_and_reports_only_its_log() {
        let sessions = Sessions::new();
        let query = Query {
            scope: Scope::Session(sessions.source(
                "s1",
                Some("fix the build"),
                &simple("turn_1", "req_1", 10),
            )),
            since: None,
            cache_visible: true,
        };

        let report = report(&query, &PriceTable::new()).report;

        assert_eq!(
            report.heading,
            Heading::Session {
                id: "s1".to_owned(),
                title: Some("fix the build".to_owned())
            }
        );
        assert_eq!(report.sessions, 1);
        assert_eq!(report.total.requests, 1);
    }

    #[test]
    fn one_session_scope_whose_log_cannot_be_read_is_reported_unreadable_and_empty() {
        let query = Query {
            scope: Scope::Session(SessionSource {
                id: "gone".to_owned(),
                title: None,
                log: PathBuf::from("/nowhere/events.jsonl"),
            }),
            since: None,
            cache_visible: true,
        };

        let outcome = report(&query, &PriceTable::new());

        assert_eq!(outcome.report.sessions, 0);
        assert_eq!(outcome.unreadable.len(), 1);
        assert_eq!(outcome.unreadable[0].id, "gone");
    }

    #[test]
    fn no_sessions_is_an_empty_report() {
        let outcome = report(&all(Vec::new(), None), &PriceTable::new());

        assert_eq!(outcome.report.sessions, 0);
        assert!(outcome.report.rows.is_empty());
        assert!(outcome.unreadable.is_empty());
    }

    /// The caller's table drawing, stood in for by one line per row.
    fn draw(headers: Vec<String>, rows: Vec<Vec<String>>) -> String {
        std::iter::once(headers)
            .chain(rows)
            .map(|row| format!("{}\n", row.join(" | ")))
            .collect()
    }

    fn figures(turns: u64, requests: u64, input: u64, output: u64, cost: Option<f64>) -> Figures {
        Figures {
            turns,
            requests,
            input_tokens: input,
            output_tokens: output,
            cached_tokens: None,
            cache_write_tokens: None,
            cache_hit_rate: None,
            cost_usd: cost,
        }
    }

    fn row(day: &str, model: &str, figures: Figures) -> Row {
        Row {
            day: day.to_owned(),
            model: model.to_owned(),
            figures,
        }
    }

    /// A report over one day and one model, which the tests then reshape.
    fn simple_report() -> Report {
        Report {
            heading: Heading::All,
            since: None,
            sessions: 3,
            rows: vec![row(
                "2026-12-18",
                "openai/gpt-5",
                figures(2, 5, 1_234_567, 89, Some(0.0123)),
            )],
            total: figures(2, 5, 1_234_567, 89, Some(0.0123)),
            unpriced_requests: 0,
            no_usage_requests: 0,
            skipped: Vec::new(),
        }
    }

    #[test]
    fn the_first_line_names_the_scope_and_the_table_follows_with_its_total() {
        let text = simple_report().render_text(draw);

        assert_eq!(
            text,
            "Usage across all 3 sessions\n\
             DAY (UTC) | MODEL | TURNS | REQUESTS | INPUT | OUTPUT | CACHE READ | CACHE WRITE | \
             HIT RATE | COST\n\
             2026-12-18 | openai/gpt-5 | 2 | 5 | 1,234,567 | 89 | - | - | - | $0.0123\n\
             TOTAL |  | 2 | 5 | 1,234,567 | 89 | - | - | - | $0.0123\n"
        );
    }

    #[test]
    fn a_session_scope_names_the_session_and_its_title() {
        let mut report = simple_report();
        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: Some("fix the build".to_owned()),
        };
        assert_eq!(
            report.render_text(draw).lines().next(),
            Some("Usage for session 01ABC \"fix the build\"")
        );

        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: None,
        };
        assert_eq!(
            report.render_text(draw).lines().next(),
            Some("Usage for session 01ABC"),
            "an untitled session has no quotes to show"
        );
    }

    #[test]
    fn a_since_date_is_part_of_the_scope_line_in_both_forms() {
        let mut report = simple_report();
        report.since = Day::parse("2026-12-01");
        assert_eq!(
            report.render_text(draw).lines().next(),
            Some("Usage across all 3 sessions since 2026-12-01")
        );

        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: Some("t".to_owned()),
        };
        assert_eq!(
            report.render_text(draw).lines().next(),
            Some("Usage for session 01ABC \"t\", since 2026-12-01")
        );
    }

    #[test]
    fn one_session_is_not_a_plural() {
        let mut report = simple_report();
        report.sessions = 1;
        assert_eq!(
            report.render_text(draw).lines().next(),
            Some("Usage across all 1 session")
        );
    }

    #[test]
    fn a_title_cannot_move_the_cursor_or_end_the_line() {
        let mut report = simple_report();
        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: Some("a\u{1b}[2Jb\nUsage across all 0 sessions".to_owned()),
        };

        let text = report.render_text(draw);

        assert_eq!(
            text.lines().next(),
            Some("Usage for session 01ABC \"a\\u{1b}[2Jb\\u{a}Usage across all 0 sessions\"")
        );
    }

    #[test]
    fn with_nothing_to_show_it_says_so_and_draws_no_table() {
        let mut report = simple_report();
        report.rows.clear();
        report.total = figures(0, 0, 0, 0, Some(0.0));

        let text = report.render_text(|_, _| panic!("there is no table to draw"));

        assert_eq!(text, "Usage across all 3 sessions\nNo usage recorded.\n");
    }

    #[test]
    fn no_sessions_at_all_is_the_same_answer() {
        let mut report = simple_report();
        report.sessions = 0;
        report.rows.clear();
        report.total = figures(0, 0, 0, 0, Some(0.0));

        assert_eq!(
            report.render_text(draw),
            "Usage across all 0 sessions\nNo usage recorded.\n"
        );
    }

    #[test]
    fn a_cost_under_a_dollar_shows_four_places_and_from_a_dollar_up_two() {
        for (usd, shown) in [
            (0.0123, "$0.0123"),
            (0.0, "$0.0000"),
            (0.00004, "$0.0000"),
            (0.5, "$0.5000"),
            (0.9999, "$0.9999"),
            (1.0, "$1.00"),
            (12.345_6, "$12.35"),
            (1234.5, "$1,234.50"),
            (1_234_567.0, "$1,234,567.00"),
        ] {
            assert_eq!(cost_cell(Some(usd)), shown, "{usd}");
        }
    }

    #[test]
    fn a_row_with_no_price_shows_a_dash_not_zero() {
        assert_eq!(cost_cell(None), "-");

        let mut report = simple_report();
        report.rows[0].figures.cost_usd = None;
        report.total.cost_usd = None;
        let text = report.render_text(draw);
        assert!(
            text.contains("| 89 | - | - | - | -\n"),
            "the row and the total both say `-`: {text}"
        );
    }

    #[test]
    fn a_free_model_shows_a_zero_cost_and_not_a_dash() {
        let mut report = simple_report();
        report.rows[0].figures.cost_usd = Some(0.0);
        report.total.cost_usd = Some(0.0);
        assert!(
            report
                .render_text(draw)
                .contains("| 89 | - | - | - | $0.0000\n")
        );
    }

    #[test]
    fn the_cache_columns_sit_between_output_and_cost_and_show_counts_and_the_hit_rate() {
        let mut report = simple_report();
        let reported = with_cache(
            report.total.clone(),
            Some(900_000),
            Some(40_000),
            Some(0.729),
        );
        report.rows[0].figures = reported.clone();
        report.total = reported;

        let text = report.render_text(draw);

        assert!(
            text.contains("| 89 | 900,000 | 40,000 | 72.9% | $0.0123\n"),
            "{text}"
        );
        assert_eq!(text.matches("900,000").count(), 2, "the row and the total");
    }

    /// A column is a dash for the figure no request reported, apart from the others:
    /// reads without writes, or counts with no input to take a share of.
    #[test]
    fn a_cache_column_nothing_reported_is_a_dash_whatever_the_others_say() {
        let mut report = simple_report();
        report.rows[0].figures = with_cache(report.total.clone(), Some(0), None, None);

        let text = report.render_text(draw);

        assert!(text.contains("| 89 | 0 | - | - | $0.0123\n"), "{text}");
    }

    #[test]
    fn a_hit_rate_shows_as_a_percentage_to_a_tenth() {
        for (rate, shown) in [
            (0.0, "0.0%"),
            (0.6, "60.0%"),
            (0.729, "72.9%"),
            (0.999_4, "99.9%"),
            (1.0, "100.0%"),
        ] {
            assert_eq!(hit_rate_cell(Some(rate)), shown, "{rate}");
        }
        assert_eq!(hit_rate_cell(None), "-");
    }

    #[test]
    fn rows_that_do_not_add_up_to_the_total_turns_are_explained_in_one_line() {
        let mut report = simple_report();
        report.rows = vec![
            row("2026-12-18", "openai/gpt-5", figures(1, 1, 1, 1, Some(0.0))),
            row("2026-12-19", "openai/gpt-5", figures(1, 1, 1, 1, Some(0.0))),
        ];
        report.total = figures(1, 2, 2, 2, Some(0.0));

        let text = report.render_text(draw);

        assert!(
            text.ends_with(
                "\nA turn that sent requests on more than one day or model is counted in each \
                 row, so TURNS adds up to more than the total.\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn there_is_no_turn_footnote_when_the_rows_add_up() {
        let text = simple_report().render_text(draw);
        assert!(!text.contains("counted in each row"), "{text}");
        assert!(text.ends_with("$0.0123\n"), "no trailing notes: {text}");
    }

    #[test]
    fn requests_on_unpriced_models_are_counted_in_a_line_below_the_table() {
        let mut report = simple_report();
        report.unpriced_requests = 7;
        assert!(report.render_text(draw).ends_with(
            "\n7 requests used models with no known price; their cost is not counted\n"
        ));

        report.unpriced_requests = 1;
        assert!(
            report.render_text(draw).ends_with(
                "\n1 request used a model with no known price; its cost is not counted\n"
            )
        );
    }

    #[test]
    fn requests_that_recorded_no_usage_are_counted_in_a_line_below_the_table() {
        let mut report = simple_report();
        report.no_usage_requests = 3;
        assert!(report.render_text(draw).ends_with(
            "\n3 requests recorded no token usage, so their tokens and cost are not counted\n"
        ));

        report.no_usage_requests = 1;
        assert!(report.render_text(draw).ends_with(
            "\n1 request recorded no token usage, so its tokens and cost are not counted\n"
        ));

        report.no_usage_requests = 0;
        assert!(!report.render_text(draw).contains("no token usage"));
    }

    #[test]
    fn the_no_usage_line_follows_the_unpriced_line() {
        let mut report = simple_report();
        report.unpriced_requests = 2;
        report.no_usage_requests = 2;

        let text = report.render_text(draw);

        let notes = text.split("\n\n").nth(1).expect("notes after a blank line");
        let lines: Vec<_> = notes.lines().collect();
        assert_eq!(lines.len(), 2, "{notes}");
        assert!(lines[0].starts_with("2 requests used models"), "{notes}");
        assert!(
            lines[1].starts_with("2 requests recorded no token usage"),
            "{notes}"
        );
    }

    #[test]
    fn the_json_always_carries_the_no_usage_count_as_a_number() {
        let mut report = simple_report();
        assert_eq!(report.to_json()["no_usage_requests"], 0);

        report.no_usage_requests = 4;
        assert_eq!(report.to_json()["no_usage_requests"], 4);
    }

    fn skipped(id: &str, reason: &str) -> Unreadable {
        Unreadable {
            id: id.to_owned(),
            reason: reason.to_owned(),
        }
    }

    /// A table that is short a session is wrong in a way it cannot show, so the
    /// text says how many were left out and which.
    #[test]
    fn sessions_that_could_not_be_read_are_counted_and_named_below_the_table() {
        let mut report = simple_report();
        report.skipped = vec![skipped("01AAA", "torn"), skipped("01BBB", "bad")];
        assert!(
            report
                .render_text(draw)
                .ends_with("\n2 sessions could not be read and are not counted: 01AAA, 01BBB\n")
        );

        report.skipped = vec![skipped("01AAA", "torn")];
        assert!(
            report
                .render_text(draw)
                .ends_with("\n1 session could not be read and is not counted: 01AAA\n")
        );
    }

    #[test]
    fn an_empty_report_that_skipped_sessions_still_says_so() {
        let mut report = simple_report();
        report.rows.clear();
        report.total = figures(0, 0, 0, 0, Some(0.0));
        report.skipped = vec![skipped("01AAA", "torn")];

        assert_eq!(
            report.render_text(draw),
            "Usage across all 3 sessions\nNo usage recorded.\n\n\
             1 session could not be read and is not counted: 01AAA\n"
        );
    }

    #[test]
    fn a_skipped_session_id_is_spelled_out_so_it_cannot_move_the_cursor() {
        let mut report = simple_report();
        report.skipped = vec![skipped("01\u{1b}[2J", "bad")];

        let text = report.render_text(draw);

        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(text.contains("01\\u{1b}[2J"), "{text}");
    }

    #[test]
    fn the_json_lists_skipped_sessions_with_why_and_is_an_empty_array_when_none() {
        let mut report = simple_report();
        assert_eq!(report.to_json()["skipped_sessions"], json!([]));

        report.skipped = vec![skipped("01AAA", "line 3: bad")];
        assert_eq!(
            report.to_json()["skipped_sessions"],
            json!([{"id": "01AAA", "reason": "line 3: bad"}])
        );
    }

    #[test]
    fn both_notes_come_after_a_blank_line_turns_first() {
        let mut report = simple_report();
        report.rows = vec![
            row("2026-12-18", "openai/gpt-5", figures(1, 1, 1, 1, None)),
            row("2026-12-19", "openai/gpt-5", figures(1, 1, 1, 1, None)),
        ];
        report.total = figures(1, 2, 2, 2, None);
        report.unpriced_requests = 2;

        let text = report.render_text(draw);

        let notes = text
            .split("\n\n")
            .nth(1)
            .expect("a blank line before the notes");
        let lines: Vec<_> = notes.lines().collect();
        assert_eq!(lines.len(), 2, "{notes}");
        assert!(lines[0].starts_with("A turn that sent requests"), "{notes}");
        assert!(lines[1].starts_with("2 requests used models"), "{notes}");
    }

    fn keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn the_json_is_one_object_with_exactly_the_documented_keys() {
        let json = simple_report().to_json();

        assert_eq!(
            keys(&json),
            [
                "no_usage_requests",
                "rows",
                "schema_version",
                "scope",
                "skipped_sessions",
                "total",
                "unpriced_requests"
            ]
        );
        assert_eq!(json["schema_version"], 1);
        assert_eq!(
            keys(&json["scope"]),
            ["kind", "session", "sessions", "since"]
        );
        assert_eq!(
            keys(&json["rows"][0]),
            [
                "cache_hit_rate",
                "cache_write_tokens",
                "cached_tokens",
                "cost_usd",
                "day",
                "input_tokens",
                "model",
                "output_tokens",
                "requests",
                "turns"
            ]
        );
        assert_eq!(
            keys(&json["total"]),
            [
                "cache_hit_rate",
                "cache_write_tokens",
                "cached_tokens",
                "cost_usd",
                "input_tokens",
                "output_tokens",
                "requests",
                "turns"
            ],
            "the total has no day or model"
        );
    }

    #[test]
    fn the_json_carries_the_figures_as_numbers_and_the_rows_in_order() {
        let json = simple_report().to_json();

        assert_eq!(
            json["rows"][0],
            json!({"day": "2026-12-18", "model": "openai/gpt-5", "turns": 2, "requests": 5,
                "input_tokens": 1_234_567, "output_tokens": 89, "cached_tokens": null,
                "cache_write_tokens": null, "cache_hit_rate": null, "cost_usd": 0.0123})
        );
        assert_eq!(
            json["total"],
            json!({"turns": 2, "requests": 5, "input_tokens": 1_234_567,
                "output_tokens": 89, "cached_tokens": null, "cache_write_tokens": null,
                "cache_hit_rate": null, "cost_usd": 0.0123})
        );
        assert_eq!(json["unpriced_requests"], 0);
    }

    /// `figures` with the cache counts and share a provider that reports them leaves.
    fn with_cache(
        figures: Figures,
        cached: Option<u64>,
        written: Option<u64>,
        rate: Option<f64>,
    ) -> Figures {
        Figures {
            cached_tokens: cached,
            cache_write_tokens: written,
            cache_hit_rate: rate,
            ..figures
        }
    }

    #[test]
    fn the_json_carries_the_cache_counts_as_numbers_and_the_hit_rate_as_a_share() {
        let mut report = simple_report();
        let reported = with_cache(
            report.total.clone(),
            Some(900_000),
            Some(40_000),
            Some(0.729),
        );
        report.rows[0].figures = reported.clone();
        report.total = reported;

        let json = report.to_json();

        for figures in [&json["rows"][0], &json["total"]] {
            assert_eq!(figures["cached_tokens"], 900_000);
            assert_eq!(figures["cache_write_tokens"], 40_000);
            assert_eq!(figures["cache_hit_rate"], 0.729);
        }
    }

    /// Each of the three is null on its own: a provider can report reads and not
    /// writes, and a row of requests with no input has counts but no share.
    #[test]
    fn each_cache_figure_is_null_on_its_own_when_nothing_reported_it() {
        let mut report = simple_report();
        report.rows[0].figures = with_cache(report.total.clone(), Some(0), None, None);

        let row = &report.to_json()["rows"][0];

        assert_eq!(row["cached_tokens"], 0, "a reported zero is not null");
        assert_eq!(row["cache_write_tokens"], Value::Null);
        assert_eq!(row["cache_hit_rate"], Value::Null);
    }

    #[test]
    fn the_scope_says_all_with_no_session_or_session_with_its_id_and_title() {
        let mut report = simple_report();
        assert_eq!(
            report.to_json()["scope"],
            json!({"kind": "all", "session": null, "since": null, "sessions": 3})
        );

        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: Some("fix the build".to_owned()),
        };
        report.since = Day::parse("2026-12-01");
        report.sessions = 1;
        assert_eq!(
            report.to_json()["scope"],
            json!({"kind": "session", "session": {"id": "01ABC", "title": "fix the build"},
                "since": "2026-12-01", "sessions": 1})
        );

        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: None,
        };
        assert_eq!(
            report.to_json()["scope"]["session"],
            json!({"id": "01ABC", "title": null})
        );
    }

    #[test]
    fn an_unpriced_row_is_null_and_the_total_covers_what_was_priced() {
        let mut report = simple_report();
        report.rows.push(row(
            "2026-12-19",
            "openai/mystery",
            figures(1, 2, 7, 7, None),
        ));
        report.total = figures(3, 7, 1_234_574, 96, Some(0.0123));
        report.unpriced_requests = 2;

        let json = report.to_json();

        assert_eq!(json["rows"][1]["cost_usd"], Value::Null);
        assert_eq!(json["total"]["cost_usd"], 0.0123);
        assert_eq!(json["unpriced_requests"], 2);
    }

    #[test]
    fn a_report_with_nothing_priced_has_a_null_total_cost_and_an_empty_one_has_zero() {
        let mut report = simple_report();
        report.total.cost_usd = None;
        assert_eq!(report.to_json()["total"]["cost_usd"], Value::Null);

        report.rows.clear();
        report.total = figures(0, 0, 0, 0, Some(0.0));
        let json = report.to_json();
        assert_eq!(json["rows"], json!([]));
        assert_eq!(json["total"]["cost_usd"], 0.0);
    }

    #[test]
    fn the_json_keeps_a_title_as_written_and_leaves_the_escaping_to_json() {
        let mut report = simple_report();
        report.heading = Heading::Session {
            id: "01ABC".to_owned(),
            title: Some("a\u{1b}b".to_owned()),
        };

        assert_eq!(
            report.to_json()["scope"]["session"]["title"],
            "a\u{1b}b",
            "JSON escapes it on its own; nothing is rewritten"
        );
    }
}
