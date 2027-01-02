mod environment;
mod library;
mod moving;
mod renewing;

use std::path::Path;
use std::time::Duration;

use serde_json::json;
use servo_agent_core::connection::{Client, RemoteSession};
use servo_agent_core::{ProjectConfigPolicy, ProjectContent, SessionStore};
use servo_agent_core::{TrustStore, host::HostState};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello};
use servo_agent_plugin_sdk::{
    CommandActivity, FrontendServices, OpenOptions, Placed, SlashCommand, SlashCommandOptions,
    WorktreeChoice,
};

use super::super::tests::{
    STORED, at_home, effort, eventually, files, hang, posing, program, runs, scripted, store_agent,
};
use super::*;
use crate::app::Given;
use crate::assemble::First;
use crate::checkouts::write;
use crate::host::SERVO_VERSION;
use crate::manager::Launch;
use crate::tests::store_session;
use crate::worktree::testing::repository;

fn hosted(root: &Path) -> Hosted {
    let manager = Manager::with_policy(ProjectConfigPolicy::RequireTrust);
    let hosts = Hosts::new(root.join("home/.servo"), program(root));
    let commands = [own("new", &["model"]), Arc::new(for_a_session("mine"))];
    Hosted::new(
        Arc::new(manager),
        hosts,
        Own::of(&commands, &[Arc::new(Says)], &[]),
    )
}

/// A status of the terminal's.
struct Says;

impl StatusContribution for Says {
    fn id(&self) -> &str {
        "says"
    }

    fn status(&self) -> Option<String> {
        Some("Downloading".to_owned())
    }
}

/// A command of the terminal's.
struct OfTerminal(&'static str, &'static [&'static str]);

fn for_a_session(name: &'static str) -> SlashCommandEntry {
    SlashCommandEntry::new(
        Arc::new(OfTerminal(name, &[])),
        SlashCommandOptions::default(),
    )
}

fn own(name: &'static str, aliases: &'static [&'static str]) -> Arc<SlashCommandEntry> {
    let options = SlashCommandOptions::new().for_surface();
    Arc::new(SlashCommandEntry::new(
        Arc::new(OfTerminal(name, aliases)),
        options,
    ))
}

#[async_trait]
impl SlashCommand for OfTerminal {
    fn name(&self) -> &str {
        self.0
    }

    fn aliases(&self) -> Vec<&str> {
        self.1.to_vec()
    }

    fn summary(&self) -> &str {
        "The terminal's"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _: &str,
        _: &dyn FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

fn new_in(root: &Path) -> CreateOpts {
    CreateOpts::none().with_cwd(root.join("project"))
}

fn stored(root: &Path, id: &str) -> ResumeOpts {
    ResumeOpts::new(ResumeTarget::Id(id.to_owned()), root.join("project"))
}

fn pid(root: &Path, id: &SessionId) -> Option<u32> {
    let record = files(root).find(id).expect("it can be read");
    record.map(|record| record.pid)
}

#[test]
fn a_session_that_is_closed_ends_with_its_host() {
    at_home(
        "host::hosted::tests::a_session_that_is_closed_ends_with_its_host",
        |root| async move {
            let sessions = hosted(&root);
            let session = sessions
                .create(new_in(&root))
                .await
                .expect("it opens")
                .session;
            let pid = pid(&root, &session.id()).expect("it has a host");
            let project = root.join("project").canonicalize().expect("a folder");
            assert_eq!(session.cwd(), Some(project));
            // It works where it was made, and is asked about that before the first prompt.
            assert!(matches!(
                sessions.before_first_send(&session).await,
                Ok(Placed::Kept { note: None })
            ));
            let holder = sessions.holder(&session.id()).await.expect("it is known");
            assert_eq!(holder, Some(pid));

            sessions
                .close(Arc::clone(&session), EndReason::Completed)
                .await
                .expect("it ends");
            assert!(session.activity().ended);
            eventually("the host is gone", || !runs(pid)).await;
            // One that has ended is closed already.
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it is over");
        },
    );
}

/// Who else is there is for the host to say: what this terminal heard of it can be old.
#[test]
fn a_session_that_another_terminal_has_is_not_ended_by_closing_it() {
    at_home(
        "host::hosted::tests::a_session_that_another_terminal_has_is_not_ended_by_closing_it",
        |root| async move {
            let sessions = hosted(&root);
            let opened = sessions.create(new_in(&root)).await.expect("it opens");
            let session = opened.session;
            let id = session.id();
            let host = files(&root)
                .find(&id)
                .expect("read")
                .expect("it has a host");
            let hello = Hello::new(ClientKind::Surface, SERVO_VERSION);
            let connected = Client::connect(&host.socket, hello).await;
            let other = RemoteSession::join(connected.expect("it is greeted")).await;
            let other = other.expect("it is joined");

            sessions
                .close(Arc::clone(&session), EndReason::Completed)
                .await
                .expect("it is left");
            assert!(!session.activity().ended);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(runs(host.pid));

            assert!(!other.leave_ending().await.expect("it ends"));
            eventually("the host is gone", || !runs(host.pid)).await;
        },
    );
}

#[test]
fn a_session_that_is_left_goes_on_and_is_joined_again() {
    at_home(
        "host::hosted::tests::a_session_that_is_left_goes_on_and_is_joined_again",
        |root| async move {
            store_session(
                &root,
                STORED,
                &root
                    .join("project")
                    .canonicalize()
                    .expect("a folder")
                    .to_string_lossy(),
            );
            let sessions = hosted(&root);
            // By the start of its ID, as a person types it.
            let opened = sessions
                .resume(stored(&root, &STORED[..8]))
                .await
                .expect("it opens");
            let id = opened.session.id();
            let host = pid(&root, &id).expect("it has a host");
            // The handle can still be held by somebody when the session is opened again.
            let left = opened.session;
            sessions
                .leave(Arc::clone(&left), EndReason::Completed)
                .await
                .expect("it is left");
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(runs(host));
            assert!(!left.activity().ended);

            let latest = ResumeOpts::new(ResumeTarget::Latest, root.join("project"));
            let again = sessions.resume(latest).await.expect("it is joined").session;
            assert_eq!(again.id(), id);
            assert_eq!(pid(&root, &id), Some(host));

            // Closing the first of two that show the same session would end the other.
            let refused = sessions.resume(stored(&root, STORED)).await.unwrap_err();
            assert!(matches!(refused, Error::Locked(_)), "{refused}");

            sessions
                .close(again, EndReason::Completed)
                .await
                .expect("it ends");
            eventually("the host is gone", || !runs(host)).await;
        },
    );
}

#[test]
fn a_session_that_is_not_there_is_no_session_to_open_or_close() {
    at_home(
        "host::hosted::tests::a_session_that_is_not_there_is_no_session_to_open_or_close",
        |root| async move {
            let sessions = hosted(&root);
            let absent = sessions.resume(stored(&root, STORED)).await.unwrap_err();
            assert!(
                matches!(&absent, Error::Invalid(why) if why == crate::manager::NO_SESSION),
                "{absent}"
            );

            let session = sessions
                .create(new_in(&root))
                .await
                .expect("it opens")
                .session;
            let host = pid(&root, &session.id());
            // The one another terminal opened is not this one's to end, whatever its ID.
            let refused = hosted(&root)
                .close(Arc::clone(&session), EndReason::Completed)
                .await;
            assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
            assert_eq!(pid(&root, &session.id()), host);
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

/// The session it runs in is another one, which nobody said to change.
#[test]
fn what_is_asked_for_with_an_agent_is_not_put_on_the_session_it_runs_in() {
    at_home(
        "host::hosted::tests::what_is_asked_for_with_an_agent_is_not_put_on_the_session_it_runs_in",
        |root| async move {
            const AGENT: &str = "20261218-100000-a001";
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            store_agent(&root, AGENT, STORED);
            let store = SessionStore::new(root.join("home/.servo"));
            let lock = store.lock_only(&SessionId::new(AGENT)).expect("it is free");
            let (file, _listener) = posing(&root, std::process::id());

            let sessions = hosted(&root);
            let on_a_model = stored(&root, AGENT).with_model("fixture/other");
            let mut thinking = stored(&root, AGENT);
            thinking.open.effort = effort("high");
            for opts in [on_a_model, thinking] {
                let refused = sessions.resume(opts).await.unwrap_err();
                assert!(matches!(refused, Error::Locked(_)), "{refused}");
                let way = format!("servo session resume {STORED}");
                assert!(refused.to_string().contains(&way), "{refused}");
            }
            file.remove().expect("removed");
            drop(lock);
        },
    );
}

/// The terminal has loaded the commands for a session as well, and does not run those.
#[test]
fn a_terminal_has_the_commands_of_the_host_beside_its_own() {
    at_home(
        "host::hosted::tests::a_terminal_has_the_commands_of_the_host_beside_its_own",
        |root| async move {
            let sessions = hosted(&root);
            let session = sessions
                .create(new_in(&root))
                .await
                .expect("it opens")
                .session;
            let commands = || {
                let commands = sessions.slash_commands(&session).expect("it is here");
                let of = |command: &Arc<SlashCommandEntry>| {
                    (command.name().to_owned(), command.is_for_surface())
                };
                commands.iter().map(of).collect::<Vec<_>>()
            };
            eventually("the host tells of its commands", || commands().len() > 1).await;
            let has = |name: &str, own| commands().contains(&(name.to_owned(), own));
            // The host has the first of these too, and one with the other name of it.
            assert_eq!(commands()[0], ("new".to_owned(), true));
            assert!(!has("new", false) && !has("model", false));
            assert!(has("effort", false) && has("config", false));

            assert!(!has("mine", false));

            let statuses = sessions.statuses(&session).expect("it is here");
            let said: Vec<_> = statuses.iter().map(|status| status.status()).collect();
            assert_eq!(said, [None, Some("Downloading".to_owned())]);
            assert!(sessions.prompt_adornments(&session).is_some());
            // Another terminal has its own handle of it.
            let other = hosted(&root);
            assert!(other.slash_commands(&session).is_none());
            assert!(other.statuses(&session).is_none());
            assert!(other.prompt_adornments(&session).is_none());
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

/// `-m`, `--effort`, and `--worktree`, for a session that is new.
#[test]
fn a_new_session_is_what_the_command_line_says() {
    at_home(
        "host::hosted::tests::a_new_session_is_what_the_command_line_says",
        |root| async move {
            let project = root.join("project").canonicalize().expect("a folder");
            repository(&project, false);
            let sessions = hosted(&root);
            let mut asked = new_in(&root)
                .with_model("mock/other".to_owned())
                .with_open(OpenOptions::default().with_effort(effort("high").expect("one")));
            asked.worktree = WorktreeChoice::New(Some("shed".to_owned()));
            let opened = sessions.create(asked).await.expect("it opens");
            let session = opened.session;
            assert_eq!(session.model(), "mock/other");
            assert_eq!(session.reasoning().effort.as_deref(), Some("high"));
            let cwd = session.cwd().expect("a folder");
            assert!(cwd != project && cwd.ends_with("shed"), "{cwd:?}");
            // The person is told where it works, as when nothing is between them.
            assert_eq!(opened.notes.len(), 1, "{:?}", opened.notes);
            assert!(opened.notes[0].contains("shed"), "{:?}", opened.notes);
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

/// `-m` and `--effort`, for one that is stored.
#[test]
fn a_stored_session_thinks_as_hard_as_the_command_line_says() {
    at_home(
        "host::hosted::tests::a_stored_session_thinks_as_hard_as_the_command_line_says",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let sessions = hosted(&root);
            let with = |level: &str| {
                let open = OpenOptions::default().with_effort(effort(level).expect("one"));
                stored(&root, STORED).with_open(open)
            };
            let refused = sessions.resume(with("extreme")).await.unwrap_err();
            assert!(refused.to_string().contains("extreme"), "{refused}");
            assert!(files(&root).list().expect("read").hosts.is_empty());

            let asked = with("low").with_model("mock/other".to_owned());
            let session = sessions.resume(asked).await.expect("it opens").session;
            assert_eq!(session.model(), "mock/other");
            assert_eq!(session.reasoning().effort.as_deref(), Some("low"));
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

/// Later ones are opened minutes or hours after, and look at the project themselves.
#[test]
fn a_host_is_told_what_was_answered_and_only_the_first_what_was_found() {
    at_home(
        "host::hosted::tests::a_host_is_told_what_was_answered_and_only_the_first_what_was_found",
        |root| async move {
            let config = root.join("home/.servo/config.json");
            let mut own: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&config).expect("read")).expect("JSON");
            own["trust"] = json!({"deny_behavior": "no_config"});
            write(&config, &own.to_string());
            let project = root.join("project");
            write(&project.join("SKILL.md"), "a skill");
            // A host that ends once it knows what to open.
            let told = root.join("told");
            let program = scripted(&root, &format!("echo running; cat > '{}'", told.display()));
            let found = ProjectContent::resolve(&project).expect("a project");
            let found =
                json!({ found.root().as_path().to_str().expect("utf8"): { "Ok": found.files() } });

            for (accept, policy) in [
                (false, ProjectConfigPolicy::IgnoreUntrusted),
                (true, ProjectConfigPolicy::RequireTrust),
            ] {
                let launch = Launch {
                    frontend: "tui".to_owned(),
                    resume: None,
                };
                let manager = Arc::new(Manager::for_surface(launch, Given::default()));
                let hosts = Hosts::new(root.join("home/.servo"), program.clone());
                let sessions = Hosted::new(manager, hosts, Own::default());
                let asked = sessions.startup().await.expect("settled");
                assert!(matches!(asked, StartupStep::Ask(_)), "{asked:?}");
                sessions.answer_startup(accept).await.expect("answered");

                for found in [found.clone(), json!({})] {
                    sessions.create(new_in(&root)).await.unwrap_err();
                    let told = std::fs::read(&told).expect("it was told");
                    let start: Start = serde_json::from_slice(&told).expect("what to open");
                    assert_eq!(start.project, policy);
                    let walk = json!({"found": found, "is_kept": false});
                    assert_eq!(serde_json::to_value(start.walk).expect("JSON"), walk);
                }
            }
        },
    );
}

/// `/voice`, the key, and the status that says what they do have to be of one registration, and
/// each load of the plugins makes another.
#[test]
fn a_terminal_takes_its_own_from_the_plugins_its_startup_loaded() {
    at_home(
        "host::hosted::tests::a_terminal_takes_its_own_from_the_plugins_its_startup_loaded",
        |root| async move {
            let project = ProjectContent::resolve(&root.join("project")).expect("a project");
            let trust = TrustStore::at(root.join("home/.servo/trust.json"));
            trust.grant(&project).expect("a grant");
            let launch = Launch {
                frontend: "tui".to_owned(),
                resume: None,
            };
            let manager = Arc::new(Manager::for_surface(launch, Given::default()));
            let hosts = Hosts::new(root.join("home/.servo"), program(&root));
            let sessions = Hosted::new(manager, hosts, Own::default());
            let step = sessions.startup().await.expect("settled");
            let StartupStep::Ready(answer) = step else {
                panic!("nothing is to be asked: {step:?}");
            };

            let loaded = answer.statuses.expect("the statuses");
            let own = Vec::clone(&sessions.own().statuses);
            assert!(!own.is_empty() && own.len() == loaded.len());
            assert!(
                own.iter()
                    .zip(&loaded)
                    .all(|(own, one)| Arc::ptr_eq(own, one))
            );
            let commands = answer.commands.expect("the commands");
            let is_loaded = |own: &Arc<SlashCommandEntry>| {
                own.is_for_surface() && commands.iter().any(|one| Arc::ptr_eq(own, one))
            };
            let own = Vec::clone(&sessions.own().commands);
            assert!(!own.is_empty() && own.iter().all(is_loaded));

            // It runs once, and one that is refused takes nothing away.
            sessions.startup().await.unwrap_err();
            assert_eq!(sessions.own().commands.len(), own.len());
        },
    );
}

/// The host leaves out the commands of a plugin that is turned off, and the terminal has its
/// own copy of those that act on it.
#[cfg(feature = "voice")]
#[test]
fn a_plugin_that_is_turned_off_or_on_changes_what_the_terminal_has_of_it() {
    use servo_agent_plugin_sdk::PluginAdmin as _;

    at_home(
        "host::hosted::tests::a_plugin_that_is_turned_off_or_on_changes_what_the_terminal_has_of_it",
        |root| async move {
            let project = ProjectContent::resolve(&root.join("project")).expect("a project");
            let trust = TrustStore::at(root.join("home/.servo/trust.json"));
            trust.grant(&project).expect("a grant");
            let launch = Launch {
                frontend: "tui".to_owned(),
                resume: None,
            };
            let manager = Arc::new(Manager::for_surface(launch, Given::default()));
            let hosts = Hosts::new(root.join("home/.servo"), program(&root));
            let sessions = Hosted::new(manager, hosts, Own::default());
            sessions.startup().await.expect("settled");
            let session = sessions
                .create(new_in(&root))
                .await
                .expect("it opens")
                .session;
            let voice = || {
                let commands = sessions.slash_commands(&session).expect("it is here");
                let mut commands = commands.into_iter();
                commands.find(|command| command.name() == "voice")
            };
            let before = voice().expect("it is on");
            sessions.reloaded(&session);
            let held = Arc::downgrade(&sessions.own);
            eventually("it is read", || held.strong_count() == 1).await;
            // What it does meanwhile, such as a download, goes on.
            assert!(Arc::ptr_eq(&before, &voice().expect("it is still on")));
            for enabled in [false, true] {
                sessions
                    .manager
                    .set_plugin_enabled_for_session(&session, "voice", enabled)
                    .await
                    .expect("it is written");
                session.reload().await.expect("it loads");
                sessions.reloaded(&session);
                // The host and the terminal load on their own, and either can be first.
                let listens = || {
                    !sessions
                        .dictations(&session)
                        .expect("it is here")
                        .is_empty()
                };
                eventually("the command follows", || voice().is_some() == enabled).await;
                eventually("the source follows", || listens() == enabled).await;
            }
            sessions
                .close(session, EndReason::Completed)
                .await
                .expect("it ends");
        },
    );
}

/// An option is for the first session that opens, not for the first that was tried.
#[test]
fn a_start_that_was_refused_leaves_its_options_for_the_next() {
    at_home(
        "host::hosted::tests::a_start_that_was_refused_leaves_its_options_for_the_next",
        |root| async move {
            let launch = Launch {
                frontend: "tui".to_owned(),
                resume: None,
            };
            let manager = Manager::for_surface(launch, Given::default()).starting_with(First {
                name: Some("Login page".to_owned()),
                ..First::default()
            });
            let hosts = Hosts::new(root.join("home/.servo"), program(&root));
            let sessions = Hosted::new(Arc::new(manager), hosts, Own::default());
            let with = |level: &str| {
                let open = OpenOptions::default().with_effort(effort(level).expect("one"));
                new_in(&root).with_open(open)
            };
            sessions.create(with("extreme")).await.unwrap_err();
            for title in [Some("Login page".to_owned()), None] {
                let opened = sessions.create(with("low")).await.expect("it opens");
                assert_eq!(opened.session.title(), title);
                let ended = sessions.close(opened.session, EndReason::Completed).await;
                ended.expect("it ends");
            }
        },
    );
}

#[test]
fn a_terminal_says_once_what_else_runs() {
    at_home(
        "host::hosted::tests::a_terminal_says_once_what_else_runs",
        |root| async move {
            store_session(&root, STORED, "/elsewhere");
            let mut other = crate::sessions::running::tests::host(STORED, HostState::NeedsYou);
            other.title = Some("tidy the shed".to_owned());
            let file = files(&root).publish(&other).expect("published");

            let sessions = hosted(&root);
            let first = sessions.create(new_in(&root)).await.expect("it opens");
            assert_eq!(
                first.notes,
                ["1 other session is running, 1 needs you: /sessions"]
            );
            let second = sessions.create(new_in(&root)).await.expect("it opens");
            assert_eq!(second.notes, [] as [&str; 0]);
            for opened in [first, second] {
                let ended = sessions.close(opened.session, EndReason::Completed).await;
                ended.expect("it ends");
            }
            file.remove().expect("removed");

            let alone = hosted(&root);
            let opened = alone.create(new_in(&root)).await.expect("it opens");
            assert_eq!(opened.notes, [] as [&str; 0]);
            let ended = alone.close(opened.session, EndReason::Completed).await;
            ended.expect("it ends");
        },
    );
}

/// What the terminal says of a session it lost is what the host does with it.
#[test]
fn a_session_whose_terminal_is_lost_ends_as_the_user_wants() {
    at_home(
        "host::hosted::tests::a_session_whose_terminal_is_lost_ends_as_the_user_wants",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let config = root.join("home/.servo/config.json");
            let text = std::fs::read_to_string(&config).expect("read");
            for (wanted, ends) in [("detach", false), ("finish_turn", true), ("stop", true)] {
                let mut value: serde_json::Value = serde_json::from_str(&text).expect("JSON");
                value["session"]["on_disconnect"] = wanted.into();
                std::fs::write(&config, value.to_string()).expect("write");
                let (first, second) = (hosted(&root), hosted(&root));
                let open = async |at: &Hosted| {
                    let opened = at.resume(stored(&root, STORED)).await;
                    opened.expect("it opens").session
                };
                let (shown, other) = (open(&first).await, open(&second).await);
                let host = pid(&root, &shown.id()).expect("it has a host");
                eventually("both are counted", || shown.activity().surfaces == Some(2)).await;
                let lost = first.leave(Arc::clone(&shown), EndReason::Interrupted);
                lost.await.expect("nothing is waited for");
                assert!(!shown.activity().ended, "{wanted}: another one shows it");

                eventually("one is counted", || other.activity().surfaces == Some(1)).await;
                let lost = second.leave(Arc::clone(&other), EndReason::Interrupted);
                lost.await.expect("nothing is waited for");
                assert_eq!(other.activity().ended, ends, "{wanted}");
                if !ends {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    assert!(runs(host), "{wanted}");
                    let again = open(&first).await;
                    let closed = first.close(again, EndReason::Completed);
                    closed.await.expect("it ends");
                }
                eventually("the host is gone", || !runs(host)).await;
            }

            // Nothing is in this one, so there is nothing that could go on.
            std::fs::write(&config, &text).expect("write");
            let sessions = hosted(&root);
            let opened = sessions.create(new_in(&root)).await.expect("it opens");
            let host = pid(&root, &opened.session.id()).expect("it has a host");
            let lost = sessions.leave(Arc::clone(&opened.session), EndReason::Interrupted);
            lost.await.expect("nothing is waited for");
            assert!(opened.session.activity().ended);
            eventually("the host is gone", || !runs(host)).await;
        },
    );
}

#[test]
fn a_host_that_hangs_holds_nobody_up() {
    at_home(
        "host::hosted::tests::a_host_that_hangs_holds_nobody_up",
        |root| async move {
            let sessions = hosted(&root);
            let open = async || {
                let opened = sessions.create(new_in(&root)).await;
                opened.expect("it opens").session
            };
            let (left, closed) = (open().await, open().await);
            let hosts =
                [&left, &closed].map(|session| pid(&root, &session.id()).expect("it has a host"));
            for host in hosts {
                hang(host).await;
            }
            // More than the host has room for, so not even this gets through.
            let waits = Arc::clone(&left);
            let waits = tokio::spawn(async move { waits.send("x".repeat(1 << 22).into()).await });
            let (leaving, closing) = tokio::join!(
                sessions.leave(Arc::clone(&left), EndReason::Completed),
                sessions.close(Arc::clone(&closed), EndReason::Completed),
            );
            let waited = tokio::time::timeout(Duration::from_secs(5), waits).await;
            for host in hosts {
                let host = nix::unistd::Pid::from_raw(host.cast_signed());
                nix::sys::signal::kill(host, nix::sys::signal::SIGKILL).expect("it is ours");
            }
            let waited = waited
                .expect("nothing waits for it any more")
                .expect("ends");
            assert!(waited.is_err(), "it was never taken");
            let said = |came: Result<()>| match came {
                Err(Error::Timeout(said)) => said,
                other => panic!("it is given up: {other:?}"),
            };
            assert_eq!(
                said(leaving),
                format!(
                    "session {} did not answer within 5 seconds, so it was left running",
                    left.id()
                )
            );
            assert_eq!(
                said(closing),
                format!(
                    "session {} did not end within 10 seconds, so it was left running",
                    closed.id()
                )
            );
        },
    );
}
