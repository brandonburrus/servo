//! Voice input for an app on this machine. It belongs to this process and to no session.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_core::{ProjectConfigPolicy, plugin_config};
use servo_agent_plugin_sdk::protocol::rpc::{
    CancelVoice, InstallVoice, ReadVoice, RemoveVoice, StartVoice, StopVoice, VoiceEnded,
    VoiceLevel, VoiceProgress, VoiceState, VoiceText, VoiceWarned,
};
use servo_agent_plugin_sdk::{
    DictationEvent, EmptyResult, ErrorCode, Recording, RpcError, Warning,
};
use servo_agent_plugin_voice::{AppVoice, ID};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use super::workspaces::{Result, beside};
use super::{App, failure, refusal};
use crate::app;
use crate::verbs::Load;

pub(super) struct Voicing {
    /// Whether the app may use the microphone of this machine.
    is_local: Mutex<bool>,
    /// The program that listens.
    helper: Option<PathBuf>,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    voice: Option<Arc<AppVoice>>,
    recording: Option<UnboundedSender<End>>,
    installing: Option<Installing>,
}

struct Installing {
    far: VoiceProgress,
    /// Dropped or used, it stops the download.
    stop: oneshot::Sender<()>,
}

/// How the app ends a recording.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Stop,
    Cancel,
}

impl Voicing {
    pub(super) fn new(helper: Option<PathBuf>) -> Self {
        Self {
            is_local: Mutex::default(),
            helper,
            now: Mutex::default(),
        }
    }

    /// Take the app's word that its person is at this machine. Over SSH nobody is.
    pub(super) fn greet(&self, local: bool) {
        let local = local && std::env::var_os("SSH_CONNECTION").is_none();
        *self.is_local.lock().unwrap_or_else(PoisonError::into_inner) = local;
    }

    fn check(&self) -> Result<()> {
        match *self.is_local.lock().unwrap_or_else(PoisonError::into_inner) {
            true => Ok(()),
            false => Err(unavailable(
                "voice input is only for an app on this machine",
                "type the message instead",
            )),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, how: End) {
        // One that ended by itself a moment ago is ended.
        if let Some(recording) = &self.now().recording {
            let _ = recording.send(how);
        }
    }

    /// End a recording and a download, for an app that is gone.
    pub(super) fn end_all(&self) {
        self.end(End::Cancel);
        self.stop_installing();
    }

    fn stop_installing(&self) {
        let installing = self.now().installing.as_mut().map(|it| {
            let (spent, _) = oneshot::channel();
            std::mem::replace(&mut it.stop, spent)
        });
        if let Some(stop) = installing {
            let _ = stop.send(());
        }
    }
}

fn unavailable(problem: &str, hint: &str) -> RpcError {
    RpcError::of(ErrorCode::NotAvailable, problem, hint)
}

fn busy(problem: &str, hint: &str) -> RpcError {
    RpcError::of(ErrorCode::Busy, problem, hint)
}

impl App {
    /// Voice input as the owner has it now, or nothing when it is off.
    fn voice(&self) -> Result<Option<Arc<AppVoice>>> {
        self.voicing.check()?;
        let (sources, setup, plugins) = app::load_at(
            Some(&self.home),
            ProjectConfigPolicy::UserOnly,
            Load::Listing,
            self.projects.given(),
        )
        .map_err(|fail| failure(&fail))?;
        if !plugins.enabled().any(|manifest| manifest.id == ID) {
            return Ok(None);
        }
        let config = plugin_config(&setup.plugins, ID, &app::host_context(&sources));
        let mut now = self.voicing.now();
        let voice = AppVoice::of(now.voice.as_ref(), &config, self.voicing.helper.clone());
        let voice = voice.map_err(refusal)?;
        now.voice = Some(Arc::clone(&voice));
        Ok(Some(voice))
    }

    fn voice_that_is_on(&self) -> Result<Arc<AppVoice>> {
        self.voice()?.ok_or_else(|| {
            unavailable(
                "voice input is turned off",
                "run servo plugin enable voice, or set voice.disabled to false",
            )
        })
    }

    fn voice_state(&self) -> Result<VoiceState> {
        let Some(voice) = self.voice()? else {
            return Ok(VoiceState::Off);
        };
        if let Some(installing) = &self.voicing.now().installing {
            return Ok(VoiceState::Installing(installing.far));
        }
        Ok(voice.state())
    }

    /// Start listening, and give back what is said and how the app ends it.
    fn listen(&self) -> Result<(Arc<AppVoice>, Recording, UnboundedReceiver<End>)> {
        let voice = self.voice_that_is_on()?;
        match voice.state() {
            VoiceState::Ready(_) => {}
            VoiceState::InUse(_) => {
                return Err(unavailable(
                    "voice input is in use in another Servo",
                    "stop recording there; it is free again when that one closes, or after 5 \
                     minutes without a recording",
                ));
            }
            VoiceState::NotInstalled(_) => {
                return Err(unavailable(
                    "the voice model is not installed",
                    "download it with voice.install",
                ));
            }
            _ => {
                return Err(unavailable(
                    "there is no speech program for this machine",
                    "type the message instead",
                ));
            }
        }
        let mut now = self.voicing.now();
        if now.recording.is_some() {
            return Err(busy(
                "a recording is on",
                "stop it with voice.stop or voice.cancel",
            ));
        }
        let recording = voice.start().map_err(refusal)?;
        let (end, ended) = unbounded_channel();
        now.recording = Some(end);
        drop(now);
        Ok((voice, recording, ended))
    }

    /// Tell the app what is heard until the recording is over.
    async fn hear(
        &self,
        voice: Arc<AppVoice>,
        mut recording: Recording,
        mut ended: UnboundedReceiver<End>,
    ) {
        let mut problem = None;
        loop {
            tokio::select! {
                biased;
                Some(how) = ended.recv() => match how {
                    End::Stop => recording.stop(),
                    End::Cancel => break,
                },
                said = recording.next() => match said {
                    Some(DictationEvent::Partial(text)) => self.tell(&VoiceText::new("", text)),
                    Some(DictationEvent::Settled(text)) => self.tell(&VoiceText::new(text, "")),
                    Some(DictationEvent::Level(level)) => {
                        let level = VoiceLevel::new(level).with_loading(voice.is_loading());
                        self.tell(&level);
                    }
                    Some(DictationEvent::Warning(warning)) => {
                        self.tell(&VoiceWarned::new(warning));
                    }
                    Some(DictationEvent::Failed(why)) => problem = Some(why),
                    Some(_) => {}
                    None => break,
                },
            }
        }
        // Before the app hears of it, for it can start another at once.
        self.voicing.now().recording = None;
        self.tell(&VoiceEnded::new(problem));
    }
}

pub(super) async fn status(app: Arc<App>, _: ReadVoice) -> Result<VoiceState> {
    beside(move || app.voice_state()).await
}

pub(super) async fn install(app: Arc<App>, _: InstallVoice) -> Result<EmptyResult> {
    let looking = Arc::clone(&app);
    let voice = beside(move || looking.voice_that_is_on()).await?;
    let (stop, stopped) = oneshot::channel();
    {
        let mut now = app.voicing.now();
        if now.installing.is_some() {
            return Err(busy(
                "the voice model is being downloaded",
                "wait for it, or stop it with voice.cancel",
            ));
        }
        let far = VoiceProgress::default();
        now.installing = Some(Installing { far, stop });
    }
    let tell = |far: VoiceProgress| {
        if let Some(installing) = &mut app.voicing.now().installing {
            installing.far = far;
        }
        app.tell(&far);
    };
    let fetched = tokio::select! {
        fetched = voice.install(tell) => fetched,
        _ = stopped => Err(Warning::new(
            "the download of the voice model was stopped",
            "voice.install goes on from there",
        )),
    };
    app.voicing.now().installing = None;
    fetched
        .map(|()| EmptyResult::new())
        .map_err(|why| RpcError::of(ErrorCode::Other, why.message, why.hint))
}

pub(super) async fn remove(app: Arc<App>, _: RemoveVoice) -> Result<EmptyResult> {
    beside(move || {
        app.voicing.check()?;
        // Held until it is gone, so that nothing here starts to use it.
        let mut now = app.voicing.now();
        if now.recording.is_some() || now.installing.is_some() {
            return Err(busy(
                "voice input is being used or downloaded",
                "stop that with voice.cancel first",
            ));
        }
        // The helper, which has the model loaded, ends with it.
        now.voice = None;
        crate::voice_cmd::remove(&app.home).map_err(|fail| failure(&fail))?;
        Ok(EmptyResult::new())
    })
    .await
}

pub(super) async fn start(app: Arc<App>, _: StartVoice) -> Result<EmptyResult> {
    let listening = Arc::clone(&app);
    let (voice, recording, ended) = beside(move || listening.listen()).await?;
    let hearing = Arc::clone(&app);
    app.go_on_with(async move { hearing.hear(voice, recording, ended).await });
    Ok(EmptyResult::new())
}

pub(super) async fn stop(app: Arc<App>, _: StopVoice) -> Result<EmptyResult> {
    app.voicing.check()?;
    app.voicing.end(End::Stop);
    Ok(EmptyResult::new())
}

pub(super) async fn cancel(app: Arc<App>, _: CancelVoice) -> Result<EmptyResult> {
    app.voicing.check()?;
    app.voicing.end(End::Cancel);
    app.voicing.stop_installing();
    Ok(EmptyResult::new())
}
