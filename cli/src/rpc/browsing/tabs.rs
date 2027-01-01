//! The tabs of each session's browser, which are there again when the app is.
//!
//! They are below `~/.servo/browser`, which no command can read: the model does not see a tab
//! that the owner did not share with it, and an address can hold a secret.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::helpers::files::{self, Replace};
use servo_agent_plugin_sdk::protocol::EmptyResult;
use servo_agent_plugin_sdk::protocol::rpc::{BrowserTabs, KeepBrowserTabs, ReadBrowserTabs};
use servo_agent_plugin_sdk::{BROWSER_DIR, ErrorCode, RpcError, SESSIONS_DIR, SessionId};

use crate::rpc::App;
use crate::rpc::workspaces::{Result, beside};
use crate::uninstall::is_session;

fn folder(home: &Path) -> PathBuf {
    home.join(BROWSER_DIR).join("tabs")
}

fn file(home: &Path, id: &SessionId) -> PathBuf {
    folder(home).join(format!("{id}.json"))
}

/// The tabs that a session had. What cannot be read is none.
pub(in crate::rpc) async fn read(app: Arc<App>, asked: ReadBrowserTabs) -> Result<BrowserTabs> {
    let home = app.home.clone();
    beside(move || {
        let kept = has(&home, &asked.id).then(|| fs::read(file(&home, &asked.id)).ok());
        Ok(kept
            .flatten()
            .and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default())
    })
    .await
}

pub(in crate::rpc) async fn keep(app: Arc<App>, asked: KeepBrowserTabs) -> Result<EmptyResult> {
    let home = app.home.clone();
    beside(move || {
        let done = if has(&home, &asked.id) {
            serde_json::to_vec(&asked.kept)
                .map_err(Into::into)
                .and_then(|kept| {
                    files::private_dir(&folder(&home))?;
                    // The page waits for this with each tab, and tabs can be opened again.
                    Replace::new(&file(&home, &asked.id))
                        .synced(files::Sync::Not)
                        .write(&kept)
                })
        } else {
            Ok(())
        };
        forget(&home);
        done.map_err(|error| {
            RpcError::of(
                ErrorCode::Other,
                format!("the tabs of the browser could not be kept: {error}"),
                "free some disk space",
            )
        })?;
        Ok(EmptyResult::default())
    })
    .await
}

/// Whether there is such a session. A name that is no session's could lead out of the folder.
pub(super) fn has(home: &Path, id: &SessionId) -> bool {
    is_session(id.as_str()) && home.join(SESSIONS_DIR).join(id.as_str()).is_dir()
}

/// Drop the tabs of sessions that are gone, whoever deleted them.
fn forget(home: &Path) {
    for entry in fs::read_dir(folder(home)).into_iter().flatten().flatten() {
        let path = entry.path();
        let id = path.file_stem().and_then(|name| name.to_str());
        if id.is_some_and(|id| is_session(id) && !has(home, &SessionId::from(id))) {
            // The next time that tabs are kept tries it again.
            let _ = fs::remove_file(&path);
        }
    }
}
