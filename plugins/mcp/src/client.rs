//! The MCP client handshake, shared by every transport.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::handler::client::ClientHandler;
use rmcp::model::{
    ClientCapabilities, ClientConfig, Implementation, ProtocolVersion, RootsCapabilities,
};
use rmcp::service::{
    ClientInitializeError, ClientLifecycleMode, ClientServiceExt, NotificationContext,
    RunningService,
};
use rmcp::transport::IntoTransport;

/// How long a server has to finish the handshake before the attempt fails.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The client's side of one connection.
///
/// It answers the server's questions about who the client is and notes when the
/// server says its tool list changed, so the plugin fetches it again on next use.
#[derive(Clone, Debug)]
pub(crate) struct Handler {
    stale: Arc<AtomicBool>,
    project_root: Option<PathBuf>,
}

impl Handler {
    #[allow(deprecated)]
    fn roots(&self) -> Vec<rmcp::model::Root> {
        let Some(root) = &self.project_root else {
            return Vec::new();
        };
        let Ok(uri) = url::Url::from_file_path(root) else {
            return Vec::new();
        };
        vec![rmcp::model::Root::new(uri.to_string())]
    }
}

impl ClientHandler for Handler {
    fn get_info(&self) -> ClientConfig {
        let mut capabilities = ClientCapabilities::default();
        if self.project_root.is_some() {
            capabilities.roots = Some(RootsCapabilities::default());
        }
        ClientConfig::new(
            capabilities,
            Implementation::new("servo", env!("CARGO_PKG_VERSION")),
        )
    }

    #[allow(deprecated)]
    async fn list_roots(
        &self,
        _context: rmcp::service::RequestContext<RoleClient>,
    ) -> Result<rmcp::model::ListRootsResult, rmcp::ErrorData> {
        #[allow(deprecated)]
        {
            Ok(rmcp::model::ListRootsResult::new(self.roots()))
        }
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.stale.store(true, Ordering::SeqCst);
    }
}

/// A connected client.
pub(crate) type Client = RunningService<RoleClient, Handler>;

/// Why a connection did not come up.
#[derive(Debug)]
pub(crate) enum StartError {
    /// The server answered that it needs authorization.
    AuthRequired,
    /// A failure worth trying again: the server may simply not be up yet.
    Failed(String),
    /// A failure trying again will not change: a program that does not exist, a
    /// handshake that never finished.
    Permanent(String),
}

/// Run the handshake over `transport`.
///
/// The client first asks `server/discover` (protocol 2026-07-28) and, when the
/// server is older, falls back to `initialize` with 2025-11-25, which servers
/// back to 2024-11-05 accept. `stale` is set when the server reports that its
/// tools changed.
pub(crate) async fn serve<T, E, A>(
    transport: T,
    stale: Arc<AtomicBool>,
    project_root: Option<&Path>,
) -> Result<Client, StartError>
where
    T: IntoTransport<RoleClient, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let lifecycle = ClientLifecycleMode::Auto {
        // rmcp refuses an empty list: it is the order of revisions to ask for.
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
    };
    let handshake = Handler {
        stale,
        project_root: project_root.map(Path::to_path_buf),
    }
    .serve_with_lifecycle(transport, lifecycle);
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
        Ok(Ok(client)) => Ok(client),
        Ok(Err(error)) if error.is_authorization_required() => Err(StartError::AuthRequired),
        Ok(Err(error)) => Err(StartError::Failed(describe(&error))),
        Err(_) => Err(StartError::Permanent(format!(
            "the handshake took longer than {} seconds",
            HANDSHAKE_TIMEOUT.as_secs()
        ))),
    }
}

fn describe(error: &ClientInitializeError) -> String {
    let text = error.to_string();
    text.lines()
        .next()
        .unwrap_or("the handshake failed")
        .to_owned()
}

#[cfg(test)]
mod tests;
