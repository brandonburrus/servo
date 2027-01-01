//! Asking the script of a group what comes next.

use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{LineOutcome, LineRan, PluginLine};

use super::{Live, Worker, script_line};
use crate::python;

/// How long one call may take.
const TIME_LIMIT: Duration = Duration::from_secs(60);

impl Live {
    /// Ask the script of the group `work`, and do what it says.
    pub(super) async fn decide(self: Arc<Self>, work: usize, worker: Worker) {
        let asked = self.ask_script(work, &worker).await;
        self.held().workers.remove(&work);
        worker.gone.cancel();
        let Some((printed, said)) = asked.filter(|_| !worker.cancel.is_cancelled()) else {
            return;
        };
        if let Some(told) = self.held().stored.steps.get_mut(&work)
            && said.is_some()
        {
            told.said = said;
        }
        let base = self.base();
        let done = self.change(|run| {
            let answer = printed.and_then(|printed| run.read_answer(work, &printed, &base));
            Ok::<_, String>(run.answered(work, answer))
        });
        done.ok();
    }

    /// What it printed, or why it has no answer, and what it wrote to standard error. `None`
    /// when it was called off.
    async fn ask_script(
        &self,
        work: usize,
        worker: &Worker,
    ) -> Option<(Result<String, String>, Option<String>)> {
        let session = self.session()?;
        let failed = |why: String| Some((Err(why), None));
        let own = match self.made_own(work) {
            Ok(own) => own,
            Err(why) => return failed(why),
        };
        let env = match python::env(&self.dir) {
            Ok(env) => env,
            Err(error) => return failed(format!("its script has no module to import: {error}")),
        };
        let line = {
            let mut held = self.held();
            let folder = self.folders(&held, work).own;
            let next = held.run.step(work).next()?;
            let line = script_line(&next.line, &folder);
            let state = held.run.told(work, &self.base()).to_string();
            let about = format!(
                "What comes next in {} of the workflow {}",
                held.run.name(work),
                self.name
            );
            if let Some(told) = held.stored.steps.get_mut(&work) {
                told.line = Some(session.redact_text(&line));
            }
            PluginLine::new(crate::ID, line, about, &own, TIME_LIMIT)
                .with_dir(Some(folder))
                .with_env(env)
                .with_input(Some(state))
        };
        let ran = session.run_line(line, &worker.cancel).await;
        let _ = std::fs::remove_dir_all(own);
        Some(match ran {
            Ok(LineOutcome::Cancelled) => return None,
            Ok(LineOutcome::Ran(ran)) => (answer(&ran), said(&ran)),
            Ok(LineOutcome::Refused(why)) => (
                Err("its script was not allowed to run".to_owned()),
                Some(why),
            ),
            Ok(_) => (Err("its script did not run".to_owned()), None),
            Err(error) => (Err(error.message().to_owned()), None),
        })
    }
}

fn answer(ran: &LineRan) -> Result<String, String> {
    if let Some(why) = &ran.stopped {
        return Err(format!("its script was stopped: {why}"));
    }
    if ran.cut {
        return Err("its script printed more than an answer can have".to_owned());
    }
    match (ran.status.code, ran.status.signal) {
        (Some(0), _) => Ok(ran.stdout.clone()),
        (Some(code), _) => Err(format!("its script exited with code {code}")),
        (None, Some(signal)) => Err(format!("signal {signal} ended its script")),
        (None, None) => Err("its script did not end by itself".to_owned()),
    }
}

fn said(ran: &LineRan) -> Option<String> {
    let text = super::kept(ran.stderr.trim_end());
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests;
