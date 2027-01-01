//! `/voice`: records, and asks for the download the first time.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, NoticeKind, PickItem, Result, SessionHandle,
    SlashCommand, Warning,
};

use crate::download::FetchError;
use crate::models::Kit;
use crate::setup::{NO_PROGRAM, Setup};

pub(crate) struct VoiceCommand(pub(crate) Arc<Setup>);

#[async_trait::async_trait]
impl SlashCommand for VoiceCommand {
    fn name(&self) -> &'static str {
        "voice"
    }

    fn summary(&self) -> &'static str {
        "Speak into the prompt field, or stop"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Starting the microphone")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &'static str {
        "Starts recording, or stops the recording that is on. What you say appears in the \
         prompt field, and nothing is sent until you press Enter.\n\nSpeech is recognized on \
         this machine and audio never leaves it. The first time, Servo asks before it \
         downloads the model. The first recording takes a few seconds to show words, while the \
         model loads."
    }

    fn echoed(&self) -> bool {
        false
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            return Err(Error::Invalid("/voice takes no arguments".to_owned()));
        }
        let setup = &self.0;
        let Some(kit) = &setup.kit else {
            return Err(Error::Invalid(NO_PROGRAM.to_owned()));
        };
        if let Some(percent) = setup.percent() {
            services.notice(
                NoticeKind::Feedback,
                &format!("The voice model is still downloading, {percent}% is here"),
            );
            return Ok(());
        }
        if setup.is_ready() {
            return services.dictate();
        }
        if let Some(error) = setup.take_failure() {
            services.warn(&said(&error));
        }
        services.print(&offer(kit, cfg!(target_os = "macos")));
        let answer = services
            .pick(
                "Download the voice model?",
                vec![
                    PickItem::new(format!("Download {} MB", megabytes(kit.bytes()))),
                    PickItem::new("Not now"),
                ],
            )
            .await?;
        if answer == Some(0) {
            setup.fetch();
        } else {
            services.notice(
                NoticeKind::Feedback,
                "Voice input stays off. Run /voice to set it up later",
            );
        }
        Ok(())
    }
}

/// What the person agrees to.
fn offer(kit: &Kit, macos: bool) -> String {
    let mut offer = format!(
        "Voice input turns speech into text on this machine. Audio is never stored or sent. \
         It needs two downloads, once:\n\n\
         - The model {}, {} MB, under the {}: {}\n\
         - NVIDIA's program that runs it, NeMo-Speech.cpp 0.4.0, {} MB, under Apache-2.0: \
         https://github.com/NVIDIA/NeMo-Speech.cpp\n",
        kit.model.name,
        megabytes(kit.model.file.bytes),
        kit.model.license,
        kit.model.page,
        megabytes(kit.program.bytes),
    );
    if macos {
        offer.push_str(
            "\nmacOS gives the microphone to your terminal app, and so to everything that runs \
             in it. Commands in the sandbox cannot record. A command that runs outside it, a \
             hook, or an MCP server may be able to.\n",
        );
    }
    offer
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

pub(crate) fn said(error: &FetchError) -> Warning {
    let (why, hint) = match error {
        FetchError::Network(why) => (
            why.clone(),
            "check the network, then choose Download again; it goes on from where it stopped",
        ),
        FetchError::Refused(status) => (
            format!("the server answered {status}"),
            "check that a proxy or firewall lets huggingface.co and github.com through, then \
             choose Download again",
        ),
        FetchError::Changed(name) => (
            format!("{name} is not the file Servo was built for, and was deleted"),
            "choose Download again; if it happens again, update Servo",
        ),
        FetchError::Disk(error) => (
            error.to_string(),
            "make room in, or access to, the models folder of Servo's home, then choose \
             Download again",
        ),
    };
    Warning::new(format!("The voice model is not installed: {why}"), hint)
}

#[cfg(test)]
mod tests;
