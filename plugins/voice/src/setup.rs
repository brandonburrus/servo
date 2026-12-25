//! What voice input needs before the first recording, and fetching it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::Client;
use servo_agent_sdk::StatusContribution;

use crate::download::{FetchError, Progress, Store};
use crate::models::Kit;
use crate::settings::Settings;

pub(crate) const NO_PROGRAM: &str =
    "voice input is not available here: NVIDIA has no speech program for this machine";

/// How long the status says how a download went.
const TOLD: Duration = Duration::from_secs(8);

/// The files voice input needs, and what became of fetching them.
pub(crate) struct Setup {
    pub(crate) settings: Settings,
    /// What the language needs, or `None` when there is nothing for this machine.
    pub(crate) kit: Option<Kit>,
    pub(crate) store: Store,
    fetching: Mutex<Fetching>,
}

#[derive(Default)]
enum Fetching {
    #[default]
    NotAsked,
    Running(Arc<Progress>),
    Done(Instant),
    Failed(Instant, FetchError),
}

impl Setup {
    pub(crate) fn new(settings: Settings, kit: Option<Kit>, dir: PathBuf) -> Self {
        Self {
            settings,
            kit,
            store: Store::new(dir),
            fetching: Mutex::default(),
        }
    }

    /// Whether everything is here.
    pub(crate) fn is_ready(&self) -> bool {
        self.kit
            .as_ref()
            .is_some_and(|kit| self.store.has(&kit.files()))
    }

    /// How far a download that runs is, in percent.
    pub(crate) fn percent(&self) -> Option<u64> {
        match &*self.fetching() {
            Fetching::Running(progress) => {
                Some(progress.percent(self.kit.as_ref().map_or(0, Kit::bytes)))
            }
            _ => None,
        }
    }

    /// Why the last download failed, once.
    pub(crate) fn take_failure(&self) -> Option<FetchError> {
        let mut fetching = self.fetching();
        match std::mem::take(&mut *fetching) {
            Fetching::Failed(_, error) => Some(error),
            other => {
                *fetching = other;
                None
            }
        }
    }

    /// Fetch what is missing, beside whatever the person does meanwhile.
    pub(crate) fn fetch(self: &Arc<Self>) {
        let progress = Arc::new(Progress::default());
        *self.fetching() = Fetching::Running(Arc::clone(&progress));
        let setup = Arc::clone(self);
        tokio::spawn(async move {
            let files = setup.kit.iter().flat_map(Kit::files).collect::<Vec<_>>();
            // The process's own proxy and certificate settings apply, as for any request.
            let fetched = setup.store.fetch(&Client::new(), &files, &progress).await;
            *setup.fetching() = match fetched {
                Ok(()) => Fetching::Done(Instant::now()),
                Err(error) => Fetching::Failed(Instant::now(), error),
            };
        });
    }

    fn fetching(&self) -> std::sync::MutexGuard<'_, Fetching> {
        self.fetching.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Says how the download goes, above the prompt.
pub(crate) struct DownloadStatus(pub(crate) Arc<Setup>);

impl StatusContribution for DownloadStatus {
    fn id(&self) -> &'static str {
        "download"
    }

    fn status(&self) -> Option<String> {
        if let Some(percent) = self.0.percent() {
            return Some(format!("Downloading the voice model, {percent}%"));
        }
        match &*self.0.fetching() {
            Fetching::Done(at) if at.elapsed() < TOLD => Some("Voice input is ready".to_owned()),
            Fetching::Failed(at, _) if at.elapsed() < TOLD => {
                Some("The voice model did not download, run /voice".to_owned())
            }
            _ => None,
        }
    }
}
