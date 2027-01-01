//! What a session sends when its prompt would be written otherwise.

use servo_agent_plugin_sdk::{
    Contributions, Event, EventPayload, PromptBlock, PromptContribution, PromptEntry,
};

use super::*;
use crate::prompt::Prompt;

/// One block of skills, as a plugin would contribute it.
struct Skills(Vec<(String, String)>);

#[async_trait]
impl PromptContribution for Skills {
    fn id(&self) -> &'static str {
        "skills"
    }

    fn order(&self) -> i32 {
        110
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        let entries: Vec<PromptEntry> = self
            .0
            .iter()
            .map(|(name, about)| PromptEntry::line("skill", name, format!("- {name}: {about}")))
            .collect();
        let lines: Vec<&str> = entries.iter().map(|entry| entry.text.as_str()).collect();
        let text = format!("Skills:\n\n{}", lines.join("\n"));
        (!lines.is_empty()).then(|| PromptBlock::new(text).with_entries(entries))
    }
}

fn prompt_in(cwd: &str, skills: &[(&str, &str)]) -> Prompt {
    let skills = skills
        .iter()
        .map(|(name, about)| ((*name).to_owned(), (*about).to_owned()))
        .collect();
    let mut registry = servo_agent_plugin_sdk::Registry::new("test");
    registry.prompt(Arc::new(Skills(skills)));
    let mut contributions = Contributions::default();
    contributions.add(registry);
    futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", cwd),
        &contributions,
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

fn prompt_with(skills: &[(&str, &str)]) -> Prompt {
    prompt_in(".", skills)
}

/// A session that can be used, reloaded and opened again, over one log.
struct Bench {
    cwd: tempfile::TempDir,
    blobs: Arc<Captures>,
    provider: Arc<Plays>,
    log: Vec<Event>,
    keeps: Keeps,
    session: Session,
    next: Arc<Mutex<Prompt>>,
}

impl Bench {
    fn new(prompt: Prompt) -> Self {
        let cwd = tempfile::tempdir().expect("temp dir");
        let blobs = Arc::new(Captures::default());
        blobs.write_for_test(prompt.text().as_bytes()).unwrap();
        let provider = Plays::new((0..12).map(|_| saying("done", FinishReason::STOP)));
        let keeps = Keeps::default();
        let mut set = settings(cwd.path());
        set.blobs = Some(blobs.clone());
        let session = Session::start(
            set,
            prompt.clone(),
            Arc::clone(&provider) as Arc<dyn Provider>,
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Self::sink(&keeps, Vec::new())),
        );
        let next = Arc::new(Mutex::new(prompt));
        let mut bench = Self {
            cwd,
            blobs,
            provider,
            log: Vec::new(),
            keeps,
            session,
            next,
        };
        bench.reloadable();
        bench
    }

    /// A sink that gives back the edits, as the one of a real session does.
    fn sink(keeps: &Keeps, log: Vec<Event>) -> Arc<dyn crate::EventSink> {
        crate::Fanout::new(
            Arc::new(keeps.clone()),
            Arc::new(DiscardEvents),
            crate::FANOUT_CAPACITY,
            log,
        )
    }

    fn reloadable(&mut self) {
        let (next, provider) = (Arc::clone(&self.next), Arc::clone(&self.provider));
        let path = self.cwd.path().to_path_buf();
        self.session
            .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
        self.session
            .set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
                let mut fresh = refresh(&path, next.lock().unwrap().clone());
                fresh.provider = Arc::clone(&provider) as Arc<dyn Provider>;
                fresh.context_policy = Arc::new(servo_agent_plugin_sdk::EditContextPolicy);
                Ok(fresh)
            })));
    }

    async fn reload(&mut self, prompt: Prompt) -> servo_agent_plugin_sdk::ReloadReport {
        *self.next.lock().unwrap() = prompt;
        self.session.reload().await.expect("the reload succeeds")
    }

    fn resume(&mut self, prompt: Prompt) {
        self.log = self.events();
        self.keeps = Keeps::default();
        // As whoever opens a session does before it.
        self.blobs.write_for_test(prompt.text().as_bytes()).unwrap();
        let mut set = settings(self.cwd.path());
        set.blobs = Some(self.blobs.clone());
        let emitter = Emitter::new(Self::sink(&self.keeps, self.log.clone()));
        self.session = Session::resume(
            set,
            prompt.clone(),
            Arc::clone(&self.provider) as Arc<dyn Provider>,
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(self.cwd.path()),
            ),
            emitter,
            &crate::recover::StoredLog::new(self.log.clone()),
            ResumeFindings::default(),
        );
        *self.next.lock().unwrap() = prompt;
        self.reloadable();
    }

    async fn send(&mut self, text: &str) -> ModelRequest {
        self.session
            .send(text, &CancellationToken::new())
            .await
            .expect("the turn runs");
        let asked = self.provider.asked.lock().unwrap();
        asked.last().expect("a request went out").clone()
    }

    fn events(&self) -> Vec<Event> {
        self.log
            .iter()
            .cloned()
            .chain(self.keeps.events())
            .collect()
    }

    fn count(&self, which: fn(&EventPayload) -> bool) -> usize {
        self.events()
            .iter()
            .filter(|event| which(&event.payload))
            .count()
    }

    /// Put a summary in place of every message there is.
    fn compact(&self) {
        let entries = self.session.transcript.entries();
        let ids = entries
            .iter()
            .filter_map(|entry| entry.id.clone())
            .collect();
        self.session.emitter.commit(CommittedPayload::ContextEdit {
            edit: servo_agent_plugin_sdk::ContextEdit::summarize(ids, "what was done so far"),
        });
    }
}

fn told(request: &ModelRequest) -> Vec<&str> {
    let messages = request.messages.iter();
    messages
        .filter_map(|message| match message {
            Message::Developer { content } => Some(content.as_str()),
            _ => None,
        })
        .collect()
}

fn renewed(payload: &EventPayload) -> bool {
    matches!(payload, EventPayload::PromptRenewed { .. })
}

/// Whether `later` begins with all of `earlier`, which is what a provider's cache and
/// Claude's thinking both ask for.
fn goes_on(earlier: &ModelRequest, later: &ModelRequest) -> bool {
    earlier.system_prompt == later.system_prompt
        && earlier.tools == later.tools
        && later.messages.starts_with(&earlier.messages)
}

const ONE: &[(&str, &str)] = &[("a", "one")];
const TWO: &[(&str, &str)] = &[("a", "one"), ("b", "two")];

#[tokio::test]
async fn a_reload_keeps_the_prompt_and_tells_the_model_once_before_the_next_message() {
    let mut bench = Bench::new(prompt_with(ONE));
    let first = bench.send("hello").await;
    let report = bench.reload(prompt_with(TWO)).await;
    assert_eq!(
        report.system_prompt_sha256,
        crate::hash::sha256_hex(first.system_prompt.as_bytes())
    );
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let second = bench.send("go on").await;
    assert!(goes_on(&first, &second));
    let [text] = told(&second)[..] else {
        panic!("one message: {second:?}");
    };
    assert!(text.ends_with("New skill:\n- b: two"), "{text}");
    let last = second.messages.last().expect("a message");
    assert!(matches!(last, Message::User { .. }), "{last:?}");

    let third = bench.send("and on").await;
    assert!(goes_on(&second, &third));
    assert_eq!(told(&third).len(), 1);
}

#[tokio::test]
async fn a_resume_keeps_the_prompt_and_tells_the_model_what_changed() {
    let mut bench = Bench::new(prompt_with(ONE));
    let first = bench.send("hello").await;
    bench.resume(prompt_with(TWO));
    let second = bench.send("go on").await;
    assert!(goes_on(&first, &second));
    assert_eq!(told(&second).len(), 1);
    assert_eq!(bench.session.prompt().text(), first.system_prompt);
    assert!(!bench.session.prompt().sections().is_empty());
    assert_eq!(
        bench.session.prompt().total_tokens(),
        prompt_with(ONE).total_tokens()
    );
    assert_eq!(bench.session.prompt().sizes(), prompt_with(ONE).sizes());

    // Once more, with nothing new: what was told is in the log.
    bench.resume(prompt_with(TWO));
    let third = bench.send("and on").await;
    assert!(goes_on(&second, &third));
    assert_eq!(told(&third).len(), 1);
    assert_eq!(
        bench.count(|it| matches!(it, EventPayload::Warning { .. })),
        0
    );
}

#[tokio::test]
async fn a_change_that_is_taken_back_is_taken_back_for_the_model_too() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.reload(prompt_with(TWO)).await;
    bench.send("go on").await;
    bench.resume(prompt_with(ONE));
    let request = bench.send("and on").await;
    let [_, text] = told(&request)[..] else {
        panic!("two messages: {request:?}");
    };
    assert!(text.ends_with("skill b"), "{text}");
}

/// Two reloads between messages say only what the second one left.
#[tokio::test]
async fn a_reload_that_undoes_the_one_before_says_nothing() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.reload(prompt_with(TWO)).await;
    bench.reload(prompt_with(ONE)).await;
    assert!(told(&bench.send("go on").await).is_empty());
}

/// The words are not a message to an owner, who sees the same in `/inspect`.
#[tokio::test]
async fn what_changed_is_recorded_as_quiet() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.reload(prompt_with(TWO)).await;
    bench.send("go on").await;
    let quiet = bench.count(|it| {
        matches!(it, EventPayload::DeveloperMessage { quiet: true, prompt_changes, .. }
            if prompt_changes.len() == 1)
    });
    assert_eq!(quiet, 1);
}

#[tokio::test]
async fn a_compaction_writes_the_prompt_anew_with_the_changes_in_it() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.reload(prompt_with(TWO)).await;
    bench.send("go on").await;
    bench.compact();
    let request = bench.send("and on").await;
    assert_eq!(request.system_prompt, prompt_with(TWO).text());
    assert!(told(&request).is_empty());
    assert_eq!(bench.count(renewed), 1);

    // It is the prompt the log names from then on.
    bench.resume(prompt_with(TWO));
    let next = bench.send("still").await;
    assert_eq!(next.system_prompt, prompt_with(TWO).text());
    assert!(told(&next).is_empty());
    assert_eq!(bench.count(renewed), 1);
}

/// The model would otherwise go by a prompt that is known to be out of date.
#[tokio::test]
async fn a_message_that_an_edit_took_out_is_told_again() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.reload(prompt_with(TWO)).await;
    bench.send("go on").await;
    let id = bench
        .events()
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::DeveloperMessage { msg_id, .. } => Some(msg_id.clone()),
            _ => None,
        });
    bench.session.emitter.commit(CommittedPayload::ContextEdit {
        edit: servo_agent_plugin_sdk::ContextEdit::drop_messages(vec![id.expect("a message")]),
    });
    let request = bench.send("and on").await;
    assert_eq!(request.system_prompt, prompt_with(ONE).text());
    assert_eq!(told(&request).len(), 1);
    assert_eq!(bench.count(renewed), 0);
}

#[tokio::test]
async fn a_session_in_another_directory_keeps_its_prompt_and_is_told_the_directory() {
    let mut bench = Bench::new(prompt_in("/one", ONE));
    let first = bench.send("hello").await;
    bench.resume(prompt_in("/two", TWO));
    let second = bench.send("go on").await;
    assert!(goes_on(&first, &second));
    let [text] = told(&second)[..] else {
        panic!("one message: {second:?}");
    };
    assert!(
        text.contains("You now work in /two.") && text.contains("no longer work in /one:"),
        "{text}"
    );
    assert!(text.ends_with("New skill:\n- b: two"), "{text}");

    // It is told once, and what was told is in the log.
    bench.resume(prompt_in("/two", TWO));
    let third = bench.send("and on").await;
    assert!(goes_on(&second, &third));
    assert_eq!(told(&third).len(), 1);

    // Back where it was, which the prompt says and the last message does not.
    bench.resume(prompt_in("/one", TWO));
    let fourth = bench.send("back").await;
    assert!(goes_on(&third, &fourth));
    let [_, text] = told(&fourth)[..] else {
        panic!("two messages: {fourth:?}");
    };
    assert!(
        text.contains("You now work in /one.") && text.contains("no longer work in /two:"),
        "{text}"
    );
    assert_eq!(
        bench.count(|it| matches!(
            it,
            EventPayload::Warning { .. } | EventPayload::PromptRenewed { .. }
        )),
        0
    );
}

#[tokio::test]
async fn a_compaction_in_another_directory_writes_a_prompt_that_names_it() {
    let mut bench = Bench::new(prompt_in("/one", ONE));
    bench.send("hello").await;
    bench.resume(prompt_in("/two", ONE));
    bench.send("go on").await;
    bench.compact();
    let request = bench.send("and on").await;
    assert_eq!(request.system_prompt, prompt_in("/two", ONE).text());
    assert!(told(&request).is_empty(), "{:?}", told(&request));
}

/// A person can do nothing with a warning that names the wrong cause.
#[tokio::test]
async fn a_resume_that_cannot_keep_the_prompt_says_why() {
    let warned = |bench: &Bench| {
        let events = bench.events();
        let said = events.iter().find_map(|event| match &event.payload {
            EventPayload::Warning { code, message, .. } if code == "prompt_cache" => {
                Some(message.clone())
            }
            _ => None,
        });
        said.expect("a warning")
    };
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.blobs = Arc::default();
    bench.resume(prompt_with(TWO));
    let said = warned(&bench);
    assert!(said.starts_with("the stored system prompt"), "{said}");

    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    let reopened = |caching, encoder| {
        let mut set = settings(bench.cwd.path());
        set.reasoning.caching = caching;
        let events = bench.events();
        let recorded = servo_agent_plugin_sdk::Transcript::from_events_ref(events.iter());
        crate::session::StandingPrompt::reopen(
            prompt_with(ONE),
            &events,
            recorded.session(),
            &set,
            encoder,
        )
        .cold
    };
    use crate::config::CacheMode::{Markers, Prefix};
    assert_eq!(
        reopened(Markers, None),
        ["the cache markers were turned on or off"]
    );
    assert_eq!(
        reopened(Prefix, Some(u32::MAX)),
        ["this version of Servo writes requests in another way"]
    );
    assert!(reopened(Prefix, None).is_empty());
}

/// A log from before layouts were kept cannot say what its prompt was made of.
#[tokio::test]
async fn a_log_that_kept_no_layout_gets_the_prompt_written_anew_once() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.log = bench.events();
    bench.keeps = Keeps::default();
    for event in &mut bench.log {
        if let EventPayload::SessionCreated {
            system_prompt_layout,
            ..
        } = &mut event.payload
        {
            *system_prompt_layout = None;
        }
    }
    bench.resume(prompt_with(TWO));
    let second = bench.send("go on").await;
    assert_eq!(second.system_prompt, prompt_with(TWO).text());
    bench.resume(prompt_with(ONE));
    let third = bench.send("and on").await;
    assert!(goes_on(&second, &third));
    assert_eq!(told(&third).len(), 1);
}

#[tokio::test]
async fn a_prompt_whose_text_is_lost_is_written_anew() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    bench.blobs = Arc::default();
    bench.resume(prompt_with(TWO));
    let request = bench.send("go on").await;
    assert_eq!(request.system_prompt, prompt_with(TWO).text());
}

/// The cache is lost either way, so the change goes where it is read best.
#[tokio::test]
async fn turning_cache_markers_on_writes_the_prompt_anew() {
    let mut bench = Bench::new(prompt_with(ONE));
    bench.send("hello").await;
    *bench.next.lock().unwrap() = prompt_with(TWO);
    let (next, provider) = (Arc::clone(&bench.next), Arc::clone(&bench.provider));
    let path = bench.cwd.path().to_path_buf();
    bench
        .session
        .set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&path, next.lock().unwrap().clone());
            fresh.provider = Arc::clone(&provider) as Arc<dyn Provider>;
            fresh.reasoning.caching = crate::config::CacheMode::Markers;
            Ok(fresh)
        })));
    bench.session.reload().await.expect("the reload succeeds");
    let request = bench.send("go on").await;
    assert_eq!(request.system_prompt, prompt_with(TWO).text());
    assert_eq!(bench.count(renewed), 1);
}

/// A command that is there while an app is.
struct Comes(Arc<std::sync::atomic::AtomicBool>);

#[async_trait]
impl servo_agent_plugin_sdk::Command for Comes {
    fn spec(&self) -> servo_agent_plugin_sdk::CommandSpec {
        servo_agent_plugin_sdk::CommandSpec::new("browser", "Use a web page", "browser")
    }

    fn available(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn invoke(
        &self,
        _: servo_agent_plugin_sdk::Invocation,
        _: servo_agent_plugin_sdk::CommandIo,
    ) -> servo_agent_plugin_sdk::Result<i32> {
        Ok(0)
    }
}

/// `bench` with a command that is not there yet, and what makes it come and go.
fn with_one_that_comes(bench: &mut Bench) -> Arc<std::sync::atomic::AtomicBool> {
    let is_there = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let comes: Arc<dyn servo_agent_plugin_sdk::Command> = Arc::new(Comes(Arc::clone(&is_there)));
    let spec = comes.spec();
    let command = servo_agent_plugin_sdk::RegisteredCommand::from_command("test", 0, spec, comes);
    let dispatcher = crate::dispatch::Dispatcher::start(
        None,
        Some(bench.cwd.path().join("bin")),
        &[],
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    dispatcher.keep_for_later(&[command]);
    bench.session.settings.dispatcher = Some(Arc::new(dispatcher));
    is_there
}

#[tokio::test]
async fn a_command_that_comes_is_told_after_the_message_and_needs_no_reload() {
    let mut bench = Bench::new(prompt_with(ONE));
    let is_there = with_one_that_comes(&mut bench);
    let set = |there| is_there.store(there, std::sync::atomic::Ordering::SeqCst);
    let shim = bench.cwd.path().join("bin/browser");
    let first = bench.send("hello").await;
    assert!(told(&first).is_empty() && !shim.is_symlink());

    set(true);
    let second = bench.send("look at the page").await;
    assert!(goes_on(&first, &second), "the cache of the prompt stays");
    let [.., Message::User { .. }, Message::Developer { content }] = &second.messages[..] else {
        panic!("right after the message: {second:?}");
    };
    assert!(
        content.ends_with("New command:\n- browser: Use a web page"),
        "{content}"
    );
    assert!(shim.is_symlink(), "and the shell finds it");
    let third = bench.send("and on").await;
    assert_eq!(told(&third).len(), 1, "said once");

    // It comes and goes between two messages, so there is nothing to say.
    set(false);
    set(true);
    assert_eq!(told(&bench.send("still").await).len(), 1);
    set(false);
    let gone = bench.send("without it").await;
    assert!(goes_on(&third, &gone));
    let [_, content] = told(&gone)[..] else {
        panic!("two messages: {gone:?}");
    };
    assert!(content.ends_with("command browser"), "{content}");
    set(true);
    assert_eq!(told(&bench.send("with it").await).len(), 3);
}

#[tokio::test]
async fn a_command_that_came_is_in_the_prompt_that_a_compaction_writes() {
    let mut bench = Bench::new(prompt_with(ONE));
    let is_there = with_one_that_comes(&mut bench);
    bench.send("hello").await;
    is_there.store(true, std::sync::atomic::Ordering::SeqCst);
    bench.send("go on").await;
    bench.compact();
    let request = bench.send("and on").await;
    assert!(
        request
            .system_prompt
            .contains("\n- browser: Use a web page")
    );
    assert!(told(&request).is_empty());
}
