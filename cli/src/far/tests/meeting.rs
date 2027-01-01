//! What a terminal has of another machine, over a real `servo rpc` that a home of its own
//! stands in for.

use servo_agent_plugin_sdk::protocol::PermissionMode;
use servo_agent_plugin_sdk::{
    CommandDoc, ConfigAdmin as _, CreateOpts, EndReason, FrontendServices, Input, NewSession,
    PickItem, Preview, ResumeOpts, Sessions, SlashCommandEntry, SlashCommandOptions, StartupStep,
    SwitchTo, Switched, ThemeAdmin as _, UsageNews, UsageQuery, Warning,
};

use super::*;
use crate::app::Given;
use crate::far::link::Connection;
use crate::host::tests::{STORED, at_home};
use crate::manager::Launch;
use crate::rpc;
use crate::tests::store_session;

/// The terminal that `terminal` asks for, on the machine whose home is in `root`.
async fn attached(root: &Path, terminal: &TerminalArgs) -> Result<Attached, Fail> {
    let (near, far) = tokio::io::duplex(1 << 16);
    rpc::tests::serve(root, far);
    let (from, into) = tokio::io::split(near);
    let (link, _) = Link::greet("mini", from, into).await.expect("it answers");
    Attached::over(link, Some(root.to_owned()), "mini", terminal).await
}

fn manager() -> Arc<Manager> {
    let launch = Launch {
        frontend: "terminal".to_owned(),
        resume: None,
    };
    Arc::new(Manager::for_surface(launch, Given::default()))
}

/// What a terminal is given to work with, with the command `/update` of its own.
fn host_of(attached: Attached) -> FrontendHost {
    let own = SlashCommandEntry::new(
        Arc::new(Plain("update")),
        SlashCommandOptions::new().for_surface(),
    );
    let own = Own::of(&[Arc::new(own)], &[], &[]);
    attached.host(
        own,
        Presentation::default(),
        ModelNames::default(),
        manager(),
    )
}

/// Say that the project is trusted, if that is asked.
async fn settles(host: &FrontendHost) {
    let control = host.control().expect("it has one");
    if let StartupStep::Ask(_) = control.startup().await.expect("it answers") {
        let answer = control.answer_startup(true).await.expect("it is trusted");
        assert!(answer.proceed);
    }
}

#[derive(Default)]
struct Said(std::sync::Mutex<Vec<Warning>>);

#[async_trait::async_trait]
impl FrontendServices for Said {
    fn print(&self, _: &str) {}

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("no command here asks for them")
    }

    async fn switch_to(&self, _: SwitchTo) -> servo_agent_plugin_sdk::Result<Switched> {
        unreachable!("no command here goes to another")
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}

    fn warn(&self, warning: &Warning) {
        self.0.lock().expect("not poisoned").push(warning.clone());
    }

    async fn ask(&self, _: &str) -> servo_agent_plugin_sdk::Result<String> {
        Ok(String::new())
    }

    async fn pick(
        &self,
        _: &str,
        _: Vec<PickItem>,
    ) -> servo_agent_plugin_sdk::Result<Option<usize>> {
        Ok(None)
    }
}

#[test]
fn a_new_session_works_there_and_the_next_one_beside_it() {
    at_home(
        "far::tests::meeting::a_new_session_works_there_and_the_next_one_beside_it",
        |root| async move {
            let terminal = TerminalArgs {
                folder: Some("project".into()),
                name: Some("The shed".to_owned()),
                ..TerminalArgs::default()
            };
            let attached = attached(&root, &terminal).await.expect("it connects");
            assert_eq!(attached.resume, None);
            assert_eq!(attached.machine.name, "mini");
            let host = host_of(attached);
            settles(&host).await;

            let (sessions, control) = (host.sessions(), host.control().expect("it has one"));
            let opts = || CreateOpts::none();
            let first = sessions.create(opts()).await.expect("it opens").session;
            let folder = root.join("project").canonicalize().expect("a folder");
            let cwd = first.cwd().expect("it works somewhere");
            assert_eq!(cwd.canonicalize().expect("a folder"), folder);
            let placed = control.before_first_send(&first).await.expect("it stays");
            assert!(matches!(
                placed,
                servo_agent_plugin_sdk::Placed::Kept { .. }
            ));

            // The next one can name no folder here, so it works in the same one there.
            let next = sessions.create(opts()).await.expect("it opens").session;
            assert_ne!(next.id(), first.id());
            assert_eq!(next.cwd(), first.cwd());

            let surfaces = host.surfaces().expect("it has them");
            assert_eq!(surfaces.presentation(&folder), Presentation::default());
            surfaces.model_names(&folder);
            assert!(surfaces.prompt_adornments(&first).is_some());
            assert!(surfaces.statuses(&first).is_some());
            let commands = surfaces.slash_commands(&first).expect("it has them");
            let mut update = commands.iter().filter(|it| it.name() == "update");
            let update = update.next().expect("it is listed");
            assert_eq!(update.doc().summary, "update");
            let said = Said::default();
            let ran = update.run("", &said, Arc::clone(&first)).await;
            ran.expect("it says why");
            let said = said.0.into_inner().expect("not poisoned");
            let why = "/update cannot reach mini, so it did nothing";
            assert_eq!(said[0].message, why);

            let ended = sessions.close(next, EndReason::Completed).await;
            ended.expect("it ends");
            let left = sessions.leave(first, EndReason::Completed).await;
            left.expect("it goes on");
        },
    );
}

#[test]
fn a_stored_session_is_found_and_opened_once() {
    at_home(
        "far::tests::meeting::a_stored_session_is_found_and_opened_once",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let named = |words: &str| TerminalArgs {
                resume: Some(Reopen::Named(words.to_owned())),
                permissions: Some(PermissionMode::Manual),
                ..TerminalArgs::default()
            };
            assert!(attached(&root, &named("no such title")).await.is_err());
            let latest = TerminalArgs {
                resume: Some(Reopen::Latest),
                ..TerminalArgs::default()
            };
            let latest = attached(&root, &latest).await.expect("it is there");
            let stored = Some(ResumeTarget::Id(STORED.to_owned()));
            assert_eq!(latest.resume, stored);

            let host = host_of(attached(&root, &named(STORED)).await.expect("it is there"));
            settles(&host).await;
            let resume = || {
                let target = ResumeTarget::Id(STORED.to_owned());
                ResumeOpts::new(target, "/a/folder/of/this/machine")
            };
            let opened = host.sessions().resume(resume()).await.expect("it opens");
            assert_eq!(opened.session.id().as_str(), STORED);
            let mode = opened.session.permissions().await.expect("it says").mode;
            assert_eq!(mode, PermissionMode::Manual);
            let again = host.sessions().resume(resume()).await;
            let again = again.expect_err("it is on screen").to_string();
            assert!(again.contains("is open here already"), "{again}");
            let sessions = host.sessions();
            let ended = sessions.close(opened.session, EndReason::Completed).await;
            ended.expect("it ends");
        },
    );
}

#[test]
fn a_setting_is_written_on_the_machine_that_it_is_about() {
    at_home(
        "far::tests::meeting::a_setting_is_written_on_the_machine_that_it_is_about",
        |root| async move {
            let (link, mut mini) = There::greeted("").await;
            let settings = Settings::new(Arc::new(Connection::new(link)), manager());
            let config = root.join("home/.servo/config.json");
            let set = settings.config_set("theme", "\"light\"").await;
            set.expect("it is written here");
            let written = std::fs::read_to_string(&config).expect("read");
            assert!(written.contains("light"), "{written}");
            let theme = settings.config_get("theme").await.expect("read here");
            assert_eq!(theme, Some(json!("light")));
            let listed = settings.config_list().await.expect("listed here");
            assert!(listed.iter().any(|entry| entry.key == "theme"));
            settings.config_unset("theme").await.expect("gone here");
            assert!(!settings.themes().await.expect("read").entries.is_empty());
            settings.theme("light").await.expect("a theme");

            let changed = json!({"key": "model.default", "changed": true, "apply": "next_session"});
            let answers = async {
                for method in ["config.set", "config.unset"] {
                    let asked = mini.hears(method).await;
                    assert_eq!(asked["params"]["key"], "model.default");
                    mini.answers(&asked, changed.clone()).await;
                }
                let asked = mini.hears("config.list").await;
                mini.answers(&asked, json!({"settings": []})).await;
            };
            let asks = async {
                let set = settings.config_set("model.default", "\"a/b\"").await;
                let unset = settings.config_unset("model.default").await;
                (set, unset, settings.config_get("model.default").await)
            };
            let ((set, unset, got), ()) = tokio::join!(asks, answers);
            let written = std::fs::read_to_string(&config).expect("read");
            assert!(!written.contains("a/b"), "nothing of it is here: {written}");
            assert!(set.expect("it is set there").changed);
            assert!(unset.expect("it is gone there").changed);
            assert_eq!(got.expect("it is read there"), None);
        },
    );
}

#[test]
fn the_list_does_there_what_it_does_here() {
    at_home(
        "far::tests::meeting::the_list_does_there_what_it_does_here",
        |root| async move {
            let project = root.join("project");
            store_session(&root, STORED, &project.to_string_lossy());
            let terminal = TerminalArgs {
                on: Some("mini".to_owned()),
                ..TerminalArgs::default()
            };
            let attached = attached(&root, &terminal).await;
            let attached = attached.expect("it connects");
            assert!(attached.lists);
            let link = attached.far.connection().now();
            let host = host_of(attached);
            settles(&host).await;
            let library = host.library().expect("it has one");
            let storage = host.storage().expect("it has one");

            let stored = SessionId::new(STORED);
            let seen = library.preview(&stored).await.expect("it is read");
            assert!(matches!(seen, Preview::Stored(_)));
            assert!(storage.keep(&stored, true).await.expect("it is kept"));
            assert!(library.stored().await.expect("read").kept.contains(&stored));
            storage.keep(&stored, false).await.expect("it is not");
            storage.storage().await.expect("it is measured");
            let mut usage = library.usage(UsageQuery::new()).await.expect("read");
            let report = futures::StreamExt::next(&mut usage).await;
            assert!(matches!(report, Some(Ok(UsageNews::Report(_)))));

            let control = host.control().expect("it has one");
            control.startup_in(&project).await.expect("it answers");
            let answer = control.answer_startup(true).await;
            assert!(answer.expect("it is trusted").proceed);
            // The Servo there may not know of such a limit, and would leave it out.
            let one = NewSession::default()
                .with_cwd(project.clone())
                .with_only_command("mcp-jira");
            let refused = library.start(one, "tidy up").await;
            let refused = refused.expect_err("not from here").to_string();
            assert!(refused.contains("only on its own machine"), "{refused}");
            let id = {
                let new = NewSession::default().with_cwd(project.clone());
                library.start(new, "tidy up").await.expect("it starts")
            };
            // It is listed once its first message is stored.
            let is_listed = async {
                while library.running().await.expect("read").is_empty() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            };
            let waited = tokio::time::timeout(std::time::Duration::from_secs(20), is_listed);
            waited.await.expect("it runs");
            let seen = library.preview(&id).await.expect("it runs");
            let Preview::Running(seen) = seen else {
                panic!("it is not read from its log")
            };
            assert_eq!(seen.id(), id);
            library
                .send(&id, Input::new("and sweep"))
                .await
                .expect("it is taken");

            let all = rows(&link, false, false, 9).await.expect("listed");
            assert_eq!(all.len(), 2);
            let running = rows(&link, true, false, 9).await.expect("listed");
            assert_eq!(running.len(), 1);
            assert_eq!(running[0].meta.id, id);
            for json in [true, false] {
                let printed = crate::sessions::print_there(&all, json);
                assert_eq!(printed.expect("it is printed"), 0);
            }

            library.stop(&id).await.expect("it ends");
            let deletion = library.deletion(&stored).await.expect("it is weighed");
            library.delete(&deletion).await.expect("it is gone");
            let left = library.stored().await.expect("read").listing.entries;
            assert!(left.iter().all(|entry| entry.id != stored));
        },
    );
}
