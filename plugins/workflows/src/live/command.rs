//! A step that is a command.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_sdk::{LineOutcome, LineRan, PluginLine, Result, SessionOps};

use super::{Live, Worker, end_of, kept, script_line};
use crate::given;
use crate::run::Ended;
use crate::shell::fill;
use crate::value::{LIST_BYTES, LIST_MAX, Value};

/// How long a command may take when its step does not say.
const TIME_LIMIT: Duration = Duration::from_secs(30 * 60);

/// How much of the end of its output is kept to be shown while it runs.
const TAIL_MAX: usize = 4 * 1024;

impl Live {
    pub(super) async fn run_command(self: &Arc<Self>, work: usize, worker: &Worker) {
        // A slot is there for as long as the command runs. It only fails when the semaphore is
        // closed, which nothing does.
        let slot = tokio::select! {
            () = worker.cancel.cancelled() => return,
            slot = self.slots.acquire() => slot,
        };
        let Some(session) = self.session() else {
            return;
        };
        let line = {
            let held = self.held();
            fill(&held.run.pieces(work))
        };
        let line = match line {
            Ok(line) => script_line(&line, &self.folder()),
            Err(why) => return self.ended(work, Ended::Failed(why), None),
        };
        let ran = self.line(work, line, worker, session.as_ref()).await;
        drop(slot);
        let (ended, said) = match ran {
            Err(error) => (Ended::Failed(error.message().to_owned()), None),
            Ok(LineOutcome::Cancelled) => return,
            Ok(LineOutcome::Refused(why)) => (
                Ended::Failed("it was not allowed to run".to_owned()),
                Some(why),
            ),
            Ok(LineOutcome::Ran(ran)) => self.gave(work, &ran),
            Ok(_) => (Ended::Failed("it did not run".to_owned()), None),
        };
        self.ended(work, ended, said);
    }

    async fn line(
        self: &Arc<Self>,
        work: usize,
        line: String,
        worker: &Worker,
        session: &dyn SessionOps,
    ) -> Result<LineOutcome> {
        let own = self.own(work);
        let made = std::fs::create_dir_all(&own).and_then(|()| std::fs::canonicalize(&own));
        let own = made.map_err(|error| {
            servo_agent_sdk::Error::Other(format!("its folder could not be made: {error}"))
        })?;
        let (description, limit) = {
            let mut held = self.held();
            if let Some(told) = held.stored.steps.get_mut(&work) {
                told.line = Some(session.redact_text(&line));
            }
            let name = held.run.name(work);
            (
                format!("Step {name} of the workflow {}", self.name),
                held.run.step(work).time_limit.unwrap_or(TIME_LIMIT),
            )
        };
        let live = Arc::downgrade(self);
        let tap = move |text: &str| {
            if let Some(live) = live.upgrade()
                && let Some(worker) = live.held().workers.get_mut(&work)
            {
                worker.tail = end_of(text, TAIL_MAX).to_owned();
            }
        };
        let line = PluginLine::new(crate::ID, line, description, own.clone(), limit)
            .with_tap(Some(Arc::new(tap)));
        let ran = session.run_line(line, &worker.cancel).await;
        // What it left there was only ever for itself.
        let _ = std::fs::remove_dir_all(own);
        ran
    }

    /// What a command that ran gave its step.
    fn gave(&self, work: usize, ran: &LineRan) -> (Ended, Option<String>) {
        let said = said(ran);
        let failed = |why: String| (Ended::Failed(why), said.clone());
        if let Some(why) = &ran.stopped {
            return failed(why.clone());
        }
        let held = self.held();
        let run = &held.run;
        let passed = ran.status.success();
        if !passed && !run.is_read(work, "passed") {
            return failed(match (ran.status.code, ran.status.signal) {
                (Some(code), _) => format!("it exited with code {code}"),
                (None, Some(signal)) => format!("signal {signal} ended it"),
                (None, None) => "it did not end by itself".to_owned(),
            });
        }
        let step = run.step(work);
        let mut results = BTreeMap::new();
        if passed && !step.outputs.is_empty() {
            let read = given::printed(&ran.stdout)
                .and_then(|given| step.results(&given).map_err(|wrong| wrong.join("; ")));
            match read {
                Ok(read) => results = read,
                // The reason can have some of what it printed in it.
                Err(why) => {
                    let printed = said.unwrap_or_default();
                    return (
                        Ended::Failed("what it printed does not fit its `outputs`".to_owned()),
                        Some(format!("It {why}.\n\n{printed}")),
                    );
                }
            }
        }
        if run.is_read(work, "lines") {
            let lines = ran.stdout.lines().filter(|line| !line.trim().is_empty());
            let lines: Vec<String> = lines.map(str::to_owned).collect();
            let bytes: usize = lines.iter().map(String::len).sum();
            if ran.cut || lines.len() > LIST_MAX || bytes > LIST_BYTES {
                return failed(format!(
                    "it printed more than the {LIST_MAX} lines or {} KiB that a list can hold",
                    LIST_BYTES / 1024
                ));
            }
            results.insert("lines".to_owned(), Value::List(lines));
        }
        results.insert("passed".to_owned(), Value::YesNo(passed));
        results.insert("output".to_owned(), Value::Text(output(ran)));
        (Ended::Finished(results), said)
    }
}

/// Everything that a command printed, or its end.
fn output(ran: &LineRan) -> String {
    let (out, err) = (ran.stdout.trim_end(), ran.stderr.trim_end());
    match (out.is_empty(), err.is_empty()) {
        (_, true) => kept(out),
        (true, false) => kept(err),
        (false, false) => kept(&format!("{out}\n{err}")),
    }
}

fn said(ran: &LineRan) -> Option<String> {
    let output = output(ran);
    (!output.is_empty()).then_some(output)
}
