use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::fake::Program;

/// A microphone a test speaks into. Turning it off ends what is heard, as a real one does.
#[derive(Default)]
struct Mouth {
    say: Arc<Mutex<Option<UnboundedSender<Vec<i16>>>>>,
    missing: bool,
}

struct Switch(Arc<Mutex<Option<UnboundedSender<Vec<i16>>>>>);

impl Drop for Switch {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

impl Microphone for Mouth {
    fn open(&self) -> Result<Open, Deaf> {
        if self.missing {
            return Err(Deaf::NoMicrophone);
        }
        let (say, samples): (_, UnboundedReceiver<_>) = unbounded_channel();
        *self.say.lock().unwrap() = Some(say);
        Ok(Open {
            rate: 16_000,
            samples,
            on: Box::new(Switch(Arc::clone(&self.say))),
        })
    }
}

impl Mouth {
    fn is_on(&self) -> bool {
        self.say.lock().unwrap().is_some()
    }

    async fn say(&self, samples: Vec<i16>) {
        while !self.is_on() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let _ = self.say.lock().unwrap().as_ref().unwrap().send(samples);
    }
}

struct Ready {
    speech: Speech,
    runs: bool,
    ended: Arc<AtomicUsize>,
}

impl Engine for Ready {
    fn ready(&mut self, _language: Language) -> Result<Speech, String> {
        Ok(self.speech.clone())
    }

    fn is_running(&mut self) -> bool {
        self.runs
    }

    fn end(&mut self) {
        self.ended.fetch_add(1, Ordering::Relaxed);
    }
}

/// The terminal's end of a helper that runs in this process.
struct Terminal {
    orders: WriteHalf<DuplexStream>,
    reports: tokio::io::Lines<tokio::io::BufReader<ReadHalf<DuplexStream>>>,
    helper: tokio::task::JoinHandle<std::io::Result<()>>,
    mouth: Arc<Mouth>,
    ended: Arc<AtomicUsize>,
}

struct Case {
    mouth: Mouth,
    runs: bool,
    alone: bool,
    idle: Duration,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            mouth: Mouth::default(),
            runs: true,
            alone: true,
            idle: Duration::from_secs(60),
        }
    }
}

impl Terminal {
    async fn with(program: &Program, case: Case) -> Self {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (reports, orders) = tokio::io::split(ours);
        let (theirs_in, theirs_out) = tokio::io::split(theirs);
        let mouth = Arc::new(case.mouth);
        let ended = Arc::new(AtomicUsize::new(0));
        let engine = Ready {
            speech: program.up(None).await,
            runs: case.runs,
            ended: Arc::clone(&ended),
        };
        let microphone = Arc::clone(&mouth);
        let helper = tokio::spawn(async move {
            Helper {
                microphone: &*microphone,
                engine,
                alone: case.alone,
                idle: case.idle,
            }
            .serve(tokio::io::BufReader::new(theirs_in), theirs_out)
            .await
        });
        Self {
            orders,
            reports: tokio::io::BufReader::new(reports).lines(),
            helper,
            mouth,
            ended,
        }
    }

    async fn order(&mut self, order: &Order) {
        let line = format!("{}\n", serde_json::to_string(order).unwrap());
        self.orders.write_all(line.as_bytes()).await.unwrap();
    }

    async fn start(&mut self, limit_s: u64) {
        self.order(&start(1, limit_s)).await;
    }

    /// The next thing it says about a recording.
    async fn report(&mut self) -> Report {
        loop {
            let line = self.reports.next_line().await.unwrap().expect("a report");
            match serde_json::from_str(&line).unwrap() {
                Report::Alive | Report::Ready { .. } => {}
                report => return report,
            }
        }
    }
}

fn start(recording: u64, limit_s: u64) -> Order {
    Order::Start {
        recording,
        language: "en".to_owned(),
        limit_s,
        levels: false,
    }
}

fn settled(text: &str) -> Report {
    Report::Settled {
        recording: 1,
        text: text.to_owned(),
    }
}

fn partial(text: &str) -> Report {
    Report::Partial {
        recording: 1,
        text: text.to_owned(),
    }
}

fn message(report: &Report) -> &str {
    match report {
        Report::Warning { message, .. } | Report::Failed { message, .. } => message,
        other => panic!("not a message: {other:?}"),
    }
}

const OVER: Report = Report::Over { recording: 1 };

#[tokio::test]
async fn words_arrive_while_speaking_and_stopping_settles_the_last_ones() {
    let program = Program::hearing(&["Add", "it.", "Now"]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    for _ in 0..3 {
        terminal.mouth.say(vec![7; 160]).await;
    }
    assert_eq!(terminal.report().await, partial("Add"));
    assert_eq!(terminal.report().await, settled("Add it."));
    assert_eq!(terminal.report().await, partial(" Now"), "it follows");
    assert!(terminal.mouth.is_on());
    terminal.order(&Order::Stop { recording: 1 }).await;
    assert_eq!(terminal.report().await, settled(" Now"));
    assert_eq!(terminal.report().await, OVER);
    assert!(!terminal.mouth.is_on(), "the microphone is off");
    assert_eq!(
        terminal.ended.load(Ordering::Relaxed),
        0,
        "kept for the next"
    );
}

#[tokio::test]
async fn what_is_said_and_ended_while_the_model_loads_is_recognized_once_it_has() {
    let program = Program {
        loads: Duration::from_millis(400),
        ..Program::hearing(&["Add", "it", "now"])
    };
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    for _ in 0..3 {
        terminal.mouth.say(vec![7; 160]).await;
    }
    terminal.order(&Order::Stop { recording: 1 }).await;
    while terminal.mouth.is_on() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(program.got().is_empty(), "it still loads");
    assert_eq!(terminal.report().await, partial("Add"));
    assert_eq!(terminal.report().await, partial("Add it"));
    assert_eq!(terminal.report().await, partial("Add it now"));
    assert_eq!(terminal.report().await, settled("Add it now"));
    assert_eq!(terminal.report().await, OVER);
}

#[tokio::test]
async fn cancelling_drops_what_was_heard_and_turns_the_microphone_off() {
    let program = Program::hearing(&["Add"]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    terminal.mouth.say(vec![7; 160]).await;
    assert_eq!(terminal.report().await, partial("Add"));
    terminal.order(&Order::Cancel { recording: 1 }).await;
    assert_eq!(terminal.report().await, OVER);
    assert!(!terminal.mouth.is_on());
}

#[tokio::test]
async fn a_recording_asked_for_while_one_runs_starts_when_that_one_ends() {
    let program = Program::hearing(&["Add"]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    terminal.mouth.say(vec![7; 160]).await;
    assert_eq!(terminal.report().await, partial("Add"));
    terminal.order(&start(2, 60)).await;
    terminal.order(&Order::Cancel { recording: 1 }).await;
    assert_eq!(terminal.report().await, OVER);
    terminal.mouth.say(vec![7; 160]).await;
    assert_eq!(
        terminal.report().await,
        Report::Partial {
            recording: 2,
            text: "Add".to_owned()
        }
    );
}

#[tokio::test]
async fn a_recording_that_is_cancelled_or_stopped_before_its_turn_is_over_at_once() {
    for end in [Order::Cancel { recording: 2 }, Order::Stop { recording: 2 }] {
        let program = Program::hearing(&["Add"]);
        let mut terminal = Terminal::with(&program, Case::default()).await;
        terminal.start(60).await;
        terminal.mouth.say(vec![7; 160]).await;
        assert_eq!(terminal.report().await, partial("Add"));
        terminal.order(&start(2, 60)).await;
        terminal.order(&end).await;
        assert_eq!(terminal.report().await, Report::Over { recording: 2 });
        assert!(terminal.mouth.is_on(), "the first one goes on");
        terminal.order(&Order::Cancel { recording: 1 }).await;
        assert_eq!(terminal.report().await, OVER);
        // Nothing was kept, so the next it hears of is one that does not run.
        terminal.order(&Order::Stop { recording: 3 }).await;
        assert_eq!(terminal.report().await, Report::Over { recording: 3 });
        assert!(!terminal.mouth.is_on());
    }
}

#[tokio::test]
async fn a_microphone_that_goes_away_is_told_and_its_words_are_kept() {
    let program = Program::hearing(&["Add"]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    terminal.mouth.say(vec![7; 160]).await;
    assert_eq!(terminal.report().await, partial("Add"));
    terminal.mouth.say.lock().unwrap().take();
    let warning = terminal.report().await;
    assert_eq!(
        message(&warning),
        "The microphone stopped during the recording"
    );
    assert_eq!(terminal.report().await, settled("Add"));
    assert_eq!(terminal.report().await, OVER);
}

#[tokio::test]
async fn the_time_limit_stops_the_recording_and_keeps_its_words() {
    let program = Program::hearing(&["Add"]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(1).await;
    terminal.mouth.say(vec![7; 160]).await;
    assert_eq!(terminal.report().await, partial("Add"));
    let warning = terminal.report().await;
    assert_eq!(message(&warning), "Recording stopped at its time limit");
    assert_eq!(terminal.report().await, settled("Add"));
    assert_eq!(terminal.report().await, OVER);
}

#[tokio::test]
async fn three_seconds_of_nothing_but_zeros_are_said_once() {
    let program = Program::hearing(&[]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    for _ in 0..5 {
        terminal.mouth.say(vec![0; 16_000]).await;
    }
    let warning = terminal.report().await;
    assert_eq!(message(&warning), "The microphone hears only silence");
    terminal.order(&Order::Stop { recording: 1 }).await;
    assert_eq!(terminal.report().await, settled(""));
    assert_eq!(terminal.report().await, OVER);
}

#[tokio::test]
async fn a_recording_that_cannot_start_says_why() {
    let no_microphone = Case {
        mouth: Mouth {
            missing: true,
            ..Mouth::default()
        },
        ..Case::default()
    };
    let ended = Case {
        runs: false,
        ..Case::default()
    };
    let elsewhere = Case {
        alone: false,
        ..Case::default()
    };
    for (case, why) in [
        (no_microphone, "There is no microphone to listen to"),
        (ended, "The speech program could not go on: it ended"),
        (elsewhere, "Voice input is in use in another terminal"),
    ] {
        let alone = case.alone;
        let mut terminal = Terminal::with(&Program::hearing(&[]), case).await;
        terminal.start(60).await;
        let failed = terminal.report().await;
        assert!(matches!(failed, Report::Failed { .. }));
        assert_eq!(message(&failed), why);
        if !alone {
            // Another one can look again.
            terminal.helper.await.unwrap().unwrap();
        }
    }
}

#[tokio::test]
async fn a_refusal_by_the_program_ends_it_so_that_the_next_recording_starts_another() {
    let program = Program {
        refuses: true,
        ..Program::hearing(&[])
    };
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    terminal.mouth.say(vec![7; 160]).await;
    let failed = terminal.report().await;
    assert_eq!(
        message(&failed),
        "The speech program could not go on: no more memory"
    );
    assert_eq!(terminal.ended.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_program_that_never_settles_the_last_words_is_given_up() {
    let program = Program {
        hangs: true,
        ..Program::hearing(&["Add"])
    };
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    terminal.mouth.say(vec![7; 160]).await;
    assert_eq!(terminal.report().await, partial("Add"));
    terminal.order(&Order::Stop { recording: 1 }).await;
    let failed = terminal.report().await;
    assert_eq!(
        message(&failed),
        "The speech program could not go on: it stopped answering"
    );
}

#[tokio::test]
async fn it_ends_when_the_terminal_goes_and_when_it_sits_idle() {
    let program = Program::hearing(&[]);
    let mut terminal = Terminal::with(&program, Case::default()).await;
    terminal.start(60).await;
    terminal.mouth.say(vec![7; 160]).await;
    let mouth = Arc::clone(&terminal.mouth);
    terminal.orders.shutdown().await.unwrap();
    terminal.helper.await.unwrap().unwrap();
    assert!(!mouth.is_on(), "in the middle of a recording, too");

    let case = Case {
        idle: Duration::from_millis(50),
        ..Case::default()
    };
    let terminal = Terminal::with(&program, case).await;
    terminal.helper.await.unwrap().unwrap();
}

#[test]
fn falling_behind_is_told_once_and_not_while_the_loading_is_caught_up_with() {
    let mut progress = Progress::new(16_000);
    progress.took(&vec![1; 16_000 * 20]);
    assert!(!progress.falls_behind(), "it is still loading");
    progress.heard(Heard::Ready);
    assert!(!progress.falls_behind(), "it has only just begun");
    progress.ready_at = Instant::now().checked_sub(Duration::from_secs(20));
    assert!(progress.falls_behind());
    assert!(!progress.falls_behind(), "once");

    let mut progress = Progress::new(16_000);
    progress.took(&vec![1; 16_000 * 20]);
    progress.ready_at = Instant::now().checked_sub(Duration::from_secs(20));
    progress.heard(Heard::Partial {
        text: "Add".to_owned(),
        until_s: 19.0,
    });
    assert!(!progress.falls_behind(), "it keeps up");
}

#[test]
fn the_terminal_app_is_called_what_the_settings_call_it() {
    assert_eq!(terminal(Some("iTerm.app")), "iTerm");
    assert_eq!(terminal(Some("Apple_Terminal")), "Terminal");
    assert_eq!(terminal(Some(APP)), "Servo");
    assert_eq!(terminal(Some("tmux")), "your terminal app");
    assert_eq!(terminal(None), "your terminal app");
}

#[test]
fn a_level_goes_from_silence_to_the_loudest_in_even_steps_for_the_ear() {
    assert_eq!(super::level(&[]), 0);
    assert_eq!(super::level(&[0; 160]), 0);
    assert_eq!(super::level(&[i16::MIN; 160]), 100);
    // A tenth as loud is 20 dB less, wherever it starts.
    assert_eq!(super::level(&[3277; 160]), 67);
    assert_eq!(super::level(&[-328; 160]), 33);
}

#[tokio::test]
async fn how_loud_it_is_is_said_only_when_asked_for_and_not_too_often() {
    let mut loudness = super::Loudness::default();
    assert_eq!(loudness.took(&[0; 160]), Some(0));
    assert_eq!(loudness.took(&[i16::MIN; 160]), None);
    tokio::time::sleep(super::METER).await;
    assert_eq!(loudness.took(&[0; 160]), Some(100), "the loudest since");

    let mut terminal = Terminal::with(&Program::hearing(&["Add"]), Case::default()).await;
    terminal
        .order(&Order::Start {
            recording: 1,
            language: "en".to_owned(),
            limit_s: 60,
            levels: true,
        })
        .await;
    terminal.mouth.say(vec![3277; 160]).await;
    let level = Report::Level {
        recording: 1,
        level: 67,
    };
    loop {
        // The program can be ready before anything is heard.
        match terminal.report().await {
            Report::Ready { .. } => {}
            report => break assert_eq!(report, level),
        }
    }
}
