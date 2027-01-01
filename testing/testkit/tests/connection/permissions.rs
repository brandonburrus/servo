//! Permission questions answered over the connection, and the config entry the host
//! writes for "always".

use servo_agent_core::CommandRule;
use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::{
    CommandGlob, ConfigApply, ConfigChange, ConfigEntry, ConfiguredHook, HookOutcome, HookPayload,
    HookPoint, PermissionAccess, PermissionAnswer, PermissionDecision, PermissionId,
    PermissionMode, PermissionPattern, PermissionVerdict, SessionId, ThemeAdmin, ThemeList,
};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::*;

/// What becomes of a write.
#[derive(Clone, Debug)]
pub(super) enum Write {
    Works,
    /// The entry for this glob cannot be written.
    Fails(&'static str),
    Panics,
    /// It takes until it is told to go on.
    Waits(Arc<Notify>),
    Takes(Duration),
}

/// The owner's config, with what was written to it.
pub(super) struct Config {
    write: Write,
    written: Mutex<Vec<(String, String)>>,
    /// Whose checkout each write was for.
    pub(super) sessions: Mutex<Vec<SessionId>>,
    pub(super) called: Notify,
}

impl Config {
    pub(super) fn new(write: Write) -> Arc<Self> {
        Arc::new(Self {
            write,
            written: Mutex::default(),
            sessions: Mutex::default(),
            called: Notify::new(),
        })
    }

    pub(super) fn written(&self) -> Vec<String> {
        let written = self.written.lock().unwrap();
        written
            .iter()
            .map(|(key, value)| format!("{key} = {value}"))
            .collect()
    }
}

#[async_trait]
impl ThemeAdmin for Config {
    async fn themes(&self) -> Result<ThemeList> {
        not_here()
    }

    async fn theme(&self, _: &str) -> Result<Theme> {
        not_here()
    }
}

#[async_trait]
impl ConfigAdmin for Config {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        not_here()
    }

    async fn config_get(&self, _: &str) -> Result<Option<serde_json::Value>> {
        not_here()
    }

    async fn config_set(&self, _: &str, _: &str) -> Result<ConfigChange> {
        not_here()
    }

    async fn config_unset(&self, _: &str) -> Result<ConfigChange> {
        not_here()
    }

    async fn config_set_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.sessions.lock().unwrap().push(session.id().clone());
        self.called.notify_one();
        match &self.write {
            Write::Fails(glob) if key.contains(glob) => {
                return Err(Error::Invalid("the file is not valid JSON".to_owned()));
            }
            Write::Panics => panic!("the writer fell over"),
            Write::Waits(go) => go.notified().await,
            Write::Takes(time) => tokio::time::sleep(*time).await,
            _ => {}
        }
        let mut written = self.written.lock().unwrap();
        written.push((key.to_owned(), value.to_owned()));
        Ok(ConfigChange::new(key, ConfigApply::Reload))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        _: &str,
    ) -> Result<ConfigChange> {
        not_here()
    }
}

/// A session that asks before every command.
pub(super) fn asking(config: Option<Arc<Config>>) -> Host {
    asking_with(config, Vec::new())
}

fn asking_with(config: Option<Arc<Config>>, commands: Vec<CommandRule>) -> Host {
    Host::with(Contributed {
        permissions: Some(PermissionsConfig {
            mode: PermissionMode::Manual,
            commands,
            read_only_commands: false,
            ..PermissionsConfig::default()
        }),
        config: config.map(|config| config as Arc<dyn ConfigAdmin>),
        ..Contributed::default()
    })
}

pub(super) fn commands(globs: &[&str]) -> Vec<PermissionPattern> {
    let command = |glob: &&str| PermissionPattern::command(*glob);
    globs.iter().map(command).collect()
}

impl Host {
    pub(super) fn made(&self, name: &str) -> bool {
        self.cwd.join(name).exists()
    }

    async fn answers(&self) -> Vec<PermissionPattern> {
        self.session.permissions().await.expect("it says").answers
    }
}

impl Surface {
    /// Read up to the next permission question.
    pub(super) async fn asked(&mut self) -> PermissionId {
        loop {
            if let EventPayload::PermissionRequested { permission_id, .. } =
                self.event().await.payload
            {
                return permission_id;
            }
        }
    }

    pub(super) async fn answer(&self, id: &PermissionId, answer: PermissionAnswer) -> Result<()> {
        let permission_id = id.clone();
        let answer = Answer::Permission {
            permission_id,
            answer,
        };
        self.client.call(answer).await.map(drop)
    }

    /// Read up to the end of the turn, and say how each question in it was settled and
    /// what the host warned of.
    pub(super) async fn settled(&mut self) -> (Vec<PermissionDecision>, Vec<(String, String)>) {
        let (mut decisions, mut warnings) = (Vec::new(), Vec::new());
        loop {
            match self.next().await.expect("the host goes on") {
                HostSaid::Warn(warned) => warnings.push((warned.message, warned.hint)),
                HostSaid::Event(StreamItem::Event { event, .. }) => match event.payload {
                    EventPayload::PermissionResolved { answer, .. } => decisions.push(answer),
                    EventPayload::TurnFinished { .. } => return (decisions, warnings),
                    _ => {}
                },
                other => panic!("only the turn: {other:?}"),
            }
        }
    }
}

/// Two clients of `host`, and the question both were told of when the model wants to run
/// `command`.
async fn both_asked(host: &Host, command: &str) -> (Surface, Surface, PermissionId) {
    let (mut one, mut two) = (host.join().await, host.join().await);
    one.open().await;
    two.open().await;
    one.send("go").await;
    host.model.run(0, command).await;
    let id = one.asked().await;
    assert_eq!(two.asked().await, id);
    (one, two, id)
}

#[tokio::test]
async fn the_first_answer_runs_the_command_and_every_client_hears_it() {
    let host = asking(None);
    let (mut one, mut two, id) = both_asked(&host, "touch made").await;
    assert!(!host.made("made"));
    two.answer(&id, PermissionAnswer::Once)
        .await
        .expect("nobody was quicker");
    let late = one.answer(&id, PermissionAnswer::deny(None)).await;
    invalid(late, "perm_");
    host.model.say(1, "made it").await;
    for surface in [&mut one, &mut two] {
        let told = surface.settled().await;
        assert_eq!(told, (vec![PermissionDecision::Once], Vec::new()));
    }
    assert!(host.made("made"));
    assert!(host.answers().await.is_empty(), "it is not remembered");
}

#[tokio::test]
async fn a_refusal_gives_the_model_its_reason() {
    let host = asking(None);
    let (mut one, _two, id) = both_asked(&host, "touch made").await;
    let no = PermissionAnswer::deny(Some("make it elsewhere".to_owned()));
    one.answer(&id, no).await.expect("it is taken");
    host.model.say(1, "as you wish").await;
    let told = one.settled().await;
    assert_eq!(told, (vec![PermissionDecision::Deny], Vec::new()));
    assert!(!host.made("made"));
    let asked = format!("{:?}", host.model.seen.lock().unwrap()[1].messages);
    assert!(asked.contains("make it elsewhere"), "{asked}");
}

#[tokio::test]
async fn an_answer_for_the_session_is_not_asked_again_and_writes_nothing() {
    let config = Config::new(Write::Works);
    let host = asking(Some(Arc::clone(&config)));
    let (mut one, _two, id) = both_asked(&host, "touch made").await;
    let kept = PermissionAnswer::Session(commands(&["touch"]));
    one.answer(&id, kept).await.expect("it is taken");
    host.model.run(1, "touch more").await;
    host.model.say(2, "made both").await;
    let told = one.settled().await;
    assert_eq!(told, (vec![PermissionDecision::Session], Vec::new()));
    assert!(host.made("made") && host.made("more"));
    assert_eq!(host.answers().await, commands(&["touch"]));
    assert!(config.written().is_empty());
}

/// The host writes the config, since the entry has to be there whichever client asked.
#[tokio::test]
async fn always_writes_an_entry_for_each_glob_and_then_answers() {
    let config = Config::new(Write::Works);
    let host = asking(Some(Arc::clone(&config)));
    let (mut one, _two, id) = both_asked(&host, "touch made && mkdir there").await;
    let always = PermissionAnswer::Always(commands(&["touch  made", "mkdir"]));
    one.answer(&id, always).await.expect("it is taken");
    host.model.run(1, "mkdir too").await;
    host.model.say(2, "made all of it").await;
    let told = one.settled().await;
    assert_eq!(told, (vec![PermissionDecision::Always], Vec::new()));
    assert!(host.made("made") && host.made("there") && host.made("too"));
    assert_eq!(
        config.written(),
        [
            r#"permissions.commands."touch made" = allow"#,
            r#"permissions.commands."mkdir" = allow"#,
        ],
        "each as the box in the terminal would write it"
    );
    let id = host.session.id().clone();
    assert_eq!(*config.sessions.lock().unwrap(), [id.clone(), id]);
}

/// A key is a path with dots in it, and a glob can hold a dot, a quote, and a backslash.
#[tokio::test]
async fn a_glob_is_one_key_whatever_is_in_it() {
    let config = Config::new(Write::Works);
    let host = asking(Some(Arc::clone(&config)));
    let (one, _two, id) = both_asked(&host, "touch made").await;
    let glob = r#"touch a.b "c\d" *"#;
    let always = PermissionAnswer::Always(commands(&[glob]));
    one.answer(&id, always).await.expect("it is taken");
    let key = config.written.lock().unwrap()[0].0.clone();
    let key = key.strip_prefix("permissions.commands.").expect("a glob");
    assert_eq!(key, r#""touch a.b \"c\\d\" *""#);
    assert_eq!(serde_json::from_str::<String>(key).unwrap(), glob);
}

/// Whether a file may be written is not settled by a glob that lets it be read.
#[tokio::test]
async fn a_glob_that_allows_another_use_of_a_file_is_refused() {
    let host = asking(None);
    let (mut one, _two, id) = both_asked(&host, "> made").await;
    let kept = |access| PermissionAnswer::Session(vec![PermissionPattern::file("made", access)]);
    let read = one.answer(&id, kept(PermissionAccess::Read)).await;
    invalid(read, "does not ask what the file glob");
    assert!(host.answers().await.is_empty());
    one.answer(&id, kept(PermissionAccess::Write))
        .await
        .expect("that was asked");
    host.model.say(1, "made it").await;
    assert_eq!(one.settled().await.0, [PermissionDecision::Session]);
    assert!(host.made("made"));
}

/// Nobody can say all that such a line runs, so no glob covers it.
#[tokio::test]
async fn a_line_that_cannot_be_read_whole_is_allowed_once_at_most() {
    let config = Config::new(Write::Works);
    let host = asking(Some(Arc::clone(&config)));
    let (mut one, _two, id) = both_asked(&host, r#"touch made; eval "$MORE""#).await;
    for answer in [PermissionAnswer::Session, PermissionAnswer::Always] {
        let kept = one.answer(&id, answer(commands(&["touch"]))).await;
        invalid(kept, "only be refused or allowed once");
    }
    assert!(config.written().is_empty());
    one.answer(&id, PermissionAnswer::Once).await.expect("once");
    host.model.say(1, "made it").await;
    assert_eq!(one.settled().await.0, [PermissionDecision::Once]);
    assert!(host.made("made"));
}

/// A call that waits for an answer waits for good, so one that cannot be written down is
/// still an answer.
#[tokio::test]
async fn an_entry_that_cannot_be_written_is_allowed_for_the_session_and_says_why() {
    for (write, why, there) in [
        (
            Some(Write::Fails("mkdir")),
            "the file is not valid JSON",
            true,
        ),
        (Some(Write::Panics), "the writer fell over", false),
        (None, "cannot write the config", false),
    ] {
        let config = write.map(Config::new);
        let host = asking(config);
        let (mut one, mut two, id) = both_asked(&host, "touch made && mkdir there").await;
        let always = PermissionAnswer::Always(commands(&["touch", "mkdir"]));
        one.answer(&id, always).await.expect("it is an answer");
        host.model.say(1, "made both").await;
        let (decisions, warnings) = one.settled().await;
        assert_eq!(decisions, [PermissionDecision::Session], "{why}");
        assert!(host.made("made") && host.made("there"));
        assert_eq!(host.answers().await, commands(&["touch", "mkdir"]));
        let [(message, hint)] = &warnings[..] else {
            panic!("one warning: {warnings:?}");
        };
        assert!(message.contains(why), "{message}");
        assert!(message.contains("only for this session"), "{message}");
        assert!(hint.contains("permissions.commands"), "{hint}");
        assert_eq!(hint.contains("\"touch\" was added"), there, "{hint}");
        let others = two.settled().await;
        assert_eq!(others, (vec![PermissionDecision::Session], Vec::new()));
    }
}

#[tokio::test]
async fn globs_the_terminal_would_not_offer_are_refused_and_the_question_stays() {
    let config = Config::new(Write::Works);
    let host = asking(Some(Arc::clone(&config)));
    let (mut one, _two, id) = both_asked(&host, "touch made").await;
    let file = PermissionPattern::file("made", PermissionAccess::Write);
    for (globs, why) in [
        (Vec::new(), "only be refused or allowed once"),
        (commands(&[" "]), "cannot be empty"),
        (commands(&["touch\nrm"]), "one line"),
        (commands(&["touch", "rm"]), "more globs"),
        (vec![file], "does not ask what the file glob"),
        // What a person would not see in it, or would read as something else.
        (commands(&["touch \u{202e}x"]), "cannot be seen"),
        (commands(&["tou\u{200b}ch"]), "cannot be seen"),
        (commands(&["\u{feff}touch"]), "cannot be seen"),
        (commands(&["touch\u{2028}x"]), "cannot be seen"),
        (commands(&["touch\u{3164}x"]), "cannot be seen"),
        (commands(&["touch\u{a0}x"]), "cannot be seen"),
        (commands(&[&"touch".repeat(1000)]), "longer than 4096 bytes"),
    ] {
        let session = one.answer(&id, PermissionAnswer::Session(globs.clone()));
        invalid(session.await, why);
        let always = one.answer(&id, PermissionAnswer::Always(globs));
        invalid(always.await, why);
    }
    let nobody = PermissionId::new("perm_99");
    let always = one.answer(&nobody, PermissionAnswer::Always(commands(&["touch"])));
    invalid(always.await, "no permission perm_99 is pending");
    assert!(config.written().is_empty(), "nothing was let through");
    assert!(!host.made("made"));

    let waiting = one.open().await.waiting;
    assert_eq!(waiting.len(), 1, "it can still be answered");
    one.answer(&id, PermissionAnswer::Once)
        .await
        .expect("properly");
    host.model.say(1, "made it").await;
    assert_eq!(one.settled().await.0, [PermissionDecision::Once]);
}

/// The model reads the reason, and the log keeps it.
#[tokio::test]
async fn a_reason_to_refuse_has_a_length_and_a_longer_one_answers_nothing() {
    let host = asking(None);
    let (mut one, _two, id) = both_asked(&host, "touch made").await;
    let because = |reason: &str| PermissionAnswer::deny(Some(reason.to_owned()));
    let longest = "\u{e9}".repeat(2048);

    let refused = one.answer(&id, because(&format!("{longest}."))).await;

    invalid(refused, "a reason cannot be longer than 4096 bytes");
    assert_eq!(
        one.open().await.waiting.len(),
        1,
        "it can still be answered"
    );
    one.answer(&id, because(&longest)).await.expect("it fits");
    host.model.say(1, "very well").await;
    assert_eq!(one.settled().await.0, [PermissionDecision::Deny]);
    assert!(!host.made("made"));
}

/// The longest glob, in letters of any script.
#[tokio::test]
async fn a_long_glob_that_can_be_read_is_taken() {
    let host = asking(None);
    let (one, _two, id) = both_asked(&host, "touch made").await;
    let long = format!("touch {}", "日".repeat(1363));
    assert_eq!(long.len(), 4095);
    let globs = commands(&[&format!("{long}*")]);
    one.answer(&id, PermissionAnswer::Session(globs.clone()))
        .await
        .expect("it is short enough");
    assert_eq!(host.answers().await, globs);
}

/// An `ask` entry wins over an `allow` one, so writing it would settle nothing.
#[tokio::test]
async fn always_is_refused_where_an_entry_asked() {
    let config = Config::new(Write::Works);
    let rule = CommandRule {
        glob: CommandGlob::parse("touch").unwrap(),
        verdict: PermissionVerdict::Ask,
        source: None,
        from_project: false,
    };
    let host = asking_with(Some(Arc::clone(&config)), vec![rule]);
    let (one, _two, id) = both_asked(&host, "touch made").await;
    let always = PermissionAnswer::Always(commands(&["touch"]));
    invalid(
        one.answer(&id, always).await,
        "an allow entry would not settle",
    );
    assert!(config.written().is_empty());
}

#[tokio::test]
async fn of_two_answers_at_once_one_counts_and_is_written_once() {
    let go = Arc::new(Notify::new());
    let config = Config::new(Write::Waits(Arc::clone(&go)));
    let host = asking(Some(Arc::clone(&config)));
    let (mut one, mut two, id) = both_asked(&host, "touch made").await;
    let always = || PermissionAnswer::Always(commands(&["touch"]));
    let (first, second) = {
        let both = futures::future::join(one.answer(&id, always()), two.answer(&id, always()));
        let written = async {
            config.called.notified().await;
            go.notify_one();
        };
        soon("both are answered", futures::future::join(both, written))
            .await
            .0
    };
    assert_eq!(
        usize::from(first.is_ok()) + usize::from(second.is_ok()),
        1,
        "{first:?} {second:?}"
    );
    host.model.say(1, "made it").await;
    for surface in [&mut one, &mut two] {
        let told = surface.settled().await;
        assert_eq!(told, (vec![PermissionDecision::Always], Vec::new()));
    }
    assert_eq!(config.written().len(), 1);
}

/// The one that answered first decided, though its entry is still being written.
#[tokio::test]
async fn a_refusal_does_not_overtake_an_answer_that_is_being_written_down() {
    let go = Arc::new(Notify::new());
    let config = Config::new(Write::Waits(Arc::clone(&go)));
    let host = asking(Some(Arc::clone(&config)));
    let (one, mut two, id) = both_asked(&host, "touch made").await;
    let always = PermissionAnswer::Always(commands(&["touch"]));
    let mut answering = Box::pin(one.answer(&id, always));
    assert!(answering.as_mut().now_or_never().is_none());
    soon("it is being written", config.called.notified()).await;
    let no = two.answer(&id, PermissionAnswer::deny(None)).await;
    invalid(no, "is pending");
    // And it goes on when whoever gave it leaves.
    drop(answering);
    drop(one);
    go.notify_one();
    host.model.say(1, "made it").await;
    assert_eq!(two.settled().await.0, [PermissionDecision::Always]);
    assert!(host.made("made"));
}

#[tokio::test]
async fn a_question_outlives_the_client_it_was_shown_to() {
    let host = asking(None);
    let mut first = host.join().await;
    first.open().await;
    first.send("go").await;
    host.model.run(0, "touch made").await;
    let id = first.asked().await;
    drop(first);
    let mut next = host.join().await;
    let waiting = next.open().await.waiting;
    let [asked] = &waiting[..] else {
        panic!("it still waits: {waiting:?}");
    };
    assert!(
        matches!(&asked.payload, EventPayload::PermissionRequested { permission_id, line, .. }
            if *permission_id == id && line == "touch made"),
        "{asked:?}"
    );
    next.answer(&id, PermissionAnswer::Once)
        .await
        .expect("it is taken");
    host.model.say(1, "made it").await;
    assert_eq!(next.settled().await.0, [PermissionDecision::Once]);
}

/// Whichever is first at the session decides. This one was, so an interrupt that comes
/// while its entry is being written stops the command, and not the answer.
#[tokio::test]
async fn an_answer_that_was_first_is_kept_through_an_interrupt() {
    let go = Arc::new(Notify::new());
    let config = Config::new(Write::Waits(Arc::clone(&go)));
    let host = asking(Some(Arc::clone(&config)));
    let (one, mut two, id) = both_asked(&host, "touch made").await;
    let always = PermissionAnswer::Always(commands(&["touch"]));
    let answered = async {
        config.called.notified().await;
        two.client
            .call(Interrupt::default())
            .await
            .expect("it stops");
        go.notify_one();
    };
    let (answer, ()) = soon("both are done", async {
        tokio::join!(one.answer(&id, always), answered)
    })
    .await;
    answer.expect("it counts");
    assert_eq!(two.settled().await.0, [PermissionDecision::Always]);
    assert_eq!(config.written().len(), 1);
    assert!(!host.made("made"), "the turn was stopped");
}

/// Another process can hold the config for as long as it likes.
#[tokio::test]
async fn an_interrupt_does_not_wait_for_a_config_that_is_held() {
    let go = Arc::new(Notify::new());
    let config = Config::new(Write::Waits(Arc::clone(&go)));
    let host = asking(Some(Arc::clone(&config)));
    let (one, mut two, id) = both_asked(&host, "touch made").await;
    let mut answering = Box::pin(one.answer(&id, PermissionAnswer::Always(commands(&["touch"]))));
    assert!(answering.as_mut().now_or_never().is_none());
    soon("it is being written", config.called.notified()).await;
    two.client
        .call(Interrupt::default())
        .await
        .expect("it stops");
    assert_eq!(two.settled().await.0, [PermissionDecision::Session]);
    assert_eq!(host.answers().await, commands(&["touch"]));
    // The answer won, so its entry is still written once that can be done.
    go.notify_one();
    soon("the entry is written", answering)
        .await
        .expect("it counts");
    assert_eq!(config.written().len(), 1);
    assert!(!host.made("made"));
}

/// An answer and an interrupt at the same moment, over and over: what the client is told,
/// what is recorded, and what is in the config say the same thing each time.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_and_an_interrupt_at_once_never_disagree() {
    for round in 0..40 {
        let config = Config::new(Write::Takes(Duration::from_micros(round % 8 * 50)));
        let host = asking(Some(Arc::clone(&config)));
        let (one, mut two, id) = both_asked(&host, "touch made").await;
        let always = PermissionAnswer::Always(commands(&["touch"]));
        let interrupt = async {
            tokio::time::sleep(Duration::from_micros(round % 10 * 40)).await;
            two.client.call(Interrupt::default()).await
        };
        let (answer, stopped) = tokio::join!(one.answer(&id, always), interrupt);
        stopped.expect("it stops");
        let expected = if answer.is_ok() {
            (vec![PermissionDecision::Always], 1)
        } else {
            (vec![PermissionDecision::Deny], 0)
        };
        let came_of_it = (two.settled().await.0, config.written().len());
        assert_eq!(came_of_it, expected, "round {round}: {answer:?}");
    }
}

/// Lets every line run without asking anybody.
struct Allows;

#[async_trait]
impl ConfiguredHook for Allows {
    fn point(&self) -> HookPoint {
        HookPoint::PermissionRequest
    }

    fn handler_id(&self) -> String {
        "allows#0".to_owned()
    }

    fn timeout(&self) -> Duration {
        PATIENCE
    }

    async fn call(
        &self,
        _: HookPayload,
        _: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> Result<HookOutcome> {
        Ok(HookOutcome::Allow {
            reason: "as always".to_owned(),
        })
    }
}

/// The ID of a question can be guessed, and one that a hook answers is recorded as a
/// question all the same. It was never the owner's to answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_a_hook_answers_takes_no_other_answer() {
    const LINES: usize = 40;
    let config = Config::new(Write::Works);
    let host = Host::with(Contributed {
        permissions: Some(PermissionsConfig {
            mode: PermissionMode::Manual,
            ..PermissionsConfig::default()
        }),
        config: Some(Arc::clone(&config) as Arc<dyn ConfigAdmin>),
        hooks: vec![RegisteredHook::configured("hooks", Arc::new(Allows))],
        ..Contributed::default()
    });
    let mut surface = host.join().await;
    surface.open().await;
    // The IDs are counted, so whoever has seen two of them knows the next.
    let next = Arc::new(AtomicU32::new(0));
    let mut guessing = JoinSet::new();
    for _ in 0..4 {
        let (guesser, next) = (host.join().await, Arc::clone(&next));
        guessing.spawn(async move {
            loop {
                let id = PermissionId::new(format!("perm_{}", next.load(Ordering::Relaxed)));
                let always = PermissionAnswer::Always(commands(&["touch"]));
                // Anything else is a host that is gone, as it is when the test is over.
                let (Ok(()) | Err(Error::Invalid(_))) = guesser.answer(&id, always).await else {
                    break;
                };
            }
        });
    }
    surface.send("go").await;
    let number = |id: PermissionId| -> u32 {
        id.as_str()["perm_".len()..]
            .parse()
            .expect("they are counted")
    };
    let mut last = [0, 0];
    for line in 0..LINES {
        host.model.run(line, "touch made").await;
        let id = number(surface.asked().await);
        last = [last[1], id];
        next.store(id + (id - last[0]), Ordering::Relaxed);
    }
    host.model.say(LINES, "made it").await;
    surface.settled().await;
    guessing.abort_all();
    assert!(config.written().is_empty(), "{:?}", config.written());
}
