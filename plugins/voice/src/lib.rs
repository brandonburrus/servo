//! Voice input: speech becomes editable text in the prompt field, on this machine.

mod app;
mod command;
mod download;
#[cfg(test)]
mod fake;
mod helper;
mod microphone;
mod models;
mod recognizer;
mod settings;
mod setup;
mod source;
mod wire;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Dictation, HelpTopic, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result,
    SlashCommandOptions,
};

pub use app::AppVoice;

use command::VoiceCommand;
use models::Kit;
use settings::Settings;
use setup::{ModelStatus, Setup};
use source::{Launch, Voice};

/// The plugin id, which is also its config entry.
pub const ID: &str = "voice";

/// The name `servo` starts itself under to be the helper process.
pub const HELPER_NAME: &str = "servo-voice";

/// No project turns to a language, or a way to record, that the person did not choose.
static NARROW: [NarrowRule; 3] = [
    NarrowRule::user_only("language"),
    NarrowRule::user_only("record"),
    NarrowRule::user_only("max_recording_s"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(VoicePlugin)
}

/// Where the downloads are, under Servo's home.
#[must_use]
pub fn models_dir(servo_home: &Path) -> PathBuf {
    servo_home.join("models").join("voice")
}

/// Be the helper process: listen and recognize for the terminal at the other end of
/// standard input and output, until it goes or five minutes pass without a recording.
///
/// # Errors
///
/// Standard input or output failed.
pub async fn listen(servo_home: &Path) -> std::io::Result<()> {
    helper::run(&models_dir(servo_home)).await
}

/// Delete everything that was downloaded, and say how many bytes that was.
///
/// # Errors
///
/// Something could not be deleted, a download runs, which is
/// [`WouldBlock`](std::io::ErrorKind::WouldBlock), or a helper has the files in use, which is
/// [`ResourceBusy`](std::io::ErrorKind::ResourceBusy).
pub fn remove(servo_home: &Path) -> std::io::Result<u64> {
    download::Store::new(models_dir(servo_home)).remove()
}

#[derive(Clone, Copy, Debug, Default)]
struct VoicePlugin;

#[async_trait::async_trait]
impl Plugin for VoicePlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, env!("CARGO_PKG_VERSION"), "Lets you speak a message.")
            .with_narrow(&NARROW)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        let (setup, launch) = parts(settings, config, std::env::current_exe().ok());
        // The microphone, the model, and the field are the terminal's, and a session can be in
        // a process of its own that has none of them.
        registry.slash_command_with(
            Arc::new(VoiceCommand(Arc::clone(&setup))),
            SlashCommandOptions::new()
                .topic(HelpTopic::Conversation)
                .for_surface(),
        );
        registry.status(Arc::new(ModelStatus(Arc::clone(&setup))));
        registry.service::<dyn Dictation>(Arc::new(Voice::new(setup, launch)));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

/// The files that `settings` need, and how to start `helper`, in the home of `config`.
fn parts(
    settings: Settings,
    config: &PluginConfig,
    helper: Option<PathBuf>,
) -> (Arc<Setup>, Option<Launch>) {
    let home = config.host().servo_home().map(Path::to_owned);
    // A host without a home has nowhere to keep the model.
    let kit = home.as_ref().and_then(|_| Kit::of(settings.language));
    let dir = home.as_deref().map(models_dir).unwrap_or_default();
    let launch = home.zip(helper).map(|(servo_home, program)| Launch {
        program,
        args: Vec::new(),
        servo_home,
        holder: None,
    });
    (Arc::new(Setup::new(settings, kit, dir)), launch)
}

#[cfg(test)]
mod tests;
