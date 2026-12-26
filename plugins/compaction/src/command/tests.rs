use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_sdk::{
    ContextInfo, CreateOpts, EndReason, ForkOpts, Forked, HookOutcome, ListFilter, Listing, Opened,
    PickItem, PluginAdmin, PluginConfig, PluginListing, PluginToggle, ResumeOpts, Sessions,
    SettingEditReport, SwitchTo, Switched,
};

use super::*;
use crate::compact::tests::answers;
use crate::fake::{Fake, Summarizer, conversation, working_conversation};

/// Everything a command told the surface, in order.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    Printed(String),
    Progress(String),
    Notice(String),
    Warning(String),
}

/// A surface that keeps what it is told, over a manager that keeps what it is asked
/// to write.
#[derive(Default)]
struct Surface {
    told: Mutex<Vec<Told>>,
    edits: Mutex<Vec<SettingEdit>>,
    /// Refuses every edit, as an untrusted project is.
    refusal: Option<&'static str>,
    /// Finds the file already saying what is asked.
    unchanged: bool,
    /// Whether the command said that it did its work.
    done: AtomicBool,
}

struct Manager(Arc<Surface>);

struct Shown(Arc<Surface>);

impl Surface {
    fn told(&self) -> Vec<Told> {
        self.told.lock().unwrap().clone()
    }

    fn said(&self) -> String {
        match &self.told()[..] {
            [Told::Notice(text)] => text.clone(),
            other => panic!("one line said: {other:?}"),
        }
    }
}

#[async_trait]
impl PluginAdmin for Manager {
    async fn plugins(&self) -> Result<Vec<PluginListing>> {
        unreachable!()
    }

    async fn set_plugin_enabled(&self, _: &str, _: bool) -> Result<PluginToggle> {
        unreachable!()
    }

    async fn set_plugin_enabled_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        _: &str,
        _: bool,
    ) -> Result<PluginToggle> {
        unreachable!()
    }

    async fn edit_plugin_setting(&self, edit: &SettingEdit) -> Result<SettingEditReport> {
        if let Some(refusal) = self.0.refusal {
            return Err(Error::Invalid(refusal.to_owned()));
        }
        self.0.edits.lock().unwrap().push(edit.clone());
        let file = match edit.scope {
            ConfigScope::User => "/home/me/.servo/config.json",
            _ => "/repo/.servo.json",
        };
        Ok(SettingEditReport::new(PathBuf::from(file)).with_changed(!self.0.unchanged))
    }
}

#[async_trait]
impl Sessions for Manager {
    async fn create(&self, _: CreateOpts) -> Result<Opened> {
        unreachable!()
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        unreachable!()
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        unreachable!()
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        unreachable!()
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        unreachable!()
    }
}

#[async_trait]
impl FrontendServices for Shown {
    fn print(&self, markdown: &str) {
        self.tell(Told::Printed(markdown.to_owned()));
    }

    fn warn(&self, warning: &Warning) {
        self.tell(Told::Warning(warning.message.clone()));
    }

    fn notice(&self, _: NoticeKind, message: &str) {
        self.tell(Told::Notice(message.to_owned()));
    }

    fn progress(&self, _: NoticeKind, message: &str) {
        self.tell(Told::Progress(message.to_owned()));
    }

    fn done(&self) {
        self.0.done.store(true, Ordering::SeqCst);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        unreachable!()
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        unreachable!()
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        Arc::new(Manager(Arc::clone(&self.0)))
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        Some(Arc::new(Manager(Arc::clone(&self.0))))
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        unreachable!()
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

impl Shown {
    fn tell(&self, told: Told) {
        self.0.told.lock().unwrap().push(told);
    }
}

fn command() -> Compact {
    Compact {
        settings: Settings::default(),
        auto: Arc::new(AutoSetting::new(false, &PluginConfig::default())),
        activity: Activity::default(),
    }
}

/// Type `/compact <args>` at `surface`, over `session`.
async fn typed(
    command: &Compact,
    args: &str,
    session: &Arc<Fake>,
    surface: Surface,
) -> (Result<()>, Arc<Surface>) {
    let surface = Arc::new(surface);
    let ran = command
        .run(args, &Shown(Arc::clone(&surface)), session.clone())
        .await;
    (ran, surface)
}

#[tokio::test]
async fn a_compaction_shows_that_it_runs_and_then_what_it_came_to() {
    let session = Fake::new(working_conversation(), answers("so far"));

    let (ran, surface) = typed(&command(), "", &session, Surface::default()).await;

    ran.expect("runs");
    let [Told::Progress(running), Told::Notice(done)] = &surface.told()[..] else {
        panic!("{:?}", surface.told());
    };
    assert_eq!(running, "Compaction is running...");
    assert!(
        done.starts_with("Compaction complete, compacted 7,000 tokens down to ~"),
        "{done}"
    );
    assert!(done.ends_with("across 3 messages."), "{done}");
}

#[tokio::test]
async fn a_failure_says_so_and_that_nothing_changed() {
    let session = Fake::new(
        working_conversation(),
        Summarizer::Fails("no route".to_owned()),
    );

    let (_, surface) = typed(&command(), "", &session, Surface::default()).await;

    let told = surface.told();
    let [Told::Progress(_), Told::Warning(warning)] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        warning.contains("changed nothing") && warning.contains("no route"),
        "{warning}"
    );
    let logged = session.logged.lock().unwrap().clone();
    let [(code, kept)] = &logged[..] else {
        panic!("{logged:?}");
    };
    assert_eq!(code, "compaction");
    assert!(kept.contains("no route"), "{kept}");
    assert!(session.edits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn with_nothing_to_do_nothing_is_said_to_run() {
    let session = Fake::new(ContextInfo::default(), answers("x"));

    let (_, surface) = typed(&command(), "", &session, Surface::default()).await;

    let told = surface.told();
    let [Told::Notice(notice)] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(notice.contains("nothing to compact"), "{notice}");
    assert!(session.asked.lock().unwrap().is_empty());
}

/// A hook's refusal is a warning and not a notice: it is the command not doing what was
/// asked, which a surface holding lines behind it has to be able to tell.
#[tokio::test]
async fn a_hook_that_refuses_is_warned_about_and_nothing_is_said_to_run() {
    let mut session = Fake::new(working_conversation(), answers("so far"));
    Arc::get_mut(&mut session).unwrap().pre_verdict = HookOutcome::Block {
        reason: "freeze window".to_owned(),
    };

    let (_, surface) = typed(&command(), "", &session, Surface::default()).await;

    let told = surface.told();
    let [Told::Warning(warning)] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        warning.contains("compaction was blocked by a hook: freeze window"),
        "{warning}"
    );
    assert!(session.asked.lock().unwrap().is_empty());
}

/// The word names the strategy for this run, over whatever is configured.
#[tokio::test]
async fn full_and_messages_pick_the_strategy_for_one_run() {
    let configured_full = Compact {
        settings: Settings {
            strategy: Strategy::FullWindow,
            ..Settings::default()
        },
        ..command()
    };
    for (command, args, edits) in [
        (command(), "full", 1),
        (configured_full.clone(), "messages", 2),
        (configured_full, "", 1),
        (command(), "", 2),
    ] {
        let session = Fake::new(working_conversation(), answers("so far"));

        typed(&command, args, &session, Surface::default())
            .await
            .0
            .expect("runs");

        assert_eq!(session.edits.lock().unwrap().len(), edits, "{args:?}");
    }
}

#[test]
fn auto_reads_its_words_in_any_order_and_means_on_in_the_project() {
    let auto = |on, scope| Asked::Auto { on, scope };
    for (args, asked) in [
        ("auto", auto(true, ConfigScope::Project)),
        ("auto on", auto(true, ConfigScope::Project)),
        ("auto off", auto(false, ConfigScope::Project)),
        ("auto -g", auto(true, ConfigScope::User)),
        ("auto --global", auto(true, ConfigScope::User)),
        ("auto off -g", auto(false, ConfigScope::User)),
        ("  auto   --global  off ", auto(false, ConfigScope::User)),
    ] {
        assert_eq!(parse(args).unwrap(), asked, "{args:?}");
    }
}

#[test]
fn anything_else_is_refused_with_the_usage() {
    for args in [
        "now",
        "-g",
        "on",
        "full messages",
        "full -g",
        "messages auto",
        "auto maybe",
        "auto on off",
        "auto on on",
        "auto -g --global",
    ] {
        let error = parse(args).unwrap_err().to_string();
        assert!(error.contains("usage: /compact"), "{args:?}: {error}");
    }
}

#[tokio::test]
async fn auto_writes_the_projects_config_and_applies_from_the_next_turn() {
    let session = Fake::new(conversation(), answers("x"));
    let command = command();

    let (ran, surface) = typed(&command, "auto", &session, Surface::default()).await;

    ran.expect("runs");
    let edits = surface.edits.lock().unwrap().clone();
    let [edit] = &edits[..] else {
        panic!("one edit: {edits:?}");
    };
    assert_eq!(
        (edit.plugin.as_str(), &edit.path[..], edit.scope),
        ("compaction", &["auto".to_owned()][..], ConfigScope::Project)
    );
    assert_eq!(edit.change, SettingChange::Set(true.into()));
    assert!(command.auto.is_on(), "with no reload");
    let said = surface.said();
    assert!(said.contains("set to on in /repo/.servo.json"), "{said}");
    assert!(said.contains("reaches 90%"), "{said}");
    assert!(said.contains("servo trust grant"), "{said}");
    assert!(session.asked.lock().unwrap().is_empty(), "nothing compacts");
}

#[tokio::test]
async fn auto_global_writes_the_users_config_and_says_nothing_about_trust() {
    let session = Fake::new(conversation(), answers("x"));
    let command = command();
    let (on, _) = typed(&command, "auto -g", &session, Surface::default()).await;
    on.expect("turns on");

    let (_, surface) = typed(&command, "auto off -g", &session, Surface::default()).await;

    assert!(!command.auto.is_on());
    let said = surface.said();
    assert!(
        said.contains("set to off in /home/me/.servo/config.json"),
        "{said}"
    );
    assert!(!said.contains("trust"), "{said}");
}

#[tokio::test]
async fn a_file_that_already_says_so_is_reported_as_it_was() {
    let session = Fake::new(conversation(), answers("x"));
    let surface = Surface {
        unchanged: true,
        ..Surface::default()
    };

    let (_, surface) = typed(&command(), "auto", &session, surface).await;

    let said = surface.said();
    assert!(said.contains("already on in /repo/.servo.json"), "{said}");
    assert!(!said.contains("trust"), "the file did not change: {said}");
}

#[tokio::test]
async fn a_project_that_says_otherwise_wins_over_the_users_config() {
    let session = Fake::new(conversation(), answers("x"));
    let command = command();
    let (off, _) = typed(&command, "auto off", &session, Surface::default()).await;
    off.expect("turns off");

    let (_, surface) = typed(&command, "auto on -g", &session, Surface::default()).await;

    assert!(!command.auto.is_on());
    let said = surface.said();
    assert!(
        said.contains("It stays off in this session, because /repo/.servo.json"),
        "{said}"
    );
}

#[tokio::test]
async fn a_refused_edit_is_the_commands_error_and_changes_nothing() {
    let session = Fake::new(conversation(), answers("x"));
    let command = command();
    let surface = Surface {
        refusal: Some("the project is not trusted"),
        ..Surface::default()
    };

    let (ran, surface) = typed(&command, "auto", &session, surface).await;

    assert!(ran.unwrap_err().to_string().contains("not trusted"));
    assert!(surface.told().is_empty());
    assert!(!command.auto.is_on());
}

/// The file says what was asked, whether or not it did before or another one wins.
#[tokio::test]
async fn an_automatic_compaction_that_was_set_is_work_done() {
    let session = Fake::new(conversation(), answers("x"));
    let command = command();
    for (args, unchanged) in [("auto", false), ("auto", true), ("auto off -g", false)] {
        let surface = Surface {
            unchanged,
            ..Surface::default()
        };
        let (ran, surface) = typed(&command, args, &session, surface).await;
        ran.expect("runs");
        assert!(surface.done.load(Ordering::SeqCst), "/compact {args}");
    }
}

#[tokio::test]
async fn an_automatic_compaction_that_was_not_set_is_not_work_done() {
    let session = Fake::new(conversation(), answers("x"));
    for args in ["auto", "auto maybe"] {
        let surface = Surface {
            refusal: Some("the project is not trusted"),
            ..Surface::default()
        };
        let (ran, surface) = typed(&command(), args, &session, surface).await;
        ran.expect_err("refused");
        assert!(!surface.done.load(Ordering::SeqCst), "/compact {args}");
    }
}

#[test]
fn the_command_can_be_cancelled_while_it_waits_for_the_summarizer() {
    assert!(command().cancellable());
}

#[test]
fn the_command_documents_every_word_it_takes() {
    let command = command();
    assert_eq!(command.name(), "compact");
    assert!(!command.summary().is_empty() && !command.details().is_empty());
    let documented: Vec<String> = command
        .subcommands()
        .into_iter()
        .map(|doc| doc.name)
        .collect();
    assert_eq!(documented, ["full", "messages", "auto"]);
    for word in documented {
        assert!(command.usage().contains(&word), "{word}");
        assert!(parse(&word).is_ok(), "{word}");
    }
}
