//! Voice input for a surface that is not the terminal, such as an app.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use servo_agent_plugin_sdk::protocol::rpc::{
    VoiceFile, VoiceFiles, VoiceProgress, VoiceReady, VoiceState,
};
use servo_agent_plugin_sdk::{
    Dictation as _, PluginConfig, RecordMode, Recording, Result, Warning,
};

use crate::command::said;
use crate::download::Progress;
use crate::models::Kit;
use crate::settings::Settings;
use crate::setup::Setup;
use crate::source::Voice;

/// How often a download says how far it is.
const TOLD: Duration = Duration::from_millis(250);

/// Voice input as the owner's config has it.
pub struct AppVoice {
    setup: Arc<Setup>,
    voice: Voice,
}

impl AppVoice {
    /// Voice input as `config` says, which is `before` when nothing about it changed. `helper`
    /// is the program that listens, which is `servo`.
    ///
    /// # Errors
    ///
    /// A setting that the plugin does not have, or a value it cannot take.
    pub fn of(
        before: Option<&Arc<Self>>,
        config: &PluginConfig,
        helper: Option<PathBuf>,
    ) -> Result<Arc<Self>> {
        let settings = Settings::read(config)?;
        if let Some(before) = before
            && before.setup.settings == settings
        {
            return Ok(Arc::clone(before));
        }
        let (setup, launch) = crate::parts(settings, config, helper);
        let launch = launch.map(|launch| launch.held_by(crate::helper::APP));
        Ok(Arc::new(Self {
            voice: Voice::new(Arc::clone(&setup), launch).with_levels(),
            setup,
        }))
    }

    /// Whether a recording could start.
    #[must_use]
    pub fn state(&self) -> VoiceState {
        let Some(kit) = &self.setup.kit else {
            return VoiceState::Unsupported;
        };
        if !self.setup.is_ready() {
            return VoiceState::NotInstalled(VoiceFiles::new(files(kit)));
        }
        let ready = VoiceReady::new(self.setup.settings.record == RecordMode::Hold);
        match self.voice.has_helper() || !self.setup.store.is_held(crate::helper::IN_USE) {
            true => VoiceState::Ready(ready),
            false => VoiceState::InUse(ready),
        }
    }

    /// Whether a recording waits for the model to load.
    #[must_use]
    pub fn is_loading(&self) -> bool {
        self.setup.is_loading()
    }

    /// Fetch what is missing, and tell how far it is. Dropped, it stops, and another goes on
    /// from there.
    ///
    /// # Errors
    ///
    /// Why it is not here, with what the person can do.
    pub async fn install(
        &self,
        tell: impl Fn(VoiceProgress) + Send,
    ) -> std::result::Result<(), Warning> {
        let Some(kit) = &self.setup.kit else {
            return Err(Warning::new(
                crate::setup::NO_PROGRAM,
                "type the message instead",
            ));
        };
        let (progress, files, client) = (Progress::default(), kit.files(), Client::new());
        let fetch = self.setup.store.fetch(&client, &files, &progress);
        tokio::pin!(fetch);
        let mut beat = tokio::time::interval(TOLD);
        let mut last = None;
        loop {
            tokio::select! {
                fetched = &mut fetch => return fetched.map_err(|error| said(&error)),
                _ = beat.tick() => {
                    let now = VoiceProgress::new(progress.bytes(), kit.bytes());
                    if last.replace(now) != Some(now) {
                        tell(now);
                    }
                }
            }
        }
    }

    /// Listen.
    ///
    /// # Errors
    ///
    /// There is no speech program for this machine.
    pub fn start(&self) -> Result<Recording> {
        self.voice.start()
    }
}

impl fmt::Debug for AppVoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppVoice").finish_non_exhaustive()
    }
}

fn files(kit: &Kit) -> Vec<VoiceFile> {
    let model = &kit.model;
    vec![
        VoiceFile::new(model.name, model.file.bytes)
            .with_url(model.file.url.clone())
            .with_license(model.license.to_owned())
            .with_page(model.page.to_owned()),
        VoiceFile::new("NeMo-Speech.cpp 0.4.0", kit.program.bytes)
            .with_url(kit.program.url.clone())
            .with_license("Apache-2.0".to_owned())
            .with_page("https://github.com/NVIDIA/NeMo-Speech.cpp".to_owned()),
    ]
}
