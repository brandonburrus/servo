//! One widget that runs: what is said to it, what it says, and how it ends.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    ExecChild, ExitStatus, Signal, WidgetHost, WidgetRun, without_escapes,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::folder;
use crate::manifest::{Manifest, Reads};
use crate::rows::{Answer, Shows};

/// How long it has to be ready, and to answer.
const READY: Duration = Duration::from_secs(10);
pub(crate) const ANSWER: Duration = Duration::from_secs(2);
/// How long it has to end once it was told to.
const ENDS: Duration = Duration::from_millis(500);
/// The shortest time between two changes that Servo draws.
pub(crate) const GAP: Duration = Duration::from_millis(250);
/// How many lines wait for a widget that does not read them. Later ones are dropped.
const WAITING: usize = 64;
/// How many lines are read in a second. One that says more is read later.
const LINES_A_SECOND: u32 = 200;
/// The longest line that it can print.
const LINE_MOST: usize = 256 * 1024;
/// How much of the end of what it says on standard error is kept.
const SAID: usize = 4 * 1024;

/// What a session knows that a widget which starts later is told at once, by its method.
pub(crate) type Known = Arc<Mutex<BTreeMap<&'static str, Value>>>;

/// What is said to a widget.
pub(crate) enum Say {
    Event {
        method: &'static str,
        params: Value,
    },
    Ask {
        method: &'static str,
        params: Value,
        answer: oneshot::Sender<Result<Answer, String>>,
    },
}

/// How many pages were drawn. A page that is empty from the start is number 0.
static PAGES: AtomicU64 = AtomicU64::new(1);

/// What of a widget others look at while it runs.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    pub(crate) shows: Mutex<Shows>,
    /// Another number for each page that it had, in all of this process.
    pub(crate) page: AtomicU64,
    /// The process, while there is one.
    pub(crate) pid: AtomicU32,
    /// It takes more memory than it may.
    pub(crate) too_big: Notify,
}

impl Seen {
    pub(crate) fn shows(&self) -> Shows {
        self.shows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, shows: &Shows) {
        let mut now = self.shows.lock().unwrap_or_else(PoisonError::into_inner);
        if now.page != shows.page {
            self.page
                .store(PAGES.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        }
        now.clone_from(shows);
    }
}

/// What starts, and who hears of it.
pub(crate) struct Start<'a> {
    pub(crate) host: &'a dyn WidgetHost,
    pub(crate) run: WidgetRun,
    pub(crate) manifest: &'a Manifest,
    /// What it is told besides, which can be less than its `reads`.
    pub(crate) reads: &'a [Reads],
    pub(crate) known: &'a Known,
    pub(crate) seen: &'a Seen,
    pub(crate) gap: Duration,
    /// Where the process is written down, for a later Servo to stop when this one is killed.
    pub(crate) guard: PathBuf,
}

/// How a run came to its end.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It was told to.
    Stopped,
    /// Why, to go on after "it".
    Failed(String),
}

/// What waits for an answer.
struct Asked {
    until: Instant,
    /// Nobody, for the call that says it is ready.
    to: Option<oneshot::Sender<Result<Answer, String>>>,
}

/// Run a widget until it ends or `stop` says so.
pub(crate) async fn run(
    start: Start<'_>,
    says: &mut mpsc::Receiver<Say>,
    stop: &mut watch::Receiver<bool>,
) -> Ended {
    let started = tokio::select! {
        started = start.host.start(start.run.clone()) => started,
        () = told_to_stop(stop) => return Ended::Stopped,
    };
    let mut started = match started {
        Ok(started) => started,
        Err(error) => return Ended::Failed(format!("could not be started: {error}")),
    };
    let _ = started.executor.reap(&start.guard);
    let _ = started.child.guard(&start.guard);
    let pid = started.child.process_id().unwrap_or(0);
    start.seen.pid.store(pid, Ordering::Relaxed);
    let ended = talk(&start, &mut *started.child, says, stop).await;
    start.seen.pid.store(0, Ordering::Relaxed);
    // Whatever it left behind goes with it.
    let _ = started.child.signal_group(Signal::Kill);
    let _ = tokio::time::timeout(ENDS, started.child.wait()).await;
    let _ = std::fs::remove_file(&start.guard);
    ended
}

async fn talk(
    start: &Start<'_>,
    child: &mut dyn ExecChild,
    says: &mut mpsc::Receiver<Say>,
    stop: &mut watch::Receiver<bool>,
) -> Ended {
    let Some(input) = child.stdin() else {
        return Ended::Failed("has no input".to_owned());
    };
    let mut output = child.output();
    let last = Arc::new(Mutex::new(String::new()));
    let mut helpers = tokio::task::JoinSet::new();
    if let Some(errors) = child.errors() {
        helpers.spawn(listen(errors, Arc::clone(&last)));
    }
    let (lines, waiting) = mpsc::channel(WAITING);
    helpers.spawn(write(input, waiting));
    let mut line = Lines::default();
    let mut chunk = vec![0; 16 * 1024];
    let mut next_id = 1;
    let mut asked: HashMap<u64, Asked> = HashMap::new();
    let mut shows = Shows::default();
    // What it showed the last time it ran stays until it shows something.
    let mut is_drawn = true;
    let mut drawn = Instant::now().checked_sub(start.gap);
    let mut second = (Instant::now(), 0_u32);
    let mut is_ready = false;
    let every = start.manifest.every.map(Duration::from_secs);
    let mut tick: Option<Instant> = None;

    let state = start.run.state.display().to_string();
    let project = start.run.project.as_ref();
    let project = project.map(|project| project.display().to_string());
    let hello = json!({"id": 1, "method": "initialize", "params": {
        "project": project, "state": state,
    }});
    let _ = lines.try_send(hello.to_string());
    asked.insert(
        1,
        Asked {
            until: Instant::now() + READY,
            to: None,
        },
    );
    loop {
        let now = Instant::now();
        let full = (second.1 >= LINES_A_SECOND).then(|| second.0 + Duration::from_secs(1));
        if full.is_some_and(|full| full <= now) {
            second = (now, 0);
        }
        let is_full = second.1 >= LINES_A_SECOND;
        let draws = (!is_drawn).then(|| drawn.map_or(now, |drawn| drawn + start.gap));
        let late = asked.values().map(|asked| asked.until).min();
        let next = [full.filter(|_| is_full), draws, late, tick];
        let next = next.into_iter().flatten().min();
        tokio::select! {
            biased;
            () = told_to_stop(stop) => {
                next_id += 1;
                let bye = json!({"id": next_id, "method": "shutdown", "params": {}});
                let _ = lines.try_send(bye.to_string());
                drop(lines);
                let _ = tokio::time::timeout(ENDS, child.wait()).await;
                return Ended::Stopped;
            }
            () = start.seen.too_big.notified() => {
                return Ended::Failed("used more than 256 MB of memory".to_owned());
            }
            () = until(next) => {
                let now = Instant::now();
                if draws.is_some_and(|draws| draws <= now) {
                    start.seen.set(&shows);
                    drawn = Some(now);
                    is_drawn = true;
                }
                if tick.is_some_and(|tick| tick <= now) {
                    tick = every.map(|every| now + every);
                    let _ = lines.try_send(ticks());
                }
                if late.is_some_and(|late| late <= now) {
                    let why = match is_ready {
                        true => format!("did not answer for {} seconds", ANSWER.as_secs()),
                        false => format!("did not answer initialize for {} seconds", READY.as_secs()),
                    };
                    return Ended::Failed(why);
                }
            }
            said = says.recv(), if is_ready => {
                let Some(said) = said else { return Ended::Stopped };
                match said {
                    Say::Event { method, params } => {
                        // One that does not read gets fewer of them.
                        let _ = lines.try_send(json!({"method": method, "params": params}).to_string());
                    }
                    Say::Ask { method, params, answer } => {
                        next_id += 1;
                        let line = json!({"id": next_id, "method": method, "params": params});
                        if lines.try_send(line.to_string()).is_err() {
                            let _ = answer.send(Err("it is busy".to_owned()));
                            continue;
                        }
                        let until = Instant::now() + ANSWER;
                        asked.insert(next_id, Asked { until, to: Some(answer) });
                    }
                }
            }
            read = output.read(&mut chunk), if !is_full => {
                let read = match read {
                    Ok(0) | Err(_) => {
                        // What it said last can still be on its way.
                        let status = tokio::time::timeout(ENDS, child.wait()).await;
                        while let Ok(Some(_)) =
                            tokio::time::timeout(Duration::from_millis(50), helpers.join_next()).await
                        {}
                        let last = last.lock().unwrap_or_else(PoisonError::into_inner).clone();
                        return Ended::Failed(why(status.ok().and_then(Result::ok).as_ref(), &last));
                    }
                    Ok(read) => read,
                };
                if let Err(why) = line.feed(&chunk[..read]) {
                    return Ended::Failed(why);
                }
                while let Some(line) = line.next() {
                    second.1 += 1;
                    let said = match heard(&line) {
                        Ok(said) => said,
                        Err(why) => return Ended::Failed(format!("printed something else than Servo reads: {why}")),
                    };
                    match said {
                        Heard::Nothing => {}
                        Heard::Show(params) => {
                            if let Err(why) = shows.take(&params) {
                                return Ended::Failed(format!("showed something that can't be drawn: {why}"));
                            }
                            is_drawn = false;
                        }
                        Heard::Answer(id, answer) => {
                            let Some(of) = asked.remove(&id) else { continue };
                            if let Some(to) = of.to {
                                let answer = match answer {
                                    Ok(result) => match Answer::read(&result) {
                                        Ok(answer) => Ok(answer),
                                        Err(why) => {
                                            let _ = to.send(Err(format!("its answer can't be read: {why}")));
                                            return Ended::Failed(format!("gave an answer that can't be read: {why}"));
                                        }
                                    },
                                    Err(why) => Err(why),
                                };
                                let _ = to.send(answer);
                            } else if let Err(why) = answer {
                                return Ended::Failed(format!("could not begin: {why}"));
                            } else {
                                is_ready = true;
                                let known = start.known.lock().unwrap_or_else(PoisonError::into_inner).clone();
                                for (method, params) in known {
                                    if wants(start.reads, method) {
                                        let _ = lines.try_send(json!({"method": method, "params": params}).to_string());
                                    }
                                }
                                let _ = lines.try_send(ticks());
                                tick = every.map(|every| Instant::now() + every);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn ticks() -> String {
    let now = jiff::Timestamp::now().as_second();
    json!({"method": "tick", "params": {"time": now}}).to_string()
}

/// Whether a widget that wants `reads` is told `method`.
pub(crate) fn wants(reads: &[Reads], method: &str) -> bool {
    let needs = match method {
        "turn.started" | "turn.ended" => Reads::Turns,
        "command.ended" => Reads::Commands,
        "files.changed" => Reads::Files,
        "usage.changed" => Reads::Usage,
        "pull_request" => Reads::PullRequest,
        "costs" => Reads::Costs,
        "message" => Reads::Messages,
        _ => return false,
    };
    reads.contains(&needs) || (needs == Reads::Commands && reads.contains(&Reads::Output))
}

/// Done once `stop` says so, or nobody is left to say it.
pub(crate) async fn told_to_stop(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Why a widget ended that nobody told to, by what it said last.
fn why(status: Option<&ExitStatus>, last: &str) -> String {
    if !last.is_empty() {
        return format!("stopped with {last}");
    }
    match status.map(|status| (status.code, status.signal)) {
        Some((Some(0), _)) => "ended by itself, and has to go on reading its input".to_owned(),
        Some((Some(code), _)) => format!("stopped with exit code {code}"),
        Some((None, Some(signal))) => format!("was ended by signal {signal}"),
        _ => "closed its output".to_owned(),
    }
}

/// Keep the last line that `errors` says.
async fn listen(mut errors: Box<dyn AsyncRead + Send + Unpin>, last: Arc<Mutex<String>>) {
    let mut end = Vec::new();
    let mut chunk = vec![0; 1024];
    while let Ok(read @ 1..) = errors.read(&mut chunk).await {
        end.extend_from_slice(&chunk[..read]);
        let from = end.len().saturating_sub(SAID);
        end.drain(..from);
        let said = String::from_utf8_lossy(&end);
        let line = said.lines().rfind(|line| !line.trim().is_empty());
        let line = without_escapes(line.unwrap_or_default().trim()).into_owned();
        let line = line.chars().filter(|c| !c.is_control()).take(200).collect();
        *last.lock().unwrap_or_else(PoisonError::into_inner) = line;
    }
}

async fn write(mut input: Box<dyn AsyncWrite + Send + Unpin>, mut lines: mpsc::Receiver<String>) {
    while let Some(mut line) = lines.recv().await {
        line.push('\n');
        if input.write_all(line.as_bytes()).await.is_err() || input.flush().await.is_err() {
            return;
        }
    }
}

/// Cuts what comes into lines.
#[derive(Debug, Default)]
struct Lines {
    held: Vec<u8>,
    /// Up to where no line ends.
    looked: usize,
}

impl Lines {
    fn feed(&mut self, more: &[u8]) -> Result<(), String> {
        self.held.extend_from_slice(more);
        let whole = self.held[self.looked..].contains(&b'\n');
        if !whole && self.held.len() > LINE_MOST {
            return Err(format!(
                "printed a line of more than {} KiB",
                LINE_MOST / 1024
            ));
        }
        Ok(())
    }

    fn next(&mut self) -> Option<Vec<u8>> {
        let Some(end) = self.held[self.looked..]
            .iter()
            .position(|byte| *byte == b'\n')
        else {
            self.looked = self.held.len();
            return None;
        };
        let end = self.looked + end;
        let rest = self.held.split_off(end + 1);
        let mut line = std::mem::replace(&mut self.held, rest);
        self.looked = 0;
        line.pop();
        Some(line)
    }
}

#[derive(Debug)]
enum Heard {
    Nothing,
    Show(Value),
    Answer(u64, Result<Value, String>),
}

/// What a line that a widget printed says.
fn heard(line: &[u8]) -> Result<Heard, String> {
    if line.trim_ascii().is_empty() {
        return Ok(Heard::Nothing);
    }
    let shown = || {
        let text = String::from_utf8_lossy(line);
        let text = without_escapes(&text);
        let text = text.chars().filter(|c| !c.is_control()).take(80);
        text.collect::<String>()
    };
    let said: Value = serde_json::from_slice(line).map_err(|_| format!("\"{}\"", shown()))?;
    let Value::Object(mut said) = said else {
        return Err(format!("\"{}\" is no object", shown()));
    };
    if let Some(method) = said.get("method") {
        return match method.as_str() {
            Some("show") => Ok(Heard::Show(said.remove("params").unwrap_or_default())),
            _ => Err(format!("{method} is no method, and `show` is the only one")),
        };
    }
    let Some(id) = said.get("id").and_then(Value::as_u64) else {
        return Err(format!("\"{}\" has neither a method nor an id", shown()));
    };
    if let Some(error) = said.get("error").filter(|error| !error.is_null()) {
        let why = error.get("message").and_then(Value::as_str);
        let why = without_escapes(why.unwrap_or("it says no more")).into_owned();
        let why = why.chars().filter(|c| !c.is_control()).take(200).collect();
        return Ok(Heard::Answer(id, Err(why)));
    }
    let result = said.remove("result").unwrap_or_default();
    Ok(Heard::Answer(id, Ok(result)))
}

/// The folders of `run`, made if they are not there.
pub(crate) fn prepare(run: &WidgetRun) -> Result<(), String> {
    folder::make(&run.state).map_err(|error| format!("{}: {error}", run.state.display()))
}

#[cfg(test)]
mod tests;
