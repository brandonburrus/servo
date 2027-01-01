//! The records of a session for an app's inspector, read from the log.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_core::{ProjectConfigPolicy, ProjectWalk, SessionStore, StoreError};
use servo_agent_plugin_sdk::protocol::connection::{DetailText, FoundRows};
use servo_agent_plugin_sdk::protocol::rpc::{
    CloseRecords, FindRecords, OpenRecords, ReadRecords, RecordsOpened,
};
use servo_agent_plugin_sdk::{BrowserSheets, EmptyResult, ErrorCode, RpcError};

use super::workspaces::{Result, beside};
use super::{App, refusal};
use crate::app;
use crate::manager::failed;
use crate::sessions;
use crate::verbs::Load;

/// How many can be open. Each holds a whole session.
const OPEN_MOST: usize = 8;

/// What the app has open, by handle.
#[derive(Default)]
pub(super) struct Inspecting(Mutex<Open>);

#[derive(Default)]
struct Open {
    /// Nothing while one is being read, which has its place already.
    books: BTreeMap<String, Option<BrowserSheets>>,
    /// How many handles were given out.
    given: u64,
}

impl Inspecting {
    fn lock(&self) -> MutexGuard<'_, Open> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&self) -> Result<String> {
        let mut open = self.lock();
        if open.books.len() >= OPEN_MOST {
            return Err(RpcError::of(
                ErrorCode::TooMany,
                format!("the records of {OPEN_MOST} sessions are open already"),
                "close one with inspect.close",
            ));
        }
        open.given += 1;
        let handle = format!("i{}", open.given);
        open.books.insert(handle.clone(), None);
        Ok(handle)
    }

    fn sheets(&self, handle: &str) -> Result<BrowserSheets> {
        let sheets = self.lock().books.get(handle).cloned().flatten();
        sheets.ok_or_else(|| not_open(handle))
    }
}

fn not_open(handle: &str) -> RpcError {
    RpcError::of(
        ErrorCode::NotOpen,
        format!("no records are open as {handle}"),
        "open them with inspect.open",
    )
}

pub(super) async fn open(app: Arc<App>, asked: OpenRecords) -> Result<RecordsOpened> {
    let handle = app.inspecting.begin()?;
    let reading = Arc::clone(&app);
    let read = beside(move || reading.records(&asked)).await;
    let mut open = app.inspecting.lock();
    match read {
        Ok((browser, sheets)) => {
            open.books.insert(handle.clone(), Some(sheets));
            Ok(RecordsOpened::new(handle, browser))
        }
        Err(error) => {
            open.books.remove(&handle);
            Err(error)
        }
    }
}

impl App {
    fn records(
        &self,
        asked: &OpenRecords,
    ) -> Result<(servo_agent_plugin_sdk::Browser, BrowserSheets)> {
        let store = SessionStore::new(&self.home);
        let unread = |error| match error {
            StoreError::NotFound(_) => RpcError::of(
                ErrorCode::NotFound,
                format!("no session {} is stored", asked.id),
                "sessions.list has the stored sessions",
            ),
            error => refusal(failed(sessions::fail(error))),
        };
        let inspection = store.inspection(&asked.id).map_err(unread)?;
        // The prices and names are only for reading it more easily, so a folder that is gone or
        // a config that is broken does not stand in the way.
        let given = self.projects.given();
        let policy = ProjectConfigPolicy::IgnoreUntrusted;
        let folder = store.cwd_of(&asked.id).filter(|folder| folder.is_dir());
        let folder = folder.as_deref();
        let prices = app::load_at(folder, policy, Load::Listing, given)
            .map(|(_, setup, _)| setup.pricing)
            .unwrap_or_default();
        let (names, _) = app::names_at_policy(folder, policy, given, ProjectWalk::default());
        Ok(servo_agent_plugin_commands::records(
            inspection, &prices, names,
        ))
    }
}

pub(super) async fn read(app: Arc<App>, asked: ReadRecords) -> Result<DetailText> {
    let sheets = app.inspecting.sheets(&asked.inspect)?;
    beside(move || Ok(DetailText::parts(sheets.read(asked.row, asked.sheet)))).await
}

pub(super) async fn find(app: Arc<App>, asked: FindRecords) -> Result<FoundRows> {
    let sheets = app.inspecting.sheets(&asked.inspect)?;
    beside(move || Ok(FoundRows::new(sheets.find(&asked.text)))).await
}

pub(super) async fn close(app: Arc<App>, asked: CloseRecords) -> Result<EmptyResult> {
    // One that is still being read stays, or its place would be given away twice.
    let mut open = app.inspecting.lock();
    if !matches!(open.books.get(&asked.inspect), Some(Some(_))) {
        return Err(not_open(&asked.inspect));
    }
    open.books.remove(&asked.inspect);
    Ok(EmptyResult::new())
}
