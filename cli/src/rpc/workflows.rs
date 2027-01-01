//! The workflows that a new session could start, for an app. What runs in a session is asked
//! of that session.

use std::path::Path;
use std::sync::Arc;

use servo_agent_core::{ProjectConfigPolicy, RedactionBoundary};
use servo_agent_plugin_sdk::protocol::rpc::{
    ListWorkflows, OwnWorkflows, ReadWorkflow, WorkflowDetail,
};
use servo_agent_plugin_sdk::{ErrorCode, RpcError};
use servo_agent_plugin_workflows::{ID, Runs, Shelf};

use super::widgets::refused;
use super::workspaces::{Result, beside};
use super::{App, failure};
use crate::app;
use crate::verbs::Load;

impl App {
    /// The workflows that a session in `cwd` has, and what hides secrets.
    fn shelf(&self, cwd: Option<&Path>) -> Result<(Shelf, RedactionBoundary)> {
        let policy = match cwd {
            Some(_) => ProjectConfigPolicy::IgnoreUntrusted,
            None => ProjectConfigPolicy::UserOnly,
        };
        let sources = self.sources(cwd, policy)?;
        let loaded = app::load_from(&sources, Load::Listing);
        let (sources, _, set) = loaded.map_err(|error| failure(&error))?;
        if !set.enabled().any(|plugin| plugin.id == ID) {
            return Err(RpcError::of(
                ErrorCode::NotAvailable,
                "the workflows plugin is turned off",
                "run servo plugin enable workflows, or set workflows.disabled to false",
            ));
        }
        Ok((Shelf::of(&app::host_context(&sources)), set.redaction()))
    }
}

pub(super) async fn list(app: Arc<App>, asked: ListWorkflows) -> Result<OwnWorkflows> {
    beside(move || {
        let runs = Runs::of(&app.home);
        let (shelf, redact) = app.shelf(None)?;
        let mut all = shelf.own(&runs);
        for cwd in &asked.cwds {
            // One project that cannot be read, or has them turned off, hides no other.
            let Ok((shelf, _)) = app.shelf(Some(cwd)) else {
                continue;
            };
            let found = shelf.of_project(&runs).into_iter();
            all.extend(found.map(|workflow| workflow.with_cwd(Some(cwd.clone()))));
        }
        for text in all.iter_mut().flat_map(|workflow| workflow.texts_mut()) {
            *text = redact.redact_text(text);
        }
        Ok(OwnWorkflows::new(all))
    })
    .await
}

pub(super) async fn read(app: Arc<App>, asked: ReadWorkflow) -> Result<WorkflowDetail> {
    beside(move || {
        let runs = Runs::of(&app.home);
        let (shelf, redact) = app.shelf(asked.cwd.as_deref())?;
        let read = shelf.read(&asked.name, asked.cwd.is_some(), &runs);
        let mut detail = read.map_err(refused)?;
        detail.workflow = detail.workflow.with_cwd(asked.cwd);
        for text in detail.texts_mut() {
            *text = redact.redact_text(text);
        }
        Ok(detail)
    })
    .await
}
