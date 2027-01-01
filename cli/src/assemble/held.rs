//! The run a session is held to, whether this process starts it or its log says that one
//! never ended.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value};
use servo_agent_core::{
    AnswerCheck, AnswerForm, HeldRun, LastReply, Permissions, ProjectConfigPolicy, ResolvedModel,
    ResponseFormat, load_permissions_config,
};
use servo_agent_plugin_sdk::protocol::{AnswerError, AnswerResult, OnAsk};
use servo_agent_plugin_sdk::{ApprovalPolicy, Error, Event, PermissionVerdict, SpendLimits};

use super::{Installed, SCHEMA_NAME, effective_approval};
use crate::answer::AnswerSchema;
use crate::app::{self, Given};
use crate::child::HeadlessPolicy;
use crate::run::checked;

/// `--approve`, until the run it was for has ended.
pub(crate) type RunApproval = Arc<Mutex<Option<ApprovalPolicy>>>;

/// What whoever opens a session says of these, which a run in its log has terms for too.
#[derive(Debug, Default)]
pub(super) struct Said {
    pub(super) limits: SpendLimits,
    pub(super) output_schema: Option<Map<String, Value>>,
    pub(super) approve: Option<ApprovalPolicy>,
    pub(super) on_ask: Option<OnAsk>,
}

impl Said {
    /// The run that `log` left open, with its terms taken in here. What was said now stands
    /// in for what the run has of the same kind, and is not the run's to take back.
    ///
    /// A command of an agent, which is `nested`, may not say that every rerun is approved, so
    /// it does not get that from a log either.
    pub(super) fn over(&mut self, log: &[Event], nested: bool) -> Option<HeldRun> {
        let mut run = HeldRun::left_open(log)?;
        let terms = run.terms_mut();
        if self.limits.is_empty() {
            self.limits = terms.limits;
        } else {
            terms.limits = SpendLimits::default();
        }
        if self.output_schema.is_none() {
            self.output_schema.clone_from(&terms.output_schema);
        } else {
            terms.output_schema = None;
        }
        let refused = nested && terms.approve == Some(ApprovalPolicy::Always);
        if self.approve.is_none() && !refused {
            self.approve = terms.approve;
        } else {
            terms.approve = None;
        }
        if self.on_ask.is_some() {
            terms.on_ask = self.on_ask;
        }
        Some(run)
    }
}

/// The permission entries of a run, and what they are for.
pub(super) struct Entries {
    pub(super) given: Given,
    pub(super) policy: ProjectConfigPolicy,
    pub(super) workspace: PathBuf,
    /// [`SharedPermissions::above`](crate::plan::SharedPermissions::above).
    pub(super) above: Option<PathBuf>,
    /// Those of its session.
    pub(super) permissions: Arc<Permissions>,
}

impl Entries {
    /// Take them back, from what is `installed` and from the session.
    ///
    /// An entry can stand in for one of the owner's, so theirs are read again.
    fn end(&self, installed: &Mutex<Installed>) {
        if !self.given.entries.end() {
            return;
        }
        let read = app::sources_at(Some(&self.workspace), self.policy, &self.given)
            .and_then(|sources| load_permissions_config(&sources).map_err(app::fail_from))
            .and_then(|mut read| {
                app::narrow_from(self.above.as_deref(), &self.given, &mut read)?;
                Ok(read)
            });
        let mut installed = installed.lock().unwrap_or_else(PoisonError::into_inner);
        let config = &mut installed.config.permissions;
        match read {
            Ok(read) => config.commands = read.commands,
            // What the owner says of a command that the run allowed is not known then.
            Err(_) => {
                for entry in &mut config.commands {
                    let allows = entry.verdict == PermissionVerdict::Allow;
                    if allows && entry.source.as_deref() == Some("-c") {
                        entry.verdict = PermissionVerdict::Ask;
                    }
                }
            }
        }
        self.permissions.configure(config);
    }
}

/// `run`, which checks its answer, and takes back its `approve` and its `entries` once it is
/// over. Who answers then is what the config that is `installed` by that time says.
pub(super) fn wired(
    run: HeldRun,
    asks: bool,
    approve: &RunApproval,
    entries: Entries,
    installed: &Arc<Mutex<Installed>>,
    headless: &HeadlessPolicy,
) -> HeldRun {
    let run = match run.terms().output_schema.as_ref().map(check) {
        Some(check) => run.checked_by(check),
        None => run,
    };
    if run.terms().approve.is_none() && entries.given.entries.now().is_empty() {
        return run;
    }
    let (approve, installed, headless) = (approve.clone(), installed.clone(), headless.clone());
    run.released_by(move || {
        *approve.lock().unwrap_or_else(PoisonError::into_inner) = None;
        entries.end(&installed);
        let report = {
            let installed = installed.lock().unwrap_or_else(PoisonError::into_inner);
            effective_approval(asks, None, &installed.config.permissions)
        };
        // For the agents that are started from then on.
        let mut headless = headless.lock().unwrap_or_else(PoisonError::into_inner);
        headless.clone_from(&report);
        report
    })
}

/// The `response_format` that asks for an answer in `schema`.
pub(super) fn format(schema: Map<String, Value>) -> Value {
    let format = ResponseFormat::JsonSchema {
        name: SCHEMA_NAME.to_owned(),
        schema,
        strict: Some(true),
    };
    format.wire()
}

/// How a run that begins in a session that is open answers in a schema.
pub(super) fn form(installed: &Arc<Mutex<Installed>>) -> AnswerForm {
    let installed = Arc::clone(installed);
    Arc::new(move |model, schema| {
        let refused = |why: String| Error::Invalid(format!("output_schema cannot be used: {why}"));
        AnswerSchema::of(schema.clone()).map_err(|fail| refused(fail.to_string()))?;
        let model = ResolvedModel {
            provider: model.provider.clone(),
            id: model.model.clone(),
        };
        let takes = {
            let installed = installed.lock().unwrap_or_else(PoisonError::into_inner);
            installed.config.structured_output(&model)
        };
        if takes != Some(true) {
            let (provider, id) = (&model.provider, &model.id);
            return Err(refused(format!(
                "{provider}/{id} is not known to support structured output"
            )));
        }
        Ok((format(schema.clone()), check(schema)))
    })
}

/// Says whether an answer fits `schema`.
fn check(schema: &Map<String, Value>) -> AnswerCheck {
    let schema = AnswerSchema::of(schema.clone());
    Arc::new(
        move |reply: &LastReply, cut_short: Option<&str>| match &schema {
            Ok(schema) => checked(schema, reply, cut_short),
            // It was read when the run began, by a build that took it.
            Err(fail) => AnswerResult::misfit(
                vec![AnswerError::new("", fail.to_string())],
                reply.text.as_str(),
            ),
        },
    )
}

#[cfg(test)]
mod tests;
