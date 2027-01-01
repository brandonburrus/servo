//! Tries a widget: starts it in the sandbox it will have, without its sites, and plays it a
//! recorded session.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{SessionRef, WidgetPiece, WidgetPress, WidgetRow};
use tokio::sync::{mpsc, oneshot, watch};

use crate::folder::Folder;
use crate::hub::{Hub, granted, known, project_of, widget_run};
use crate::manifest::{Manifest, Reads};
use crate::rows::{Sheet, Shows, plain};
use crate::run::{self, Ended, Say, Seen, Start, wants};

/// How long a widget has to draw what one event changes.
const DRAWS: Duration = Duration::from_millis(25);
/// How long all of it may take.
const WHOLE: Duration = Duration::from_secs(45);
/// The most drawings that are printed, and the most buttons that are pressed.
const DRAWN_MOST: usize = 6;
const PRESSED_MOST: usize = 8;

/// What came of trying a widget.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Tried {
    /// Each drawing that differs from the one before it.
    drawn: Vec<Shows>,
    /// What it answered to its command and its buttons, with what was asked.
    said: Vec<String>,
    pub(crate) problems: Vec<String>,
    /// It did not get through the session.
    pub(crate) broke: bool,
    events: usize,
}

impl Tried {
    /// The rows that say best what the widget draws.
    pub(crate) fn preview(&self) -> Vec<WidgetRow> {
        let last = |of: fn(&Shows) -> bool| self.drawn.iter().rfind(|shows| of(shows));
        if let Some(shows) = last(|shows| !shows.line.is_empty()) {
            return shows.line.clone();
        }
        if let Some(shows) = last(|shows| !shows.entry.is_empty()) {
            return vec![shows.entry.clone()];
        }
        let page = last(|shows| !shows.page.rows.is_empty());
        let rows = page.map(|shows| shows.page.rows.iter().take(3).map(|row| row.row.clone()));
        rows.map_or_else(Vec::new, Iterator::collect)
    }

    /// What `widget check` prints.
    pub(crate) fn text(&self, manifest: &Manifest) -> String {
        let mut text = String::new();
        let left = self.drawn.len().saturating_sub(DRAWN_MOST);
        for (at, shows) in self.drawn.iter().skip(left).enumerate() {
            text.push_str(&format!("Drawing {}\n", left + at + 1));
            if let Some(place) = manifest.line {
                for row in &shows.line {
                    text.push_str(&format!("  line ({}): {}\n", key(place), plain(row)));
                }
            }
            if !shows.entry.is_empty() {
                text.push_str(&format!("  entry: {}\n", plain(&shows.entry)));
            }
            if shows.page != Sheet::default() {
                text.push_str(&format!("  page: {}\n", shows.page.summary));
                for row in shows.page.rows.iter().take(10) {
                    text.push_str(&format!("    {}\n", plain(&row.row)));
                    for detail in row.detail.iter().take(3) {
                        text.push_str(&format!("      {}\n", plain(detail)));
                    }
                }
            }
        }
        for said in &self.said {
            text.push_str(&format!("{said}\n"));
        }
        for problem in &self.problems {
            text.push_str(&format!("Problem: {problem}\n"));
        }
        let lines = self.drawn.iter().map(|shows| shows.line.len()).max();
        let mut shown = match lines.unwrap_or(0) {
            1 => vec!["1 line".to_owned()],
            0 => Vec::new(),
            rows => vec![format!("1 line of {rows} rows")],
        };
        if self.drawn.iter().any(|shows| !shows.entry.is_empty()) {
            shown.push("1 entry".to_owned());
        }
        if self
            .drawn
            .iter()
            .any(|shows| shows.page != Sheet::default())
        {
            shown.push("1 page".to_owned());
        }
        let shown = match shown.is_empty() {
            true => "Nothing drawn".to_owned(),
            false => shown.join(", "),
        };
        let problems = match self.problems.len() {
            1 => "1 problem".to_owned(),
            many => format!("{many} problems"),
        };
        text.push_str(&format!(
            "{shown}. {problems} in {} recorded events.\n",
            self.events
        ));
        text
    }

    fn problem(&mut self, problem: String) {
        if !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }
}

fn key(place: servo_agent_plugin_sdk::WidgetPlace) -> String {
    let key = serde_json::to_value(place).unwrap_or_default();
    key.as_str().unwrap_or_default().to_owned()
}

/// Where a widget is tried.
#[derive(Clone, Debug, Default)]
pub(crate) struct Place {
    /// `None` outside of any project.
    cwd: Option<PathBuf>,
    /// What nothing there may read.
    denied: Vec<PathBuf>,
}

impl Place {
    pub(crate) fn of(session: &dyn SessionRef) -> Self {
        Self {
            cwd: session.cwd(),
            denied: session.read_denied().unwrap_or_default(),
        }
    }
}

/// Try the widget `name` with the files `folder` at `place`.
pub(crate) async fn attempt(
    hub: &Arc<Hub>,
    name: &str,
    folder: &Folder,
    place: Place,
) -> Result<Tried, String> {
    hub.holds().await?;
    let store = hub.store()?;
    let trial = store.trial(name);
    let written = folder.write(&trial.files());
    written.map_err(|error| format!("{} could not be written: {error}", trial.0.display()))?;
    let manifest = &folder.manifest;
    let reads = granted(manifest, false);
    let cwd = place.cwd.clone().unwrap_or_default();
    let project = match reads.contains(&Reads::Project) {
        true => project_of(&store, place.cwd, place.denied).await?,
        false => None,
    };
    let (files, writable) = (trial.files(), trial.writable());
    // Without its sites, which the owner has not said yes to.
    let run = widget_run(manifest, &trial.0, &files, &writable, &cwd)
        .with_project(project.as_ref().map(|project| project.root.clone()))
        .with_closed(project.map_or_else(Vec::new, |project| project.closed));
    run::prepare(&run)?;
    let (known, seen) = (known(), Seen::default());
    let (says, mut said) = mpsc::channel(8);
    let (stop, mut stopped) = watch::channel(false);
    let start = Start {
        host: &*hub.host,
        run,
        manifest,
        reads: &reads,
        known: &known,
        seen: &seen,
        gap: Duration::ZERO,
        guard: trial.guard(),
    };
    let mut tried = Tried::default();
    let ended = {
        let runs = run::run(start, &mut said, &mut stopped);
        let plays = play(&says, &seen, manifest, &reads, &mut tried);
        tokio::pin!(runs);
        tokio::select! {
            ended = &mut runs => ended,
            played = tokio::time::timeout(WHOLE, plays) => {
                stop.send_replace(true);
                match played {
                    Ok(()) => runs.await,
                    Err(_) => Ended::Failed("took too long".to_owned()),
                }
            }
        }
    };
    tried.see(&seen);
    if let Ended::Failed(why) = ended {
        tried.broke = true;
        tried.problem(format!("it {why}"));
    }
    tried.compare(manifest);
    Ok(tried)
}

impl Tried {
    fn see(&mut self, seen: &Seen) {
        let shows = seen.shows();
        let is_new = match self.drawn.last() {
            Some(last) => *last != shows,
            None => shows != Shows::default(),
        };
        if is_new {
            self.drawn.push(shows);
        }
    }

    /// Say where the drawings are not what `manifest` says.
    fn compare(&mut self, manifest: &Manifest) {
        let any = |of: fn(&Shows) -> bool| self.drawn.iter().any(of);
        let shown = [
            (
                "line",
                manifest.line.is_some(),
                any(|it| !it.line.is_empty()),
            ),
            ("entry", manifest.entry, any(|it| !it.entry.is_empty())),
            (
                "page",
                manifest.page.is_some(),
                any(|it| it.page != Sheet::default()),
            ),
        ];
        for (what, is_said, is_shown) in shown {
            if is_shown && !is_said {
                self.problem(format!(
                    "it shows its `{what}`, which widget.json does not name, so nobody sees it"
                ));
            } else if is_said && !is_shown && !self.broke && manifest.sites.is_empty() {
                self.problem(format!("widget.json has `{what}`, and it never showed one"));
            }
        }
    }
}

/// Play the recorded session to a widget, and then use its command and its buttons.
async fn play(
    says: &mpsc::Sender<Say>,
    seen: &Seen,
    manifest: &Manifest,
    reads: &[Reads],
    tried: &mut Tried,
) {
    for (method, mut params) in recorded() {
        let is_told = match method {
            "tick" => manifest.every.is_some(),
            method => wants(reads, method),
        };
        if !is_told {
            continue;
        }
        if method == "command.ended"
            && !reads.contains(&Reads::Output)
            && let Value::Object(params) = &mut params
        {
            params.retain(|key, _| !matches!(key.as_str(), "command" | "output"));
        }
        if says.send(Say::Event { method, params }).await.is_err() {
            return;
        }
        tried.events += 1;
        settle(says).await;
        tried.see(seen);
    }
    // One that is told of nothing draws at its start.
    settle(says).await;
    if tried.events == 0 {
        tokio::time::sleep(DRAWS * 20).await;
    }
    tried.see(seen);
    if let Some(command) = &manifest.command {
        let said = ask(says, "slash.run", json!({"args": ""})).await;
        tried.heard(&format!("/{}", command.name), said);
        settle(says).await;
        tried.see(seen);
    }
    let buttons = tried.drawn.last().map(buttons).unwrap_or_default();
    for (label, id) in buttons.into_iter().take(PRESSED_MOST) {
        let said = ask(says, "press", json!({"id": id})).await;
        tried.heard(&format!("[{label}]"), said);
        settle(says).await;
        tried.see(seen);
    }
}

impl Tried {
    fn heard(&mut self, what: &str, said: Result<crate::rows::Answer, String>) {
        match said {
            Ok(answer) => {
                if let Some(text) = answer.text {
                    self.said.push(format!("{what} says: {text}"));
                }
                if let Some(fill) = answer.fill {
                    self.said
                        .push(format!("{what} puts in the message field: {fill}"));
                }
            }
            Err(why) => self.problem(format!("{what}: {why}")),
        }
    }
}

/// Wait until a widget took what was said to it, and had the time to draw.
async fn settle(says: &mpsc::Sender<Say>) {
    while says.capacity() < says.max_capacity() && !says.is_closed() {
        tokio::time::sleep(DRAWS / 5).await;
    }
    tokio::time::sleep(DRAWS).await;
}

async fn ask(
    says: &mpsc::Sender<Say>,
    method: &'static str,
    params: Value,
) -> Result<crate::rows::Answer, String> {
    let (answer, answered) = oneshot::channel();
    let ask = Say::Ask {
        method,
        params,
        answer,
    };
    if says.send(ask).await.is_err() {
        return Err("it has ended".to_owned());
    }
    answered
        .await
        .unwrap_or_else(|_| Err("it did not answer".to_owned()))
}

/// The buttons that call the widget, by what is on them.
fn buttons(shows: &Shows) -> Vec<(String, String)> {
    let rows = shows.line.iter().chain([&shows.entry]).flatten();
    let rows = rows.filter_map(|piece| match piece {
        WidgetPiece::Button { label, does } => Some((label, does)),
        _ => None,
    });
    let page = shows.page.rows.iter().filter_map(|row| row.button.as_ref());
    let page = page.map(|(label, does)| (label, does));
    rows.chain(page)
        .filter_map(|(label, does)| match does {
            WidgetPress::Press { id } => Some((label.clone(), id.clone())),
            _ => None,
        })
        .collect()
}

/// Two turns of a session: one that goes well but for a test, and one that is interrupted.
fn recorded() -> Vec<(&'static str, Value)> {
    let start = 1_893_456_000_i64;
    let tick = |after: i64| ("tick", json!({"time": start + after}));
    let command = |name: &str, line: &str, exit_code: i32, seconds: u64, output: &str| {
        (
            "command.ended",
            json!({
                "name": name, "exit_code": exit_code, "seconds": seconds,
                "command": line, "output": output,
            }),
        )
    };
    let usage = |input: u64, output: u64, cost: Option<f64>| {
        (
            "usage.changed",
            json!({
                "model": "claude-opus-5-6", "input_tokens": input, "output_tokens": output,
                "cost_usd": cost,
            }),
        )
    };
    let costs = |today: f64| {
        let more = json!({"today_usd": today, "week_usd": today + 7.7, "month_usd": null});
        ("costs", more)
    };
    let pull = |state: &str, checks: [&str; 4]| {
        let names = ["build", "test", "Lint", "macOS"];
        let checks = names.iter().zip(checks);
        let checks: Vec<Value> = checks
            .map(|(name, state)| json!({"name": name, "state": state}))
            .collect();
        (
            "pull_request",
            json!({"pull_request": {
                "number": 214, "title": "Refund a part of an order",
                "url": "https://github.com/northwind/shop/pull/214",
                "state": state, "checks": checks,
            }}),
        )
    };
    let file = |path: &str, status: &str, added: u64, removed: u64| json!({"path": path, "status": status, "added": added, "removed": removed});
    let message = |from: &str, text: &str| ("message", json!({"from": from, "text": text}));
    vec![
        tick(0),
        usage(0, 0, Some(0.0)),
        costs(1.5),
        ("pull_request", json!({"pull_request": null})),
        ("files.changed", json!({"files": []})),
        tick(1),
        message("user", "Let support refund a part of an order"),
        ("turn.started", json!({})),
        tick(2),
        message("model", "I'll look at how refunds work now."),
        usage(18_400, 220, Some(0.11)),
        command("rg", "rg refund src", 0, 0, "src/refunds.rs:12:fn refund("),
        tick(3),
        command(
            "sed",
            "sed -n 1,80p src/refunds.rs",
            0,
            0,
            "use crate::money::Money;",
        ),
        usage(26_900, 1_450, Some(0.19)),
        tick(10),
        command(
            "cargo",
            "cargo test refunds",
            101,
            6,
            "test result: FAILED. 3 passed; 1 failed",
        ),
        tick(20),
        usage(41_300, 2_900, Some(0.31)),
        command(
            "cargo",
            "cargo test refunds",
            0,
            6,
            "test result: ok. 4 passed",
        ),
        command(
            "git",
            "git commit -am 'Refund a part'",
            0,
            0,
            "[refunds 1f2e3d4] Refund a part",
        ),
        message("model", "Support can now refund a part of an order."),
        tick(41),
        ("turn.ended", json!({"reason": "completed", "seconds": 41})),
        (
            "files.changed",
            json!({"files": [
                file("web/refunds/page.tsx", "modified", 96, 12),
                file("src/refunds.rs", "modified", 61, 4),
                file("src/refunds/tests.rs", "added", 48, 0),
                file("web/refunds/old.css", "deleted", 0, 40),
            ]}),
        ),
        costs(2.1),
        pull("draft", ["running", "running", "running", "running"]),
        tick(60),
        pull("open", ["passed", "passed", "failed", "running"]),
        tick(120),
        message("user", "Look at the failed check"),
        ("turn.started", json!({})),
        tick(121),
        usage(52_000, 3_100, None),
        command(
            "cargo",
            "cargo clippy",
            101,
            9,
            "error: unused variable: `rest`",
        ),
        tick(131),
        (
            "turn.ended",
            json!({"reason": "interrupted", "seconds": 11}),
        ),
        pull("open", ["passed", "passed", "passed", "skipped"]),
        costs(2.4),
        tick(300),
        (
            "files.changed",
            json!({"files": [file("src/refunds.rs", "modified", 1, 1)]}),
        ),
    ]
}

#[cfg(test)]
mod tests;
