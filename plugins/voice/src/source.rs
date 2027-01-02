//! The terminal's side: a recording is asked of the helper process, which is started when
//! it is needed.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::stream;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use servo_agent_plugin_sdk::{
    Dictation, DictationEvent, Error, RecordMode, Recording, Result, Warning,
};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use crate::setup::Setup;
use crate::wire::{Order, Report};

/// How long a helper may say nothing. It says every second that it is there.
const STUCK: Duration = Duration::from_secs(5);

/// How long a helper may take to end once nobody needs it.
const LEAVE: Duration = Duration::from_secs(2);

/// How to start a helper.
#[derive(Clone, Debug)]
pub(crate) struct Launch {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<OsString>,
    pub(crate) servo_home: PathBuf,
    /// The app that holds the microphone permission, when it is not the terminal that the
    /// environment names.
    pub(crate) holder: Option<&'static str>,
}

impl Launch {
    pub(crate) fn held_by(mut self, app: &'static str) -> Self {
        self.holder = Some(app);
        self
    }
}

/// The source of spoken text that the terminal listens through.
pub(crate) struct Voice {
    setup: Arc<Setup>,
    launch: Option<Launch>,
    /// Where recordings are asked for, while a helper is there to do them.
    helper: Mutex<Option<UnboundedSender<Asked>>>,
    /// Whether a helper runs, which holds the microphone's place for this process.
    running: Arc<AtomicBool>,
    /// Whether to be told how loud it is.
    levels: bool,
}

/// A recording the terminal asked for.
struct Asked {
    said: UnboundedSender<DictationEvent>,
    stop: oneshot::Receiver<()>,
    levels: bool,
}

impl Voice {
    pub(crate) fn new(setup: Arc<Setup>, launch: Option<Launch>) -> Self {
        Self {
            setup,
            launch,
            helper: Mutex::default(),
            running: Arc::default(),
            levels: false,
        }
    }

    /// The same source, which says how loud it is.
    pub(crate) fn with_levels(mut self) -> Self {
        self.levels = true;
        self
    }

    /// Whether a helper of this one runs.
    pub(crate) fn has_helper(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
}

impl Dictation for Voice {
    fn id(&self) -> &'static str {
        "voice"
    }

    fn record_mode(&self) -> RecordMode {
        self.setup.settings.record
    }

    fn setup(&self) -> Option<String> {
        // Without a program for this machine there is nothing to set up, and starting says so.
        (self.setup.kit.is_some() && !self.setup.is_ready()).then(|| "/voice".to_owned())
    }

    fn start(&self) -> Result<Recording> {
        let launch = match &self.launch {
            Some(launch) if self.setup.kit.is_some() => launch,
            _ => return Err(Error::Invalid(crate::setup::NO_PROGRAM.to_owned())),
        };
        let (said, events) = unbounded_channel();
        let (stop, stopped) = oneshot::channel();
        let asked = Asked {
            said,
            stop: stopped,
            levels: self.levels,
        };
        let mut helper = self.helper.lock().unwrap_or_else(PoisonError::into_inner);
        let refused = match &*helper {
            Some(ask) => ask.send(asked).err().map(|refused| refused.0),
            None => Some(asked),
        };
        if let Some(asked) = refused {
            let (ask, asks) = unbounded_channel();
            // The other end is right here.
            let _ = ask.send(asked);
            let running = Arc::clone(&self.running);
            tokio::spawn(attend(
                launch.clone(),
                Arc::clone(&self.setup),
                running,
                asks,
            ));
            *helper = Some(ask);
        }
        let events = stream::unfold(events, |mut events| async move {
            events.recv().await.map(|event| (event, events))
        });
        Ok(Recording::new(Box::pin(events), move || {
            let _ = stop.send(());
        }))
    }
}

/// Have a helper do what is asked, one recording after another. A helper that sat idle has
/// ended by itself, and the next recording starts another.
async fn attend(
    launch: Launch,
    setup: Arc<Setup>,
    running: Arc<AtomicBool>,
    mut asks: UnboundedReceiver<Asked>,
) {
    while let Some(asked) = asks.recv().await {
        let mut helper = match Helper::start(&launch) {
            Ok(helper) => helper,
            Err(error) => {
                fail(&asked.said, format!("Voice input could not start: {error}"));
                continue;
            }
        };
        running.store(true, Ordering::Relaxed);
        let mut next = Some(asked);
        while let Some(asked) = next.take() {
            setup.set_loading(true);
            let recorded = helper.record(asked, &setup).await;
            setup.set_loading(false);
            if let Err(why) = recorded {
                helper.kill();
                fail(&why.said, why.message);
                break;
            }
            next = tokio::select! {
                asked = asks.recv() => match asked {
                    Some(asked) => Some(asked),
                    // The terminal, or this configuration of it, is gone.
                    None => return helper.leave().await,
                },
                // It sat idle, or it is stuck.
                () = helper.ended() => None,
            };
        }
        helper.leave().await;
        running.store(false, Ordering::Relaxed);
    }
}

fn fail(said: &UnboundedSender<DictationEvent>, message: String) {
    let _ = said.send(DictationEvent::Failed(Warning::new(
        message,
        "press the key to record again",
    )));
}

struct Helper {
    child: tokio::process::Child,
    orders: tokio::process::ChildStdin,
    reports: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    recording: u64,
}

/// Why a recording was cut short, and whom to tell.
struct CutShort {
    said: UnboundedSender<DictationEvent>,
    message: String,
}

impl Helper {
    fn start(launch: &Launch) -> std::io::Result<Self> {
        let mut command = Command::new(&launch.program);
        if let Some(holder) = launch.holder {
            command.env(crate::helper::HOLDER, holder);
        }
        let mut child = command
            .arg0(crate::HELPER_NAME)
            .args(&launch.args)
            .env("SERVO_HOME", &launch.servo_home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // Ctrl-C in the terminal is not for it, and what it starts ends with it.
            .process_group(0)
            .spawn()?;
        let (Some(orders), Some(reports)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::Error::other("it has no input or output"));
        };
        Ok(Self {
            child,
            orders,
            reports: BufReader::new(reports).lines(),
            recording: 0,
        })
    }

    /// The next thing it says, or `None` once it ended or is stuck.
    async fn report(&mut self) -> std::result::Result<Report, &'static str> {
        match tokio::time::timeout(STUCK, self.reports.next_line()).await {
            Err(_) => Err("Voice input stopped answering"),
            Ok(Ok(Some(line))) => {
                serde_json::from_str(&line).map_err(|_| "Voice input stopped unexpectedly")
            }
            Ok(_) => Err("Voice input stopped unexpectedly"),
        }
    }

    async fn order(&mut self, order: &Order) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(order)?;
        line.push(b'\n');
        self.orders.write_all(&line).await?;
        self.orders.flush().await
    }

    async fn record(&mut self, asked: Asked, setup: &Setup) -> std::result::Result<(), CutShort> {
        let Asked {
            said,
            mut stop,
            levels,
        } = asked;
        self.recording += 1;
        let recording = self.recording;
        let start = Order::Start {
            recording,
            language: setup.settings.language.name().to_owned(),
            limit_s: setup.settings.max_recording_s,
            levels,
        };
        let mut sent = self.order(&start).await;
        let mut stopping = false;
        loop {
            if let Err(error) = sent {
                return Err(CutShort {
                    said,
                    message: format!("Voice input stopped unexpectedly: {error}"),
                });
            }
            sent = Ok(());
            tokio::select! {
                () = said.closed() => {
                    // Nobody listens any more, and a helper that is gone needs no telling.
                    let _ = self.order(&Order::Cancel { recording }).await;
                    return Ok(());
                }
                asked = &mut stop, if !stopping => {
                    stopping = true;
                    // Dropped with the recording, it asks for nothing: `said` tells of that.
                    if asked.is_ok() {
                        sent = self.order(&Order::Stop { recording }).await;
                    }
                }
                report = self.report() => {
                    let report = match report {
                        Ok(report) => report,
                        Err(message) => {
                            return Err(CutShort { said, message: message.to_owned() });
                        }
                    };
                    // What is left of one that was cancelled is nobody's.
                    if report.recording() != Some(recording) {
                        continue;
                    }
                    let event = match report {
                        Report::Ready { .. } => {
                            setup.set_loading(false);
                            continue;
                        }
                        Report::Partial { text, .. } => DictationEvent::Partial(text),
                        Report::Settled { text, .. } => DictationEvent::Settled(text),
                        Report::Level { level, .. } => DictationEvent::Level(level),
                        Report::Warning { message, hint, .. } => {
                            DictationEvent::Warning(Warning::new(message, hint))
                        }
                        Report::Failed { message, hint, .. } => {
                            let _ = said.send(DictationEvent::Failed(Warning::new(message, hint)));
                            return Ok(());
                        }
                        Report::Alive | Report::Over { .. } => return Ok(()),
                    };
                    let _ = said.send(event);
                }
            }
        }
    }

    /// Resolves once it has ended, or says nothing.
    async fn ended(&mut self) {
        while self.report().await.is_ok() {}
    }

    /// Let it end by itself, which it does when nothing more can be asked of it.
    async fn leave(mut self) {
        drop(self.orders);
        if tokio::time::timeout(LEAVE, self.child.wait())
            .await
            .is_err()
        {
            kill(&self.child);
        }
    }

    fn kill(&self) {
        kill(&self.child);
    }
}

/// End the helper and what it started.
fn kill(child: &tokio::process::Child) {
    if let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) {
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

#[cfg(test)]
mod tests;
