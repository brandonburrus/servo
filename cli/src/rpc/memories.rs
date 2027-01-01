//! What Servo remembers, for an app that lists it and where the owner decides on it.

use std::path::Path;
use std::sync::Arc;

use servo_agent_core::{ProjectConfigPolicy, RedactionBoundary};
use servo_agent_plugin_memory::{ID, Memories};
use servo_agent_plugin_sdk::protocol::rpc::{ChangeMemory, ListMemories, OwnMemories};
use servo_agent_plugin_sdk::{EmptyResult, Error, ErrorCode, RpcError};

use super::widgets::refused;
use super::workspaces::{Result, beside};
use super::{App, failure};
use crate::app;
use crate::manager::for_a_person;
use crate::verbs::Load;

impl App {
    /// The memories that a session in `cwd` has, and what hides secrets.
    fn memories(&self, cwd: Option<&Path>) -> Result<(Memories, RedactionBoundary)> {
        let sources = self.sources(cwd, ProjectConfigPolicy::IgnoreUntrusted)?;
        let loaded = app::load_from(&sources, Load::Listing);
        let (sources, _, set) = loaded.map_err(|error| failure(&error))?;
        if !set.enabled().any(|plugin| plugin.id == ID) {
            return Err(RpcError::of(
                ErrorCode::NotAvailable,
                "the memory plugin is turned off",
                "run servo plugin enable memory, or set memory.disabled to false",
            ));
        }
        let memories = Memories::open(&app::host_context(&sources));
        let memories = memories.ok_or_else(|| {
            RpcError::of(
                ErrorCode::Untrusted,
                "the project is not trusted",
                "trust it with folders.trust",
            )
        })?;
        Ok((memories, set.redaction()))
    }
}

fn said(why: String) -> RpcError {
    refused(Error::Invalid(why))
}

pub(super) async fn list(app: Arc<App>, asked: ListMemories) -> Result<OwnMemories> {
    beside(move || {
        let (memories, redact) = app.memories(None)?;
        let mut all = memories.everywhere().map_err(said)?;
        for cwd in &asked.cwds {
            // One project that cannot be read, or has them turned off, hides no other.
            let Ok((memories, _)) = app.memories(Some(cwd)) else {
                continue;
            };
            let Ok(found) = memories.of_project(cwd) else {
                continue;
            };
            all.waiting.extend(found.waiting);
            all.memories.extend(found.memories);
        }
        for text in all.texts_mut() {
            *text = redact.redact_text(text);
        }
        Ok(all)
    })
    .await
}

pub(super) async fn change(app: Arc<App>, asked: ChangeMemory) -> Result<EmptyResult> {
    for_a_person("no memory is changed").map_err(refused)?;
    beside(move || {
        let (memories, redact) = app.memories(asked.cwd.as_deref())?;
        let redact = |text: &str| redact.redact_text(text);
        memories.change(&asked, &redact).map_err(said)?;
        Ok(EmptyResult::new())
    })
    .await
}
