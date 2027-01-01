//! What a frontend is told of the project once it is up, and what it has until then.

use std::fs;
use std::time::{Duration, Instant};

use servo_agent_core::{PendingSearch, ProjectContent, TRUST_FILE, TrustStore, project_walks};
use servo_agent_plugin_sdk::{
    CommandLevel, CommandSpec, Manifest, Plugin, PluginConfig, ProviderAdmin as _, Registry,
    StartupQuestion,
};

use super::*;
use crate::checkouts::{hold_skill, names_project_skill, write};
use crate::tests::{in_throwaway_home, store_session};

/// A home, and the projects beside it, that are only one test's. `project` is the one
/// the test runs in.
struct Place(PathBuf);

impl Place {
    fn dir(&self, project: &str) -> PathBuf {
        self.0.join(project)
    }

    fn user_config(&self, text: &str) {
        write(&self.0.join("home/.servo/config.json"), text);
    }

    /// A project whose config is `text` and whose skill only a trusted one brings.
    fn project(&self, project: &str, text: &str) {
        let dir = self.dir(project);
        fs::create_dir_all(dir.join(".git")).expect("a repository");
        write(&dir.join(".servo.json"), text);
        hold_skill(&dir);
    }

    fn trust(&self, project: &str) {
        let content = ProjectContent::resolve(&self.dir(project)).expect("content");
        self.store().grant(&content).expect("grant");
    }

    fn store(&self) -> TrustStore {
        TrustStore::at(self.0.join("home/.servo").join(TRUST_FILE))
    }

    /// How a session in `project` is presented by a config read as `manager` reads it.
    fn commands(&self, manager: &Manager, project: &str) -> CommandLevel {
        manager.presentation(&self.dir(project)).commands
    }
}

/// A user config that shows commands one way, which [`SHOWS_OUTPUT`] changes.
const SHOWS_DESCRIPTIONS: &str = r#"{
    "model": {"default": "openai/gpt-5"},
    "providers": {"openai": {"base_url": "https://api.example.test/v1", "api_key_env": "PATH"}},
    "trust": {"deny_behavior": "no_config"},
    "tui": {"bash_verbosity": "description"}
}"#;

const SHOWS_OUTPUT: &str = r#"{"tui": {"bash_verbosity": "output"}}"#;

/// Run `body` in a place whose project is not trusted yet.
fn in_a_place(test: &str, body: impl AsyncFnOnce(&Place)) {
    in_throwaway_home(&format!("manager::tests::startup::{test}"), &[], |root| {
        let place = Place(root.to_path_buf());
        place.user_config(SHOWS_DESCRIPTIONS);
        place.project("project", SHOWS_OUTPUT);
        tokio::runtime::Runtime::new()
            .expect("a runtime")
            .block_on(body(&place));
    });
}

fn ready(step: StartupStep) -> StartupAnswer {
    match step {
        StartupStep::Ready(answer) => *answer,
        step => panic!("it has something to ask: {step:?}"),
    }
}

fn asked(step: StartupStep) -> StartupQuestion {
    match step {
        StartupStep::Ask(question) => question,
        step => panic!("it asks nothing: {step:?}"),
    }
}

/// Whether what an answer hands the surface is a trusted project's own.
fn is_the_projects(answer: &StartupAnswer) -> bool {
    let commands = answer.commands.as_ref().expect("the commands to use");
    let shown = answer
        .presentation
        .as_ref()
        .expect("how to present the session");
    assert!(answer.prompt_adornments.is_some() && answer.statuses.is_some());
    let own = names_project_skill(commands);
    assert_eq!(shown.commands == CommandLevel::Output, own);
    own
}

#[test]
fn a_trusted_project_is_ready_with_all_it_brings() {
    in_a_place(
        "a_trusted_project_is_ready_with_all_it_brings",
        async |place| {
            place.trust("project");
            let manager = for_surface(None);
            assert_eq!(manager.policy(), ProjectConfigPolicy::IgnoreUntrusted);
            let before = project_walks(&place.dir("project"));

            let answer = ready(manager.startup().await.expect("settled"));

            assert!(answer.proceed && answer.warnings.is_empty());
            assert!(is_the_projects(&answer));
            assert_eq!(project_walks(&place.dir("project")) - before, 1);
            assert_eq!(manager.policy(), ProjectConfigPolicy::RequireTrust);
            let startup = manager.take_startup().expect("what a session opens with");
            assert!(has_project_skill(&startup.plugins));
        },
    );
}

/// Whoever opens the first session elsewhere walks the project no second time, however trust
/// was settled and whether or not the project has config.
#[test]
fn the_walk_of_a_start_is_given_once() {
    in_a_place("the_walk_of_a_start_is_given_once", async |place| {
        let project = place.dir("project");
        for config in [Some(SHOWS_OUTPUT), None] {
            for accept in [None, Some(true), Some(false)] {
                place.project("project", SHOWS_OUTPUT);
                if config.is_none() {
                    fs::remove_file(project.join(".servo.json")).expect("removed");
                }
                if accept.is_none() {
                    place.trust("project");
                }
                let manager = for_surface(None);
                let step = manager.startup().await.expect("settled");
                if let Some(accept) = accept {
                    asked(step);
                    manager.answer_startup(accept).await.expect("answered");
                }

                let walk = manager.startup_walk();

                let before = project_walks(&project);
                let sources = app::sources_at(Some(&project), manager.policy(), &Given::default());
                let sources = sources.expect("sources").with_walk(walk);
                let review = sources.review().expect("a review");
                assert_eq!(review.is_trusted(), accept != Some(false));
                assert_eq!(project_walks(&project), before, "{config:?} {accept:?}");
                assert_eq!(manager.startup_walk(), ProjectWalk::default());
                let content = ProjectContent::resolve(&project).expect("content");
                place.store().revoke(content.root()).expect("revoked");
            }
        }
    });
}

/// What the surface asks beside a session reads the project where the start found its files,
/// and searches it again only when one of those is gone.
#[test]
fn what_a_surface_asks_at_its_start_walks_no_second_time() {
    in_a_place(
        "what_a_surface_asks_at_its_start_walks_no_second_time",
        async |place| {
            let project = place.dir("project");
            place.trust("project");
            let manager = Arc::new(for_surface(None));
            let providers = crate::providers::admin::Admin::of(&manager);
            let before = project_walks(&project);
            let walks = || project_walks(&project) - before;

            ready(manager.startup().await.expect("settled"));
            assert!(!providers.needs_setup().await.expect("it reads"));
            assert_ne!(manager.startup_walk(), ProjectWalk::default());
            manager.model_names(&project);
            assert_eq!(walks(), 1);

            manager.model_names(&project);
            assert!(!providers.needs_setup().await.expect("it reads"));
            assert!(manager.toggle(None, "btw", false).expect("off").changed);
            manager.plugins().await.expect("a listing");
            manager
                .config_set("theme", "light")
                .await
                .expect("a setting");
            assert_eq!(walks(), 1);

            fs::remove_file(project.join(".servo.json")).expect("removed");
            manager.plugins().await.expect("a listing");
            assert_eq!(walks(), 2);
            manager.plugins().await.expect("a listing");
            assert_eq!(walks(), 2, "it keeps what the last search found");
        },
    );
}

/// A surface that finds a list walks the project only once its first session is ready, and an
/// answer to the trust question is about the whole project.
#[test]
fn a_known_project_is_walked_once_its_session_is_ready() {
    in_a_place(
        "a_known_project_is_walked_once_its_session_is_ready",
        async |place| {
            let project = place.dir("project");
            place.trust("project");
            let slow = PendingSearch::after_a_slow_start(place.store(), &project);
            slow.expect("a search").finish();
            let before = project_walks(&project);
            let walks = || project_walks(&project) - before;
            // Written where a start opens nothing, so only a whole walk finds it.
            write(&project.join("elsewhere/.servo.json"), "{}");

            let manager = for_surface(None);
            assert!(is_the_projects(&ready(
                manager.startup().await.expect("settled")
            )));
            let walk = manager.startup_walk();
            assert_eq!((walk != ProjectWalk::default(), walks()), (true, 0));
            manager.note_opened();
            let patience = Instant::now() + Duration::from_secs(20);
            let list = place.0.join("home/.servo/trust-files.json");
            while fs::read_to_string(&list).is_ok_and(|list| list.contains("SKILL.md")) {
                assert!(Instant::now() < patience, "the search never ended");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(walks(), 1);

            let next = for_surface(None);
            asked(next.startup().await.expect("settled"));
            assert_eq!(walks(), 2);
        },
    );
}

/// A start opens files in such a directory, and a walk that found none there does not say
/// that one was added since.
#[test]
fn no_walk_is_given_where_config_names_directories_of_its_own() {
    in_a_place(
        "no_walk_is_given_where_config_names_directories_of_its_own",
        async |place| {
            for (id, dirs, given) in [
                ("skills", r#"{"project_dirs": ["tools/skills"]}"#, false),
                (
                    "agents",
                    r#"{"project_dirs": ["tools/.github/agents"]}"#,
                    false,
                ),
                ("agents", r#"{"project_dirs": [".github/agents"]}"#, true),
                ("skills", r#"{"project_dirs": [".agents/skills"]}"#, true),
            ] {
                place.project("project", &format!(r#"{{"{id}": {dirs}}}"#));
                place.trust("project");
                let manager = for_surface(None);
                ready(manager.startup().await.expect("settled"));

                let walk = manager.startup_walk();

                assert_eq!(walk != ProjectWalk::default(), given, "{id}: {dirs}");
            }
        },
    );
}

/// The question is asked over a config the project has no part in, and the answer says
/// whether it gets one.
#[test]
fn an_untrusted_project_is_asked_about_before_it_brings_anything() {
    in_a_place(
        "an_untrusted_project_is_asked_about_before_it_brings_anything",
        async |place| {
            // The second config sets a key only a trusted project may.
            for (config, gated) in [
                (SHOWS_OUTPUT, false),
                (
                    r#"{"tui": {"bash_verbosity": "output"}, "secrets": {}}"#,
                    true,
                ),
            ] {
                for accept in [false, true] {
                    place.project("project", config);
                    let manager = for_surface(None);

                    let question = asked(manager.startup().await.expect("settled"));

                    let project = place.dir("project").canonicalize().expect("canonical");
                    assert!(
                        question.detail.contains(&project.display().to_string()),
                        "{}",
                        question.detail
                    );
                    assert_eq!(question.detail.contains("secrets"), gated);
                    assert_eq!(
                        question.choices,
                        ["Trust", "Decline and open without its config"]
                    );
                    assert_eq!(manager.policy(), ProjectConfigPolicy::IgnoreUntrusted);
                    assert_eq!(
                        place.commands(&manager, "project"),
                        CommandLevel::Description
                    );
                    let waiting = manager.take_startup().expect("what a session opens with");
                    assert!(!has_project_skill(&waiting.plugins));

                    let answer = manager.answer_startup(accept).await.expect("answered");

                    assert!(answer.proceed);
                    assert_eq!(manager.farewell(), None);
                    assert_eq!(is_the_projects(&answer), accept, "gated: {gated}");
                    assert_eq!(answer.warnings.is_empty(), accept);
                    if accept {
                        let project = place.dir("project");
                        let content = ProjectContent::resolve(&project).expect("content");
                        place.store().revoke(content.root()).expect("revoked");
                    }
                }
            }
        },
    );
}

#[test]
fn a_declined_project_that_should_quit_stops_the_surface() {
    in_a_place(
        "a_declined_project_that_should_quit_stops_the_surface",
        async |place| {
            place.user_config("{}");
            let manager = for_surface(None);
            asked(manager.startup().await.expect("settled"));
            assert_eq!(manager.farewell(), None);

            let answer = manager.answer_startup(false).await.expect("answered");

            assert!(!answer.proceed);
            let said = manager.farewell().expect("why it quit");
            assert!(said.contains("servo trust grant"), "{said}");
            assert!(place.store().roots().expect("roots").is_empty());
        },
    );
}

#[test]
fn a_directory_that_is_no_project_has_nothing_to_ask() {
    in_a_place(
        "a_directory_that_is_no_project_has_nothing_to_ask",
        async |place| {
            fs::remove_dir(place.dir("project").join(".git")).expect("no repository");
            fs::remove_file(place.dir("project").join(".servo.json")).expect("no config");
            let manager = for_surface(None);

            let answer = ready(manager.startup().await.expect("settled"));

            assert!(answer.proceed);
            let shown = answer
                .presentation
                .as_ref()
                .expect("how to present the session");
            assert_eq!(shown.commands, CommandLevel::Description);
        },
    );
}

/// A session that is opened from a list can be in a project that nobody was asked about, and
/// what is answered is about its folder alone.
#[test]
fn a_session_elsewhere_is_asked_about_as_often_as_it_takes() {
    in_a_place(
        "a_session_elsewhere_is_asked_about_as_often_as_it_takes",
        async |place| {
            place.user_config("{}");
            place.trust("project");
            place.project("other", SHOWS_OUTPUT);
            let (here, other) = (place.dir("project"), place.dir("other"));
            let manager = for_surface(None);
            ready(manager.startup().await.expect("settled"));
            let settled = async |dir: &Path| manager.startup_in(dir).await.expect("settled");
            assert!(ready(settled(&here).await).proceed);

            let question = asked(settled(&other).await);
            assert_eq!(question.choices, ["Trust", "Decline and do not open it"]);
            let answer = manager.answer_startup(false).await.expect("answered");
            assert!(!answer.proceed);
            assert_eq!(manager.farewell(), None, "the terminal goes on");

            place.user_config(SHOWS_DESCRIPTIONS);
            asked(settled(&other).await);
            let answer = manager.answer_startup(false).await.expect("answered");
            assert!(answer.proceed && answer.commands.is_none());
            assert_eq!(answer.warnings.len(), 1);
            let without = ProjectConfigPolicy::IgnoreUntrusted;
            assert_eq!(manager.projects().policy_in(&other), without);
            assert_eq!(
                manager.projects().policy_in(&here),
                ProjectConfigPolicy::RequireTrust
            );

            asked(settled(&other).await);
            let answer = manager.answer_startup(true).await.expect("answered");
            assert!(answer.proceed && answer.warnings.is_empty());
            let trusted = ProjectConfigPolicy::RequireTrust;
            assert_eq!(manager.projects().policy_in(&other), trusted);
            ready(settled(&other).await);

            // Its config has changed since, so it is asked about again.
            place.project("other", r#"{"tui": {"bash_verbosity": "description"}}"#);
            asked(settled(&other).await);
        },
    );
}

/// A surface can begin with the list, before it has a project of its own to settle.
#[test]
fn a_session_can_be_chosen_before_the_start() {
    in_a_place("a_session_can_be_chosen_before_the_start", async |place| {
        place.user_config("{}");
        place.trust("project");
        place.project("other", SHOWS_OUTPUT);
        let manager = for_surface(None);

        let step = manager.startup_in(&place.dir("other")).await;
        asked(step.expect("settled"));
        let answer = manager.answer_startup(true).await.expect("answered");
        assert!(answer.proceed);

        ready(manager.startup().await.expect("settled"));
        assert!(manager.startup().await.is_err());
    });
}

/// A plugin whose program is not there, which a listing of the plugins does not mind.
struct Missing;

#[async_trait]
impl Plugin for Missing {
    fn manifest(&self) -> Manifest {
        Manifest::new("missing", "1.0.0", "names a program that is not there")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.external_command(
            CommandSpec::new("gone", "gone", "gone"),
            "/no/such/program".into(),
        );
        Ok(())
    }
}

/// The error a frontend is given says all of it in one line. The command line prints the
/// two lines it was made from, and says nothing of startup for an error that is another.
#[test]
fn a_start_that_fails_keeps_what_the_command_line_says_about_it() {
    in_a_place(
        "a_start_that_fails_keeps_what_the_command_line_says_about_it",
        async |place| {
            place.trust("project");
            crate::plugins::install("servo", vec![Arc::new(Missing)]);
            let fails = async |problem: &str| {
                let manager = for_surface(None);

                let error = manager.startup().await.expect_err("it cannot be settled");

                let other = Error::Other("the terminal went away".to_owned());
                assert_eq!(manager.unsettled_by(&other), None);
                let fail = manager.unsettled_by(&error).expect("what went wrong");
                assert!(fail.to_string().contains(problem), "{fail}");
                assert_eq!(error.to_string(), fail.message());
                assert!(manager.take_startup().is_none());
                assert_eq!(manager.policy(), ProjectConfigPolicy::IgnoreUntrusted);
            };

            fails("points at /no/such/program").await;

            write(&place.dir("project").join(".servo.json"), "{nope");
            fails(".servo.json").await;

            place.user_config("{nope");
            fails("config.json").await;
        },
    );
}

/// What comes of the answer can fail as startup can, and the command line prints it the
/// same way: with the hint it was made with, and not one for any session that cannot start.
#[test]
fn an_answer_that_fails_keeps_what_the_command_line_says_about_it() {
    in_a_place(
        "an_answer_that_fails_keeps_what_the_command_line_says_about_it",
        async |place| {
            let fails = async |accept: bool, breaks: &dyn Fn(), problem: &str, hint: &str| {
                place.user_config(SHOWS_DESCRIPTIONS);
                place.project("project", SHOWS_OUTPUT);
                let manager = for_surface(None);
                asked(manager.startup().await.expect("settled"));
                breaks();

                let error = manager
                    .answer_startup(accept)
                    .await
                    .expect_err("it cannot be acted on");

                let fail = manager.unsettled_by(&error).expect("what went wrong");
                assert!(fail.to_string().contains(problem), "{fail}");
                assert!(fail.message().contains(hint), "{}", fail.message());
                assert_eq!(error.to_string(), fail.message());
                assert_eq!(manager.farewell(), None);
            };

            fails(
                true,
                &|| place.project("project", r#"{"tui": {"theme": "mono"}}"#),
                "the project content changed while waiting for the trust answer",
                "run servo again to review the current project content",
            )
            .await;

            // Declined, the config is read again without the project's.
            fails(
                false,
                &|| place.user_config("{nope"),
                "config.json",
                "config.json",
            )
            .await;

            // Trusted, and what is loaded for the session is what fails.
            fails(
                true,
                &|| crate::plugins::install("servo", vec![Arc::new(Missing)]),
                "points at /no/such/program",
                "gone",
            )
            .await;
        },
    );
}

/// The session runs where it was stored, so that is the project it brings back with it.
#[test]
fn a_resume_settles_the_project_its_session_is_stored_in() {
    in_a_place(
        "a_resume_settles_the_project_its_session_is_stored_in",
        async |place| {
            // Settings that do not load, where the resume is typed.
            write(&place.dir("project").join(".servo.json"), "{nope");
            place.project("other", SHOWS_OUTPUT);
            place.trust("other");
            let id = "20261218-100000-abcd";
            store_session(&place.0, id, place.dir("other").to_str().expect("utf8"));
            let manager = for_surface(Some(ResumeTarget::Id(id.to_owned())));
            assert_eq!(manager.surface_dir(), None);

            let answer = ready(manager.startup().await.expect("settled"));

            assert!(is_the_projects(&answer));
            assert_eq!(manager.surface_dir(), Some(place.dir("other")));
        },
    );
}

/// What to say of the session is the resume's to say, once it is asked for it.
#[test]
fn a_resume_of_no_session_settles_the_project_it_was_typed_in() {
    in_a_place(
        "a_resume_of_no_session_settles_the_project_it_was_typed_in",
        async |place| {
            place.trust("project");
            let manager = for_surface(Some(ResumeTarget::Id("nosuchsess".to_owned())));

            let answer = ready(manager.startup().await.expect("settled"));

            assert!(is_the_projects(&answer));
            assert_eq!(manager.surface_dir(), None);
        },
    );
}

/// Asking twice would grant twice, and a second run would start over under the session
/// the first one opened.
#[test]
fn a_second_start_is_refused_and_changes_nothing() {
    in_a_place(
        "a_second_start_is_refused_and_changes_nothing",
        async |place| {
            let manager = for_surface(None);
            asked(manager.startup().await.expect("settled"));

            let refused = manager.startup().await.expect_err("a second start");

            assert!(matches!(&refused, Error::Invalid(_)), "{refused:?}");
            assert_eq!(manager.unsettled_by(&refused), None);
            let answer = manager.answer_startup(true).await.expect("answered");
            assert!(
                is_the_projects(&answer),
                "the question is still the first's"
            );
            for accept in [true, false] {
                let refused = manager.answer_startup(accept).await;
                let refused = refused.expect_err("it was answered");
                assert!(matches!(&refused, Error::Invalid(_)), "{refused:?}");
            }
            assert!(manager.startup().await.is_err());
            assert!(manager.take_startup().is_some());

            // A failed one is not tried again either.
            place.user_config("{nope");
            let manager = for_surface(None);
            manager.startup().await.expect_err("a broken config");
            place.user_config(SHOWS_DESCRIPTIONS);
            let refused = manager.startup().await.expect_err("a second start");
            assert!(matches!(&refused, Error::Invalid(_)), "{refused:?}");
        },
    );
}

/// `servo run` has settled its own project.
#[tokio::test]
async fn a_manager_for_no_surface_has_nothing_to_settle() {
    let answer = ready(manager().startup().await.expect("a step"));

    assert!(answer.proceed && answer.commands.is_none());
}

/// Nothing makes a frontend settle the project, so what it opens without doing so is what
/// a declined project gets.
#[test]
fn a_frontend_that_never_settles_the_project_opens_sessions_without_its_config() {
    in_a_place(
        "a_frontend_that_never_settles_the_project_opens_sessions_without_its_config",
        async |place| {
            // Reading this would be refused, since nobody has agreed to it.
            place.project("project", r#"{"secrets": {"backend": "nope"}}"#);
            let manager = for_surface(None);

            let opened = manager.create(CreateOpts::none()).await.expect("a session");

            let commands = manager
                .slash_commands(&opened.session)
                .expect("its commands");
            assert!(!names_project_skill(&commands));
            assert!(place.store().roots().expect("roots").is_empty());

            // A trusted project is read without being asked for.
            place.project("project", SHOWS_OUTPUT);
            assert_eq!(
                place.commands(&manager, "project"),
                CommandLevel::Description
            );
            place.trust("project");
            assert_eq!(place.commands(&manager, "project"), CommandLevel::Output);
        },
    );
}

/// A linked worktree is trusted for what its main checkout holds, so both are walked. One
/// that is not trusted has a question to ask, which is asked from the same walk.
#[test]
fn a_start_walks_each_checkout_once() {
    let started = |checkouts: &Checkouts, dir: &Path| {
        let sources = checkouts.sources(dir);
        let (walks, step) = checkouts.walks(|| for_surface(None).settle_project(&sources));
        step.expect("settled");
        walks
    };

    let trusted = Checkouts::trusted();
    for (dir, once) in trusted.each() {
        assert_eq!(started(&trusted, &dir), once, "{}", dir.display());
    }
    let untrusted = Checkouts::untrusted();
    assert_eq!(started(&untrusted, &untrusted.main()), (1, 0));
}
