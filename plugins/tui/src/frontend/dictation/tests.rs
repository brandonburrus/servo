use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use futures::StreamExt;
use futures::channel::mpsc;
use servo_agent_plugin_sdk::{
    CommandActivity, Dictation, FrontendServices, Result, SessionHandle, SlashCommand,
};

use super::*;
use crate::agents::fake::FakeTree;
use crate::app::{Action, Block};
use crate::frontend::tests::{attended, ends, entry, within};
use crate::surface::Signals;

/// A source whose recordings say what a test sends them.
#[derive(Default)]
struct Script {
    hold: bool,
    unready: AtomicBool,
    refuses: bool,
    started: AtomicUsize,
    stopped: Arc<AtomicUsize>,
    says: Mutex<Option<mpsc::UnboundedSender<DictationEvent>>>,
}

impl Script {
    fn say(&self, event: DictationEvent) {
        let says = self.says.lock().unwrap();
        let _ = says.as_ref().expect("a recording").unbounded_send(event);
    }

    /// Whether the surface still reads the last recording.
    fn heard(&self) -> bool {
        let says = self.says.lock().unwrap();
        says.as_ref().is_some_and(|says| !says.is_closed())
    }

    fn end(&self) {
        self.says.lock().unwrap().take();
    }
}

impl Dictation for Script {
    fn id(&self) -> &str {
        "script"
    }

    fn record_mode(&self) -> RecordMode {
        match self.hold {
            true => RecordMode::Hold,
            false => RecordMode::Toggle,
        }
    }

    fn setup(&self) -> Option<String> {
        self.unready
            .load(Ordering::Relaxed)
            .then(|| "/listen".to_owned())
    }

    fn start(&self) -> Result<Recording> {
        if self.refuses {
            return Err(Error::Invalid("no microphone".to_owned()));
        }
        self.started.fetch_add(1, Ordering::Relaxed);
        let (says, events) = mpsc::unbounded();
        *self.says.lock().unwrap() = Some(says);
        let stopped = Arc::clone(&self.stopped);
        Ok(Recording::new(events.boxed(), move || {
            stopped.fetch_add(1, Ordering::Relaxed);
        }))
    }
}

/// The command a source names for its setup, which then asks for the recording.
struct Listen(Arc<Script>);

#[async_trait]
impl SlashCommand for Listen {
    fn name(&self) -> &str {
        "listen"
    }

    fn summary(&self) -> &str {
        "listen"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _: &str,
        services: &dyn FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.0.unready.store(false, Ordering::Relaxed);
        services.dictate()
    }
}

fn install(attended: &Attended<'_>, script: &Arc<Script>) {
    attended
        .shared
        .replace_dictations(vec![Arc::clone(script) as _]);
}

fn press(attended: &Attended<'_>, code: KeyCode, modifiers: KeyModifiers) -> Action {
    attended.shared.app().key(KeyEvent::new(code, modifiers))
}

/// Press the key, and do what it asks for, as a pass of the loop does.
async fn talk(attended: &mut Attended<'_>) {
    let action = press(attended, KeyCode::Char('t'), KeyModifiers::CONTROL);
    attended.act(action).await.expect("done");
    attended.follow_dictation();
}

async fn hear(attended: &mut Attended<'_>) {
    let heard = within(attended.listening.next()).await;
    attended.shared.app().dictated(heard);
    attended.follow_dictation();
}

#[tokio::test(start_paused = true)]
async fn without_a_source_the_key_does_nothing() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let before = attended.shared.app().blocks.len();
    talk(&mut attended).await;
    assert!(!attended.listening.is_on());
    assert!(attended.shared.app().dictation.is_none());
    assert_eq!(attended.shared.app().blocks.len(), before);
    assert!(attended.shared.dictate().is_err());
}

#[tokio::test(start_paused = true)]
async fn the_key_starts_a_recording_and_the_next_press_settles_it() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script::default());
    install(&attended, &script);

    talk(&mut attended).await;
    script.say(DictationEvent::Partial("hello".to_owned()));
    hear(&mut attended).await;
    assert_eq!(attended.shared.app().input.text(), "hello");
    talk(&mut attended).await;
    attended.follow_dictation();
    assert_eq!(script.stopped.load(Ordering::Relaxed), 1);
    script.say(DictationEvent::Settled("Hello.".to_owned()));
    hear(&mut attended).await;
    script.end();
    hear(&mut attended).await;
    assert_eq!(attended.shared.app().input.text(), "Hello.");
    assert!(!attended.listening.is_on());
    assert_eq!(script.started.load(Ordering::Relaxed), 1);
}

#[tokio::test(start_paused = true)]
async fn escape_lets_the_recording_go_at_once() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script::default());
    install(&attended, &script);
    talk(&mut attended).await;
    assert!(script.heard());
    press(&attended, KeyCode::Esc, KeyModifiers::NONE);
    attended.follow_dictation();
    assert!(!script.heard());
}

#[tokio::test(start_paused = true)]
async fn a_line_that_is_replaced_ends_the_recording_that_wrote_in_it() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script::default());
    install(&attended, &script);
    talk(&mut attended).await;
    attended.shared.app().input.replace("from the editor");
    attended.follow_dictation();
    assert!(!script.heard());
    assert!(attended.shared.app().dictation.is_none());
}

#[tokio::test(start_paused = true)]
async fn something_else_that_takes_the_keyboard_stops_it() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script::default());
    install(&attended, &script);
    talk(&mut attended).await;
    attended.shared.app().force_stop = true;
    attended.follow_dictation();
    assert_eq!(script.stopped.load(Ordering::Relaxed), 1);
    assert!(script.heard(), "its last words still settle");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_needs_setup_runs_its_command_which_then_records() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script {
        unready: AtomicBool::new(true),
        ..Script::default()
    });
    install(&attended, &script);
    attended
        .shared
        .replace_slash_commands(vec![entry(Listen(Arc::clone(&script)))]);

    talk(&mut attended).await;
    assert!(attended.running.is_some());
    assert_eq!(script.started.load(Ordering::Relaxed), 0);
    // A second press cannot run it again beside the first.
    talk(&mut attended).await;
    ends(&mut attended).await;
    assert_eq!(script.started.load(Ordering::Relaxed), 1);
    assert!(attended.shared.app().dictation.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_terminal_that_cannot_report_a_release_toggles_and_says_so_once() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script {
        hold: true,
        ..Script::default()
    });
    install(&attended, &script);
    let before = attended.shared.app().blocks.len();
    for _ in 0..2 {
        talk(&mut attended).await;
        press(&attended, KeyCode::Esc, KeyModifiers::NONE);
        attended.follow_dictation();
    }
    assert_eq!(script.started.load(Ordering::Relaxed), 2);
    assert_eq!(attended.shared.app().blocks.len(), before + 1);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_cannot_start_says_why() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let mut attended = attended(&mut session, Signals::none());
    let script = Arc::new(Script {
        refuses: true,
        ..Script::default()
    });
    install(&attended, &script);
    talk(&mut attended).await;
    let app = attended.shared.app();
    assert!(app.dictation.is_none());
    assert!(matches!(
        app.blocks.last(),
        Some(Block::Failure { problem, .. }) if problem.contains("no microphone")
    ));
}

/// What the host of a session answers for its sources: `None` when it cannot say.
struct Sources(Option<Vec<Arc<dyn Dictation>>>);

impl servo_agent_plugin_sdk::SessionSurfaces for Sources {
    fn presentation(&self, _: &std::path::Path) -> servo_agent_plugin_sdk::Presentation {
        servo_agent_plugin_sdk::Presentation::default()
    }

    fn dictations(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn Dictation>>> {
        self.0.clone()
    }
}

#[tokio::test(start_paused = true)]
async fn the_source_changes_with_the_session_unless_its_host_cannot_say() {
    let mut session: Arc<dyn SessionHandle> = FakeTree::of(Vec::new());
    let shown = Arc::clone(&session);
    let mut attended = attended(&mut session, Signals::none());
    let put_up = |attended: &mut Attended<'_>, says| {
        let surfaces = Sources(says);
        attended
            .contributed
            .put_up(&*attended.shared, &surfaces, &shown)
    };
    let source: Arc<dyn Dictation> = Arc::new(Script::default());

    assert!(put_up(&mut attended, Some(vec![Arc::clone(&source)])));
    assert!(attended.shared.dictation().is_some());
    // It is asked with every tick, and the same answer asks for no frame.
    assert!(!put_up(&mut attended, Some(vec![source])));
    assert!(!put_up(&mut attended, None));
    assert!(attended.shared.dictation().is_some());
    assert!(put_up(&mut attended, Some(Vec::new())));
    assert!(attended.shared.dictation().is_none());
}
