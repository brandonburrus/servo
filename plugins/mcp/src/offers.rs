//! What a server offers besides its tools: prompts for the person, and resources to read.
//!
//! The names, titles, and descriptions are kept in a file between sessions, so that they can
//! be suggested before the server has been started. What a prompt or a resource holds is
//! never kept. The names of its tools are kept too, with whether each only reads, so that
//! another plugin can tell what a server can do without starting it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::model::{ErrorCode, Prompt, Resource, ResourceTemplate, Tool};
use rmcp::service::{Peer, ServiceError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::client::Stale;
use crate::config::ServerDef;

/// The most of one kind that is kept, so that a server cannot fill the disk or a list.
const MOST: usize = 2000;

/// The most characters kept of what a server says about one of them.
const LONGEST: usize = 2000;

/// The largest file that is read back.
const LARGEST_FILE: u64 = 16 * 1024 * 1024;

/// How long a server may take to list them.
const LISTING: Duration = Duration::from_secs(60);

/// One thing a prompt takes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ArgumentInfo {
    pub name: String,
    pub description: String,
    pub required: bool,
}

/// A request the server words for the person.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PromptInfo {
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub arguments: Vec<ArgumentInfo>,
}

/// Something the server holds that can be read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ResourceInfo {
    /// Its address, or for a [`template`](Self::template) the pattern of many.
    pub uri: String,
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    /// Whether `uri` has places to fill in.
    pub template: bool,
}

impl ResourceInfo {
    /// What a person reads for it.
    pub(crate) fn label(&self) -> &str {
        self.title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .or(Some(self.name.as_str()).filter(|name| !name.trim().is_empty()))
            .unwrap_or(&self.uri)
    }
}

/// Everything a server offers besides its tools.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Offers {
    pub prompts: Vec<PromptInfo>,
    /// The addresses first, then the templates.
    pub resources: Vec<ResourceInfo>,
}

/// A tool of the server, without what it takes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ToolInfo {
    pub name: String,
    /// Whether the server says that it only reads.
    pub read_only: bool,
}

impl From<&Tool> for ToolInfo {
    fn from(tool: &Tool) -> Self {
        let tags = tool.annotations.as_ref();
        Self {
            name: tool.name.to_string(),
            // One that also says it can destroy something is not believed.
            read_only: tags.is_some_and(|tags| {
                tags.read_only_hint == Some(true) && tags.destructive_hint != Some(true)
            }),
        }
    }
}

fn clipped(text: Option<String>) -> String {
    let text = text.unwrap_or_default();
    match text.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

impl From<Prompt> for PromptInfo {
    fn from(prompt: Prompt) -> Self {
        let arguments = prompt.arguments.unwrap_or_default();
        Self {
            name: prompt.name,
            title: prompt.title,
            description: clipped(prompt.description),
            arguments: arguments
                .into_iter()
                .map(|argument| ArgumentInfo {
                    name: argument.name,
                    description: clipped(argument.description),
                    required: argument.required.unwrap_or_default(),
                })
                .collect(),
        }
    }
}

impl From<Resource> for ResourceInfo {
    fn from(resource: Resource) -> Self {
        Self {
            uri: resource.uri,
            name: resource.name,
            title: resource.title,
            description: clipped(resource.description),
            mime_type: resource.mime_type,
            size: resource.size,
            template: false,
        }
    }
}

impl From<ResourceTemplate> for ResourceInfo {
    fn from(template: ResourceTemplate) -> Self {
        Self {
            uri: template.uri_template,
            name: template.name,
            title: template.title,
            description: clipped(template.description),
            mime_type: template.mime_type,
            size: None,
            template: true,
        }
    }
}

/// The offers of one server, as it last listed them.
#[derive(Debug, Default)]
pub(crate) struct Shelf {
    file: Option<PathBuf>,
    /// Beside it, since the tools are listed at other times.
    tools_file: Option<PathBuf>,
    /// The tools that the file has, once this process listed some.
    tools: Mutex<Option<Vec<ToolInfo>>>,
    /// `None` until the file has been looked for.
    held: RwLock<Option<Arc<Offers>>>,
    /// Set off each time a server has listed them.
    pub(crate) listed: Notify,
}

impl Shelf {
    /// The shelf of the server `def` describes, kept in a file of `dir`. The file goes by the
    /// whole definition, so a changed server does not offer what the one before it did.
    pub(crate) fn new(dir: Option<&Path>, def: &ServerDef) -> Self {
        let named = |kind: &str| {
            let digest = def.definition_sha256();
            let short: String = digest.as_str().chars().take(16).collect();
            dir.map(|dir| dir.join(format!("{}-{short}{kind}.json", def.name)))
        };
        Self {
            file: named(""),
            tools_file: named(".tools"),
            ..Self::default()
        }
    }

    /// What the server offers, as far as is known. The same [`Arc`] until that changes.
    pub(crate) fn offers(&self) -> Arc<Offers> {
        if let Some(held) = &*self.held.read().unwrap_or_else(PoisonError::into_inner) {
            return Arc::clone(held);
        }
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(held.get_or_insert_with(|| Arc::new(self.kept().unwrap_or_default())))
    }

    /// Whether nothing is known of the server, not even that it offers nothing.
    pub(crate) fn unknown(&self) -> bool {
        *self.offers() == Offers::default() && !self.file.as_ref().is_some_and(|file| file.exists())
    }

    /// A file that cannot be read is one that is not there: the server lists it all again.
    fn kept(&self) -> Option<Offers> {
        read(self.file.as_deref()?)
    }

    /// The tools of the server as it last listed them, in this process or an earlier one.
    /// Empty when it never did.
    pub(crate) fn tools(&self) -> Vec<ToolInfo> {
        let tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = || read(self.tools_file.as_deref()?);
        tools.clone().or_else(kept).unwrap_or_default()
    }

    /// The server just listed `tools`.
    pub(crate) fn put_tools(&self, tools: &[Tool]) {
        let new: Vec<ToolInfo> = tools.iter().take(MOST).map(Into::into).collect();
        let mut held = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        if held.as_ref() == Some(&new) {
            return;
        }
        if let Some(file) = &self.tools_file
            && let Err(error) = keep(file, &new)
        {
            tracing::warn!(target: "servo_mcp", "could not keep the names of a server's tools: {error}");
        }
        *held = Some(new);
    }

    fn put(&self, offers: Offers) {
        let known = !self.unknown();
        if !known || *self.offers() != offers {
            if let Some(file) = &self.file
                && let Err(error) = keep(file, &offers)
            {
                tracing::warn!(target: "servo_mcp", "could not keep what a server offers: {error}");
            }
            *self.held.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(offers));
        }
        self.listed.notify_waiters();
    }

    /// Keep the shelf as the server lists it, for as long as its connection is up.
    pub(crate) async fn follow(
        self: Arc<Self>,
        peer: Peer<RoleClient>,
        stale: Arc<Stale>,
        server: String,
    ) {
        loop {
            if let Err(problem) = self.fill(&peer).await {
                tracing::warn!(target: "servo_mcp", server, "could not list what it offers: {problem}");
            }
            stale.offers.notified().await;
        }
    }

    /// Ask the server for all of it now.
    pub(crate) async fn fill(&self, peer: &Peer<RoleClient>) -> Result<(), String> {
        match tokio::time::timeout(LISTING, listed(peer)).await {
            Ok(Ok(offers)) => {
                self.put(offers);
                Ok(())
            }
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err(format!("it took over {} seconds", LISTING.as_secs())),
        }
    }
}

fn read<T: DeserializeOwned>(file: &Path) -> Option<T> {
    if std::fs::metadata(file).ok()?.len() > LARGEST_FILE {
        return None;
    }
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Written beside the file and moved over it, so another process never reads half of it.
fn keep(file: &Path, what: &impl Serialize) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    let dir = file.parent().unwrap_or_else(|| Path::new("."));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let text = serde_json::to_vec(what)?;
    // Two sessions of one process may write it at once.
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let turn = WRITTEN.fetch_add(1, Ordering::Relaxed);
    let beside = file.with_extension(format!("{}-{turn}.tmp", std::process::id()));
    // One that a crash left behind holds nothing of use.
    let _ = std::fs::remove_file(&beside);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&beside)
        .and_then(|mut out| out.write_all(&text))
        .and_then(|()| std::fs::rename(&beside, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

/// What the server lists, of the kinds it says it has.
async fn listed(peer: &Peer<RoleClient>) -> Result<Offers, ServiceError> {
    let Some(info) = peer.peer_info() else {
        return Ok(Offers::default());
    };
    let mut offers = Offers::default();
    if info.capabilities.prompts.is_some() {
        let prompts = peer.list_all_prompts().await?.into_iter();
        offers.prompts = prompts.take(MOST).map(Into::into).collect();
    }
    if info.capabilities.resources.is_some() {
        let resources = peer.list_all_resources().await?.into_iter();
        offers.resources = resources.take(MOST).map(Into::into).collect();
        // A server that has none may not answer the question.
        let templates = match peer.list_all_resource_templates().await {
            Ok(templates) => templates,
            Err(ServiceError::McpError(data)) if data.code == ErrorCode::METHOD_NOT_FOUND => {
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        let templates = templates.into_iter().take(MOST).map(Into::into);
        offers.resources.extend(templates);
    }
    Ok(offers)
}

#[cfg(test)]
mod tests;
