//! The process that listens and recognizes, apart from the terminal.
//!
//! The model takes several hundred megabytes, and ending a process is the sure way to give
//! them back. It also keeps a crash in the sound system or the model away from the
//! terminal. Only text leaves it.

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::download::Store;
use crate::microphone::{Deaf, Microphone, Open};
use crate::models::Kit;
use crate::recognizer::{Given, Heard, Recipe, Recognizer, Speech};
use crate::settings::Language;
use crate::wire::{Order, Report};

/// The lock that a helper holds, for there is one microphone.
pub(crate) const IN_USE: &str = ".in-use";

/// Names the app that the system gives the microphone to, as terminals do.
pub(crate) const HOLDER: &str = "TERM_PROGRAM";

/// Servo's own app, by the name the system lists it under.
pub(crate) const APP: &str = "Servo";

/// How long it stays without a recording.
const IDLE: Duration = Duration::from_mins(5);

/// How often it says that it is there.
pub(crate) const PULSE: Duration = Duration::from_secs(1);

/// How long to wait for a helper that is about to end.
pub(crate) const TURN: Duration = Duration::from_secs(3);

/// How long at least between two times it says how loud it is.
const METER: Duration = Duration::from_millis(50);

/// How long every sample may be zero before the person is told.
const SILENCE_S: f64 = 3.0;

/// How far recognition may fall behind before the person is told, in seconds.
const BEHIND_S: f64 = 5.0;

/// How long recognition may say nothing once it has heard the end, past what it still has
/// to work through.
const SETTLING: Duration = Duration::from_secs(5);

/// Turns a recording into text.
pub(crate) trait Engine: Send {
    /// Have it running for `language`.
    fn ready(&mut self, language: Language) -> Result<Speech, String>;

    /// Whether it is still there.
    fn is_running(&mut self) -> bool;

    /// End it, so that the next recording starts another.
    fn end(&mut self);
}

/// NVIDIA's program, from the files that were downloaded.
struct Installed {
    store: Store,
    running: Option<(Language, Recognizer)>,
}

impl Engine for Installed {
    fn ready(&mut self, language: Language) -> Result<Speech, String> {
        if let Some((spoken, recognizer)) = &mut self.running
            && *spoken == language
            && recognizer.is_running()
        {
            return Ok(recognizer.speech());
        }
        self.running = None;
        let recipe: Recipe = Kit::of(language)
            .ok_or_else(|| "NVIDIA has no speech program for this machine".to_owned())?
            .recipe(&self.store, language);
        let recognizer = Recognizer::start(&recipe)?;
        let speech = recognizer.speech();
        self.running = Some((language, recognizer));
        Ok(speech)
    }

    fn is_running(&mut self) -> bool {
        self.running
            .as_mut()
            .is_some_and(|(_, recognizer)| recognizer.is_running())
    }

    fn end(&mut self) {
        self.running = None;
    }
}

/// Run the helper for the files in `dir`, until its input ends or it sat idle.
pub(crate) async fn run(dir: &Path) -> std::io::Result<()> {
    let store = Store::new(dir.to_owned());
    // Held until the process ends, however it does.
    let alone = tokio::time::timeout(TURN, store.lock(IN_USE))
        .await
        .ok()
        .and_then(Result::ok);
    let helper = Helper {
        microphone: &crate::microphone::Default,
        engine: Installed {
            store,
            running: None,
        },
        alone: alone.is_some(),
        idle: IDLE,
    };
    helper
        .serve(
            tokio::io::BufReader::new(tokio::io::stdin()),
            tokio::io::stdout(),
        )
        .await
}

pub(crate) struct Helper<'a, E> {
    pub(crate) microphone: &'a dyn Microphone,
    pub(crate) engine: E,
    /// Whether no other terminal's helper is running.
    pub(crate) alone: bool,
    pub(crate) idle: Duration,
}

/// How a recording ends early.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Stop,
    Cancel,
}

impl<E: Engine> Helper<'_, E> {
    pub(crate) async fn serve(
        mut self,
        orders: impl AsyncBufRead + Unpin,
        mut out: impl AsyncWrite + Unpin,
    ) -> std::io::Result<()> {
        let (say, mut said) = unbounded_channel::<Report>();
        let write = async {
            while let Some(report) = said.recv().await {
                put(&mut out, &report).await?;
            }
            Ok(())
        };
        let pulse = async {
            let mut beat = tokio::time::interval(PULSE);
            loop {
                beat.tick().await;
                if say.send(Report::Alive).is_err() {
                    return;
                }
            }
        };
        let over = tokio::select! {
            written = write => return written,
            () = pulse => Ok(()),
            read = self.obey(orders, say.clone()) => read,
        };
        // What it said last, if the other end is still there to read it.
        while let Ok(report) = said.try_recv() {
            put(&mut out, &report).await?;
        }
        over
    }

    /// Do what is asked until nothing more can be.
    async fn obey(
        &mut self,
        orders: impl AsyncBufRead + Unpin,
        say: UnboundedSender<Report>,
    ) -> std::io::Result<()> {
        let alone = self.alone;
        let mut orders = orders.lines();
        // The `Start` of the recording to do next.
        let mut next = None;
        loop {
            if next.is_none() {
                let Ok(line) = tokio::time::timeout(self.idle, orders.next_line()).await else {
                    return Ok(());
                };
                let Some(line) = line? else {
                    return Ok(());
                };
                if let Ok(order) = serde_json::from_str(&line) {
                    keep(&mut next, order, &say);
                }
            }
            let Some(Order::Start {
                recording,
                language,
                limit_s,
                levels,
            }) = next.take()
            else {
                continue;
            };
            let (end, ended) = unbounded_channel();
            let wanted = Wanted {
                recording,
                language: Language::parse(&language).unwrap_or_default(),
                limit: Duration::from_secs(limit_s),
                levels,
                say: &say,
            };
            let record = self.record(wanted, ended);
            tokio::pin!(record);
            loop {
                tokio::select! {
                    () = &mut record => break,
                    line = orders.next_line() => {
                        let Some(line) = line? else {
                            return Ok(());
                        };
                        match serde_json::from_str(&line) {
                            Ok(Order::Stop { recording: asked }) if asked == recording => {
                                let _ = end.send(End::Stop);
                            }
                            Ok(Order::Cancel { recording: asked }) if asked == recording => {
                                let _ = end.send(End::Cancel);
                            }
                            Ok(order) => keep(&mut next, order, &say),
                            Err(_) => {}
                        }
                    }
                }
            }
            if !alone && next.is_none() {
                // The next one asked for may find the other terminal gone.
                return Ok(());
            }
        }
    }

    async fn record(
        &mut self,
        wanted: Wanted<'_>,
        ended: tokio::sync::mpsc::UnboundedReceiver<End>,
    ) {
        let recording = wanted.recording;
        let say = wanted.say;
        let report = match self.listen(wanted, ended).await {
            Ok(()) => Report::Over { recording },
            Err((message, hint)) => {
                // It may be what is wrong, so the next recording starts it again.
                self.engine.end();
                Report::Failed {
                    recording,
                    message,
                    hint,
                }
            }
        };
        let _ = say.send(report);
    }

    async fn listen(
        &mut self,
        wanted: Wanted<'_>,
        mut ended: tokio::sync::mpsc::UnboundedReceiver<End>,
    ) -> Result<(), (String, String)> {
        let Wanted {
            recording,
            language,
            limit,
            levels,
            say,
        } = wanted;
        if !self.alone {
            return Err((
                "Voice input is in use in another terminal".to_owned(),
                "stop recording there; it is free again when that terminal closes, or after 5 \
                 minutes without a recording"
                    .to_owned(),
            ));
        }
        // First, so that nothing said while the model loads is lost.
        let Open {
            rate,
            mut samples,
            on,
        } = self.microphone.open().map_err(deaf)?;
        let mut on = Some(on);
        let speech = self.engine.ready(language).map_err(broken)?;
        let (give, given) = unbounded_channel();
        let (hear, mut heard) = unbounded_channel();
        let recognize = speech.listen(rate, given, hear);
        tokio::pin!(recognize);

        let mut progress = Progress::new(rate);
        let mut loudness = levels.then(Loudness::default);
        let limit = tokio::time::sleep(limit);
        tokio::pin!(limit);
        let mut check = tokio::time::interval(Duration::from_millis(250));
        let warn = |message: String, hint: String| {
            let _ = say.send(Report::Warning {
                recording,
                message,
                hint,
            });
        };
        let pass_on = |progress: &mut Progress, what: Heard| {
            if what == Heard::Ready {
                let _ = say.send(Report::Ready { recording });
            }
            if let Some((text, settled)) = progress.heard(what) {
                let _ = say.send(match settled {
                    true => Report::Settled { recording, text },
                    false => Report::Partial { recording, text },
                });
            }
        };
        loop {
            tokio::select! {
                biased;
                Some(end) = ended.recv() => match end {
                    End::Cancel => {
                        // What it still works on would only hold up the next recording.
                        return Ok(());
                    }
                    End::Stop => on = None,
                },
                () = &mut limit, if on.is_some() => {
                    on = None;
                    warn(
                        "Recording stopped at its time limit".to_owned(),
                        "press the key again to go on, or raise voice.max_recording_s".to_owned(),
                    );
                }
                chunk = samples.recv(), if !progress.done => match chunk {
                    Some(chunk) => {
                        if progress.took(&chunk) {
                            let (message, hint) = silent();
                            warn(message, hint);
                        }
                        if let Some(level) = loudness.as_mut().and_then(|it| it.took(&chunk)) {
                            let _ = say.send(Report::Level { recording, level });
                        }
                        let _ = give.send(Given::Samples(chunk));
                    }
                    None => {
                        // Nothing here turned it off, so it went away by itself.
                        if on.take().is_some() {
                            if progress.taken == 0 {
                                return Err(deaf(Deaf::NoMicrophone));
                            }
                            let (message, hint) = gone();
                            warn(message, hint);
                        }
                        progress.done = true;
                        progress.moved = Instant::now();
                        let _ = give.send(Given::End);
                    }
                },
                Some(what) = heard.recv() => {
                    pass_on(&mut progress, what);
                    if progress.falls_behind() {
                        warn(
                            "Recognition is falling behind what you say".to_owned(),
                            "keep talking or stop; the text catches up".to_owned(),
                        );
                    }
                }
                over = &mut recognize => {
                    // It can say its last words and end at once.
                    while let Ok(what) = heard.try_recv() {
                        pass_on(&mut progress, what);
                    }
                    return over.map_err(broken);
                }
                _ = check.tick() => {
                    if !self.engine.is_running() {
                        return Err(broken("it ended".to_owned()));
                    }
                    if progress.is_stuck() {
                        return Err(broken("it stopped answering".to_owned()));
                    }
                }
            }
        }
    }
}

/// Keep a `Start` for when the recording that runs has ended. A `Stop` or `Cancel` of a
/// recording that does not run drops the `Start` kept for it, and is answered with `Over`,
/// as is a `Start` that another replaces.
fn keep(next: &mut Option<Order>, order: Order, say: &UnboundedSender<Report>) {
    let over = match order {
        Order::Start { .. } => match next.replace(order) {
            Some(Order::Start { recording, .. }) => recording,
            _ => return,
        },
        Order::Stop { recording } | Order::Cancel { recording } => {
            next.take_if(
                |kept| matches!(kept, Order::Start { recording: of, .. } if *of == recording),
            );
            recording
        }
    };
    let _ = say.send(Report::Over { recording: over });
}

async fn put(out: &mut (impl AsyncWrite + Unpin), report: &Report) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(report)?;
    line.push(b'\n');
    out.write_all(&line).await?;
    out.flush().await
}

struct Wanted<'a> {
    recording: u64,
    language: Language,
    limit: Duration,
    levels: bool,
    say: &'a UnboundedSender<Report>,
}

/// How loud it is, for a meter that somebody looks at.
#[derive(Default)]
struct Loudness {
    /// The loudest since it was last said.
    peak: u8,
    said: Option<Instant>,
}

impl Loudness {
    /// Hear `chunk`, and give back the level when it is time to say it.
    fn took(&mut self, chunk: &[i16]) -> Option<u8> {
        self.peak = self.peak.max(level(chunk));
        if self.said.is_some_and(|said| said.elapsed() < METER) {
            return None;
        }
        self.said = Some(Instant::now());
        Some(std::mem::take(&mut self.peak))
    }
}

/// How loud `samples` are: 0 for 60 dB below the loudest there can be, and 100 for that.
fn level(samples: &[i16]) -> u8 {
    let Ok(count) = u32::try_from(samples.len()) else {
        return 0;
    };
    let squares: f64 = samples.iter().map(|&one| f64::from(one).powi(2)).sum();
    let power = squares / f64::from(count.max(1)) / f64::from(i16::MIN).powi(2);
    let above = (power.log10() * 10.0 + 60.0).clamp(0.0, 60.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is from 0 to 100"
    )]
    let level = (above / 0.6).round() as u8;
    level
}

/// How much was heard, and how much of that was recognized.
struct Progress {
    rate: u32,
    taken: u64,
    /// Whether every sample was zero, until the person was told.
    silent: bool,
    /// Whether the microphone is off, and everything it heard was passed on.
    done: bool,
    ready_at: Option<Instant>,
    /// When recognition last said something, or was given the end.
    moved: Instant,
    recognized_s: f64,
    told: bool,
    /// Whether something settled, which parts the next words from it.
    settled: bool,
}

impl Progress {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            taken: 0,
            silent: true,
            done: false,
            ready_at: None,
            moved: Instant::now(),
            recognized_s: 0.0,
            told: false,
            settled: false,
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a recording is far shorter than 2^52 samples"
    )]
    fn taken_s(&self) -> f64 {
        self.taken as f64 / f64::from(self.rate.max(1))
    }

    /// Count `chunk`. Says whether there was only silence for too long, once.
    fn took(&mut self, chunk: &[i16]) -> bool {
        self.taken += chunk.len() as u64;
        // A microphone in a quiet room is not this quiet: something gives zeros.
        self.silent = self.silent && chunk.iter().all(|&sample| sample == 0);
        let tell = self.silent && self.taken_s() >= SILENCE_S;
        if tell {
            self.silent = false;
        }
        tell
    }

    /// The text to show, and whether it is settled.
    fn heard(&mut self, what: Heard) -> Option<(String, bool)> {
        self.moved = Instant::now();
        let (text, until_s, settled) = match what {
            Heard::Ready => {
                self.ready_at = Some(self.moved);
                return None;
            }
            Heard::Partial { text, until_s } => (text, until_s, false),
            Heard::Settled { text, until_s } => (text, until_s, true),
        };
        self.recognized_s = self.recognized_s.max(until_s);
        let text = match self.settled && !text.is_empty() {
            true => format!(" {text}"),
            false => text,
        };
        self.settled |= settled && !text.is_empty();
        Some((text, settled))
    }

    /// Whether recognition cannot keep up, once. What was said while the model loaded is
    /// given time to be caught up with.
    fn falls_behind(&mut self) -> bool {
        let behind = !self.told
            && !self.done
            && self.ready_at.is_some_and(|at| at.elapsed() > 2 * SETTLING)
            && self.taken_s() - self.recognized_s > BEHIND_S;
        self.told |= behind;
        behind
    }

    /// Whether recognition has been given everything, and has said nothing for longer than
    /// the rest of it takes to work through.
    fn is_stuck(&self) -> bool {
        let rest = (self.taken_s() - self.recognized_s).clamp(0.0, 60.0);
        self.done
            && self.ready_at.is_some()
            && self.moved.elapsed() > SETTLING + Duration::from_secs_f64(rest)
    }
}

fn deaf(why: Deaf) -> (String, String) {
    match why {
        Deaf::NoMicrophone => (
            "There is no microphone to listen to".to_owned(),
            match std::env::var(HOLDER).as_deref() {
                Ok(APP) => "connect one to this computer",
                _ => {
                    "connect one to the machine this terminal runs on; a terminal over SSH \
                     cannot use yours"
                }
            }
            .to_owned(),
        ),
        Deaf::Failed(why) => (
            format!("The microphone could not be opened: {why}"),
            match cfg!(target_os = "macos") {
                true => "check the input device in System Settings, under Sound",
                false => {
                    "install parecord (pulseaudio-utils) or arecord (alsa-utils), and check \
                     that a microphone is connected"
                }
            }
            .to_owned(),
        ),
    }
}

fn broken(why: String) -> (String, String) {
    let why = match why.is_empty() {
        true => "it gave no reason".to_owned(),
        false => why,
    };
    (
        format!("The speech program could not go on: {why}"),
        "press the key again; if it keeps failing, run servo voice rm and set voice input up \
         again"
            .to_owned(),
    )
}

/// What is said when the microphone stops during a recording.
fn gone() -> (String, String) {
    (
        "The microphone stopped during the recording".to_owned(),
        "check that it is still connected, then press the key to record again".to_owned(),
    )
}

/// What is said when the microphone gives nothing but zeros.
fn silent() -> (String, String) {
    let hint = match cfg!(target_os = "macos") {
        true => format!(
            "allow {} to use the microphone in System Settings, under Privacy & Security, then \
             open it again",
            terminal(std::env::var(HOLDER).ok().as_deref())
        ),
        false => "check that the microphone is not muted, and is the default input".to_owned(),
    };
    ("The microphone hears only silence".to_owned(), hint)
}

/// The app that holds the microphone permission, by the name macOS lists it under.
pub(crate) fn terminal(program: Option<&str>) -> String {
    match program {
        Some("Apple_Terminal") => "Terminal".to_owned(),
        Some("iTerm.app") => "iTerm".to_owned(),
        Some("ghostty") => "Ghostty".to_owned(),
        Some("vscode") => "Visual Studio Code".to_owned(),
        Some("WarpTerminal") => "Warp".to_owned(),
        Some(other @ ("WezTerm" | APP)) => other.to_owned(),
        _ => "your terminal app".to_owned(),
    }
}

#[cfg(test)]
mod tests;
