//! A step that is a command.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{Invocation, LineOutcome, LineRan, PluginLine, Result, SessionOps};

use super::{Live, Worker, end_of, kept, script_line};
use crate::file::Step;
use crate::files;
use crate::given::{self, Given};
use crate::run::Ended;
use crate::shell::fill;
use crate::task;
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
        let (line, named, folder) = {
            let held = self.held();
            let pieces = held.run.pieces(work);
            let named = task::files(&pieces);
            let gone = named.iter().map(Value::text).find(|path| {
                files::is_copy(&self.dir, Path::new(path)) && !Path::new(path).is_file()
            });
            let line = match gone {
                Some(path) => Err(files::gone(&path)),
                None => fill(&pieces),
            };
            (line, named, self.folders(&held, work).own)
        };
        let line = match line {
            Ok(line) => script_line(&line, &folder),
            Err(why) => return self.ended(work, Ended::Failed(why), None),
        };
        let tree = match self.tree(work, &named, &session).await {
            Ok(tree) => tree,
            Err(why) => return self.ended(work, Ended::Failed(why), None),
        };
        let own = match self.made_own(work) {
            Ok(own) => own,
            Err(why) => return self.ended(work, Ended::Failed(why), None),
        };
        let from = files::From {
            session: session.as_ref(),
            own: &own,
            dir: tree.as_ref().map(|tree| tree.dir.clone()),
            worktree: tree.map(|tree| tree.worktree),
            cancel: &worker.cancel,
        };
        let ran = self.line(work, line, &from).await;
        let (ended, said) = match ran {
            Err(error) => (Ended::Failed(error.message().to_owned()), None),
            Ok(LineOutcome::Cancelled) => {
                let _ = std::fs::remove_dir_all(own);
                return;
            }
            Ok(LineOutcome::Refused(why)) => (
                Ended::Failed("it was not allowed to run".to_owned()),
                Some(why),
            ),
            Ok(LineOutcome::Ran(ran)) => self.gave(work, &ran, &from).await,
            Ok(_) => (Ended::Failed("it did not run".to_owned()), None),
        };
        // What it left there was only ever for itself.
        let _ = std::fs::remove_dir_all(own);
        drop(slot);
        if worker.cancel.is_cancelled() {
            return;
        }
        self.ended(work, ended, said);
    }

    async fn line(
        self: &Arc<Self>,
        work: usize,
        line: String,
        from: &files::From<'_>,
    ) -> Result<LineOutcome> {
        let (description, limit) = {
            let mut held = self.held();
            if let Some(told) = held.stored.steps.get_mut(&work) {
                told.line = Some(from.session.redact_text(&line));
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
        let line = PluginLine::new(crate::ID, line, description, from.own, limit)
            .with_tap(Some(Arc::new(tap)));
        let line = line
            .with_dir(from.dir.clone())
            .with_worktree(from.worktree.clone());
        from.session.run_line(line, from.cancel).await
    }

    /// What a command that ran gave its step.
    async fn gave(
        &self,
        work: usize,
        ran: &LineRan,
        from: &files::From<'_>,
    ) -> (Ended, Option<String>) {
        let said = said(ran);
        let failed = |why: String| (Ended::Failed(why), said.clone());
        if let Some(why) = &ran.stopped {
            return failed(why.clone());
        }
        let (step, reads_passed, reads_lines, is_told) = {
            let held = self.held();
            let run = &held.run;
            let reads = |result: &str| run.is_read(work, result);
            let (passed, lines) = (reads("passed"), reads("lines"));
            (run.step(work).clone(), passed, lines, run.is_told(work))
        };
        let passed = ran.status.success();
        if !passed && !reads_passed {
            return failed(match (ran.status.code, ran.status.signal) {
                (Some(code), _) => format!("it exited with code {code}"),
                (None, Some(signal)) => format!("signal {signal} ended it"),
                (None, None) => "it did not end by itself".to_owned(),
            });
        }
        let mut results = BTreeMap::new();
        if passed && !step.outputs.is_empty() {
            let read = match given::printed(&ran.stdout) {
                Ok(given) => {
                    let handed = self.handed(&step, given, from).await;
                    handed.map_err(|wrong| wrong.join("; "))
                }
                Err(why) => Err(why),
            };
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
        if reads_lines || is_told {
            let lines = ran.stdout.lines().filter(|line| !line.trim().is_empty());
            let lines: Vec<String> = lines.map(str::to_owned).collect();
            let bytes: usize = lines.iter().map(String::len).sum();
            let is_whole = !ran.cut && lines.len() <= LIST_MAX && bytes <= LIST_BYTES;
            if is_whole {
                results.insert("lines".to_owned(), Value::List(lines));
            } else if reads_lines {
                return failed(format!(
                    "it printed more than the {LIST_MAX} lines or {} KiB that a list can hold",
                    LIST_BYTES / 1024
                ));
            }
            // A script that asks for lines which are not there hears so.
        }
        results.insert("passed".to_owned(), Value::YesNo(passed));
        results.insert("output".to_owned(), Value::Text(output(ran)));
        (Ended::Finished(results), said)
    }
}

impl Live {
    /// The results of `step` that `given` has, once the files among them are copied into the
    /// folder of the run.
    ///
    /// # Errors
    ///
    /// Everything that is wrong with them.
    pub(super) async fn handed(
        &self,
        step: &Step,
        mut given: Given,
        from: &files::From<'_>,
    ) -> std::result::Result<BTreeMap<String, Value>, Vec<String>> {
        // Looked at first, so no file is copied for something that is refused anyway.
        step.results(&given)?;
        files::take(&step.outputs, &mut given, from, &self.dir).await?;
        step.results(&given)
    }

    /// What somebody gives by hand for the failed step `name`, once the files among it are
    /// copied into the folder of the run.
    ///
    /// # Errors
    ///
    /// What `workflow finish` would refuse, or every file that cannot be handed on.
    pub(crate) async fn handed_by_hand(
        &self,
        name: &str,
        mut given: Given,
        session: &dyn SessionOps,
        call: &Invocation,
    ) -> std::result::Result<Given, Vec<String>> {
        let fields = {
            let held = self.held();
            let refused = held.run.clone().finish(name, &given).err();
            // Looked at first, so that no copy is made for what is refused anyway.
            if let Some(why) = refused {
                return Err(vec![why]);
            }
            held.run.owed(name).to_vec()
        };
        let own = files::Own::of(session).map_err(|why| vec![why])?;
        let from = own.from(session, call);
        files::take(&fields, &mut given, &from, &self.dir).await?;
        Ok(given)
    }
}

impl Live {
    /// Finish the failed step `name` with what [`handed_by_hand`](Self::handed_by_hand) gave.
    ///
    /// # Errors
    ///
    /// Why it cannot be, such as when it was repaired meanwhile. Nothing is kept then.
    pub(crate) fn finish_by_hand(
        self: &Arc<Self>,
        name: &str,
        given: &Given,
    ) -> std::result::Result<(), String> {
        let done = self.change(|run| run.finish(name, given));
        if done.is_err() {
            files::discard(&self.dir, given.values().flatten().map(String::as_str));
        }
        done
    }

    /// Remove the copies of files among `results` that a step does not go by.
    pub(super) fn discard(&self, results: &BTreeMap<String, Value>) {
        let copies = results.values().filter_map(|value| match value {
            Value::File(path) | Value::Image(path) => Some(path.as_str()),
            _ => None,
        });
        files::discard(&self.dir, copies);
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
