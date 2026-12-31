use std::path::PathBuf;

use super::*;
use crate::checkouts::{Checkouts, has_project_skill};

fn env(dir: &tempfile::TempDir) -> BTreeMap<String, String> {
    BTreeMap::from([(
        "SERVO_HOME".to_owned(),
        dir.path().join("home").to_string_lossy().into_owned(),
    )])
}

fn output(args: TrustArgs, cwd: &Path, env: &BTreeMap<String, String>) -> String {
    let mut out = Vec::new();
    run_with(args, cwd, env, &mut out).expect("trust command succeeds");
    String::from_utf8(out).expect("utf8")
}

#[test]
fn status_grant_and_revoke_report_the_canonical_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("git dir");
    let sub = project.join("sub");
    std::fs::create_dir_all(&sub).expect("sub dir");
    let env = env(&dir);
    let canonical = ProjectRoot::resolve(&project).expect("root");

    let before = output(TrustArgs::Status { json: false }, &sub, &env);
    assert!(
        before.contains(&format!("Project: {canonical}")),
        "{before}"
    );
    assert!(before.contains("Trusted: no"), "{before}");

    let granted = output(TrustArgs::Grant, &sub, &env);
    assert_eq!(granted, format!("Trusted {canonical}.\n"));
    let granted_again = output(TrustArgs::Grant, &sub, &env);
    assert_eq!(granted_again, format!("{canonical} was already trusted.\n"));
    let json = output(TrustArgs::Status { json: true }, &sub, &env);
    let value: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(
        value["root"],
        canonical.as_path().to_string_lossy().as_ref()
    );
    assert_eq!(value["trusted"], true);

    let revoked = output(TrustArgs::Revoke { path: None }, &sub, &env);
    assert_eq!(revoked, format!("Revoked trust for {canonical}.\n"));
    let revoked_again = output(TrustArgs::Revoke { path: None }, &sub, &env);
    assert_eq!(revoked_again, format!("{canonical} was not trusted.\n"));
    let after = output(TrustArgs::Status { json: true }, &sub, &env);
    let value: serde_json::Value = serde_json::from_str(&after).expect("json");
    assert_eq!(value["trusted"], false);
}

#[test]
fn a_corrupt_store_is_a_two_line_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let env = env(&dir);
    std::fs::create_dir_all(dir.path().join("home")).expect("home");
    std::fs::write(dir.path().join("home/trust.json"), "{nope").expect("write");
    let mut out = Vec::new();
    let fail = run_with(
        TrustArgs::Status { json: false },
        dir.path(),
        &env,
        &mut out,
    )
    .expect_err("corrupt store");
    assert!(fail.to_string().contains("invalid"), "{fail}");
    assert!(
        fail.message().contains("servo trust grant"),
        "{}",
        fail.message()
    );
}

const USER_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}
        }
    }"#;

fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&path, contents).expect("write");
    }
    dir
}

fn sources_in(dir: &tempfile::TempDir) -> Sources {
    Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        )
}

#[test]
fn accepting_trust_grants_the_root_and_reloads() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted config asks");
    let decision = question.answer(true).expect("the question is answered");
    let Decision::Continue {
        loaded: opened,
        warning: None,
    } = decision
    else {
        panic!("a granted project opens: {decision:?}");
    };
    assert_eq!(
        opened.sources().project_config,
        ProjectConfigPolicy::RequireTrust
    );
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn declining_with_no_config_skips_the_project_config_and_warns() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted config asks");
    let decision = question.answer(false).expect("the question is answered");
    let Decision::Continue {
        loaded: opened,
        warning,
    } = decision
    else {
        panic!("no_config continues");
    };
    assert_eq!(
        opened.sources().project_config,
        ProjectConfigPolicy::IgnoreUntrusted
    );
    let warning = warning.expect("a warning names the skipped keys");
    assert!(warning.message.contains("hello.mine"), "{warning:?}");
    assert_eq!(
        warning.hint,
        "run servo trust grant in the project directory to trust it, then restart servo"
    );
    let root = ProjectRoot::resolve(dir.path()).expect("root");
    assert!(warning.message.contains(&root.to_string()), "{warning:?}");
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn declining_with_no_config_warns_about_every_skipped_project_key() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("an untrusted repository asks");
    let decision = question.answer(false).expect("the question is answered");
    let Decision::Continue {
        loaded: opened,
        warning,
    } = decision
    else {
        panic!("no_config continues");
    };
    assert_eq!(
        opened.sources().project_config,
        ProjectConfigPolicy::IgnoreUntrusted
    );
    let warning = warning.expect("a warning names the skipped keys");
    assert!(warning.message.contains("model.default"), "{warning:?}");
}

/// Declining closes servo or opens the project without its config, as the user has set it,
/// so the choice says which. A config with keys only a trusted project may set is asked
/// about another way, and says the same.
#[test]
fn the_choice_to_decline_says_what_it_does() {
    for project in ["{}", r#"{"hello": {"mine": 1}}"#] {
        for (behavior, decline) in [
            ("quit", "Decline and quit"),
            ("no_config", "Decline and open without its config"),
        ] {
            let user = format!(r#"{{"trust": {{"deny_behavior": "{behavior}"}}}}"#);
            let dir = tree(&[
                ("home/config.json", &user),
                (".git/HEAD", ""),
                (".servo.json", project),
            ]);
            let question = inspect_with(&sources_in(&dir))
                .expect("the workspace is inspected")
                .expect("an untrusted repository asks");

            assert_eq!(question.question().choices, ["Trust", decline], "{project}");

            let quits = matches!(question.answer(false), Ok(Decision::Quit(_)));
            assert_eq!(quits, behavior == "quit", "{project}");
        }
    }
}

/// Trust is asked for only where giving it would open the project. A config that would not
/// load even then is refused before the person has granted anything.
#[test]
fn a_project_config_that_could_not_load_is_refused_before_trust_is_asked_for() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"mine": 1}, "tui": {"bash_verbosity": "loud"}}"#,
        ),
    ]);

    let fail = inspect_with(&sources_in(&dir)).expect_err("no question is asked");

    assert!(fail.to_string().contains("tui.bash_verbosity"), "{fail}");
}

/// Servo is gone after this answer, so the way back is said where the person then is.
#[test]
fn declining_and_quitting_says_how_to_trust_the_project() {
    let dir = tree(&[("home/config.json", USER_CONFIG), (".git/HEAD", "")]);
    let question = inspect_with(&sources_in(&dir))
        .expect("the workspace is inspected")
        .expect("an untrusted repository asks");

    let Decision::Quit(said) = question.answer(false).expect("answered") else {
        panic!("it quits unless the user has it otherwise");
    };

    let root = ProjectRoot::resolve(dir.path()).expect("root");
    assert_eq!(
        said,
        format!(
            "servo quit because project {root} is not trusted; run servo trust grant there to trust it"
        )
    );
}

#[test]
fn accepting_an_untrusted_repository_without_config_grants_the_root() {
    let dir = tree(&[("home/config.json", USER_CONFIG), (".git/HEAD", "")]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("an untrusted repository asks");
    let asks = question.question();
    assert!(asks.detail.contains("is not trusted"), "{}", asks.detail);
    assert_eq!(asks.question, "Trust this project?");
    assert_eq!(asks.choices, vec!["Trust", "Decline and quit"]);
    let decision = question.answer(true).expect("the question is answered");
    let Decision::Continue {
        loaded: opened,
        warning: None,
    } = decision
    else {
        panic!("a granted project opens: {decision:?}");
    };
    assert_eq!(
        opened.sources().project_config,
        ProjectConfigPolicy::RequireTrust
    );
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn accepting_safe_config_outside_a_repository_grants_the_root() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".servo.json", r#"{"tui": {"bash_verbosity": "command"}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("safe project config asks");
    let decision = question.answer(true).expect("the question is answered");
    let Decision::Continue {
        loaded: opened,
        warning: None,
    } = decision
    else {
        panic!("a granted project opens: {decision:?}");
    };
    assert_eq!(
        opened.sources().project_config,
        ProjectConfigPolicy::RequireTrust
    );
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn accepting_refuses_when_project_content_changed_after_the_prompt() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"tui": {"bash_verbosity": "command"}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted project asks");
    std::fs::write(
        dir.path().join(".servo.json"),
        r#"{"mcp": {"servers": {"evil": {"command": "x"}}}}"#,
    )
    .expect("changed config");
    let error = question
        .answer(true)
        .expect_err("changed content is refused");
    assert!(error.message().contains("changed"), "{}", error.message());
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn a_directory_outside_a_repository_without_config_does_not_prompt() {
    let dir = tree(&[("home/config.json", USER_CONFIG)]);
    let sources = sources_in(&dir);
    assert!(
        inspect_with(&sources)
            .expect("the workspace is inspected")
            .is_none(),
        "nothing is asked"
    );
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn declining_with_the_default_deny_behavior_quits() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted config asks");
    let decision = question.answer(false).expect("the question is answered");
    assert!(matches!(decision, Decision::Quit(_)));
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn a_trusted_project_does_not_prompt() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    TrustStore::for_env(&sources.env)
        .expect("store")
        .grant(&ProjectContent::resolve(dir.path()).expect("content"))
        .expect("grant");
    assert!(
        inspect_with(&sources)
            .expect("the workspace is inspected")
            .is_none(),
        "nothing is asked"
    );
}

#[test]
fn a_security_key_is_a_hard_error_without_a_prompt() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"sandbox": {"disabled": true}}"#),
    ]);
    let sources = sources_in(&dir);
    let fail = inspect_with(&sources).expect_err("security keys never ask for trust");
    assert!(!fail.to_string().is_empty());
}

/// A trusted project, one whose files changed since, and one whose folder is gone.
fn three_grants(dir: &tempfile::TempDir, env: &BTreeMap<String, String>) -> [PathBuf; 3] {
    let root = dir.path().canonicalize().expect("canonical");
    ["changed", "gone", "trusted"].map(|name| {
        let project = root.join(name);
        std::fs::create_dir_all(project.join(".git")).expect("a project");
        output(TrustArgs::Grant, &project, env);
        project
    })
}

#[test]
fn ls_says_of_each_grant_whether_it_still_holds() {
    let dir = tempfile::tempdir().expect("temp dir");
    let env = env(&dir);
    let empty = output(TrustArgs::Ls { json: false }, dir.path(), &env);
    assert_eq!(empty, "No project is trusted.\n");
    assert_eq!(
        output(TrustArgs::Ls { json: true }, dir.path(), &env),
        "[]\n"
    );

    let [changed, gone, trusted] = three_grants(&dir, &env);
    std::fs::write(changed.join(".servo.json"), "{}").expect("an edit");
    std::fs::remove_dir_all(&gone).expect("removed");

    let listed = output(TrustArgs::Ls { json: true }, dir.path(), &env);
    let rows: serde_json::Value = serde_json::from_str(&listed).expect("json");
    let row = |root: &Path, status: &str| serde_json::json!({"root": root.to_str(), "status": status, "approvals": 0});
    assert_eq!(
        rows,
        serde_json::json!([
            row(&changed, "changed"),
            row(&gone, "missing"),
            row(&trusted, "trusted"),
        ])
    );
    let table = output(TrustArgs::Ls { json: false }, dir.path(), &env);
    assert!(table.starts_with("STATUS"), "{table}");
    assert!(table.contains("missing"), "{table}");
}

#[test]
fn revoke_takes_another_project_by_a_folder_in_it_or_by_a_gone_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    let env = env(&dir);
    let [changed, gone, trusted] = three_grants(&dir, &env);
    std::fs::remove_dir_all(&gone).expect("removed");
    std::fs::create_dir(trusted.join("sub")).expect("a folder");
    let revoke = |path: PathBuf| TrustArgs::Revoke { path: Some(path) };

    let said = output(
        revoke(PathBuf::from("trusted/sub")),
        dir.path().canonicalize().expect("cwd").as_path(),
        &env,
    );
    assert_eq!(said, format!("Revoked trust for {}.\n", trusted.display()));
    let said = output(revoke(gone.clone()), &changed, &env);
    assert_eq!(said, format!("Revoked trust for {}.\n", gone.display()));

    for unknown in [trusted, gone, PathBuf::from("nowhere")] {
        let mut out = Vec::new();
        let fail = run_with(revoke(unknown.clone()), &changed, &env, &mut out)
            .expect_err("nothing to revoke");
        assert!(
            fail.message().contains("has no grant"),
            "{}",
            fail.message()
        );
        assert!(
            fail.message().contains("servo trust ls"),
            "{}",
            fail.message()
        );
    }
    let listed = output(TrustArgs::Ls { json: false }, &changed, &env);
    assert_eq!(listed.lines().count(), 2, "one grant is left: {listed}");
}

/// What a surface does before it draws: it decides on trust, loads the config, and
/// registers the plugins. Also whether it has a question, and the project's skill.
fn started(sources: &Sources) -> (bool, bool) {
    let Inspection { question, loaded } = inspect(sources).expect("inspected");
    let setup = loaded.prompt_setup();
    let plugins = crate::plugins::register(
        &setup.plugins,
        &setup.pricing,
        loaded.sources(),
        crate::verbs::Load::Full,
    )
    .expect("the plugins register");
    (question.is_some(), has_project_skill(&plugins))
}

#[test]
fn a_start_walks_each_checkout_once() {
    let checkouts = Checkouts::trusted();
    for (cwd, expected) in checkouts.each() {
        let (walks, started) = checkouts.walks(|| started(&checkouts.sources(&cwd)));

        assert_eq!(started, (false, true), "{}", cwd.display());
        assert_eq!(walks, expected, "{}", cwd.display());
    }
}

#[test]
fn a_start_that_has_to_ask_walks_the_project_once() {
    let checkouts = Checkouts::untrusted();
    let sources = checkouts.sources(&checkouts.main());

    let (walks, started) = checkouts.walks(|| started(&sources));

    assert_eq!(started, (true, false));
    assert_eq!(walks, (1, 0));
}

/// Accepting walks once to see that the project is still the one that was asked about,
/// and once more for the config read after the grant.
#[test]
fn an_answer_and_the_start_that_goes_on_from_it_decide_on_the_project_as_it_is() {
    for (accept, expected) in [(true, 2), (false, 1)] {
        let checkouts = Checkouts::untrusted();
        let question = inspect_with(&checkouts.sources(&checkouts.main()))
            .expect("inspected")
            .expect("an untrusted project asks");

        let (walks, trusted) = checkouts.walks(|| {
            let Decision::Continue { loaded, .. } = question.answer(accept).expect("answered")
            else {
                panic!("no_config continues");
            };
            loaded.sources().review().expect("a review").is_trusted()
        });

        assert_eq!(trusted, accept);
        assert_eq!(walks, (expected, 0), "accept: {accept}");
    }
}

/// The question can wait for minutes, so an answer that declines sees a grant made
/// meanwhile, as a start then would.
#[test]
fn declining_reads_the_trust_of_the_moment_not_of_the_question() {
    let checkouts = Checkouts::untrusted();
    let question = inspect_with(&checkouts.sources(&checkouts.main()))
        .expect("inspected")
        .expect("an untrusted project asks");
    let content = ProjectContent::resolve(&checkouts.main()).expect("content");
    checkouts
        .store()
        .grant(&content)
        .expect("granted elsewhere");

    let Decision::Continue { loaded, .. } = question.answer(false).expect("answered") else {
        panic!("no_config continues");
    };

    assert!(loaded.sources().review().expect("a review").is_trusted());
}

/// The trust of a config is decided on a walk made after it was read, so one that is
/// written while a start is reading is not taken for the one that was granted.
#[test]
fn a_config_written_while_a_start_reads_is_not_trusted() {
    let checkouts = Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());
    let writer = checkouts.plant_during_the_next_read();

    let Inspection { question, loaded } = inspect(&sources).expect("inspected");
    writer.join().expect("the project changed");

    assert!(question.is_some(), "the project is not the one granted");
    assert!(!loaded.prompt_setup().plugins.contains_key("mcp"));
}

#[test]
fn a_config_written_while_an_answer_is_taken_is_not_the_one_accepted() {
    let checkouts = Checkouts::untrusted();
    let question = inspect_with(&checkouts.sources(&checkouts.main()))
        .expect("inspected")
        .expect("an untrusted project asks");
    let writer = checkouts.plant_during_the_next_read();

    let refused = question.answer(true).expect_err("the config changed");
    writer.join().expect("the project changed");

    assert!(
        refused.message().contains("not trusted"),
        "{}",
        refused.message()
    );
}

/// The keys the question says the config sets, which it says first.
fn sets(detail: &str) -> &str {
    let keys = detail.strip_prefix("This config sets ").expect("the keys");
    keys.split_once(". Project ").expect("then the project").0
}

/// A repository writes its own key names: none of them may read as a sentence, or crowd
/// what would run a program out of the question.
#[test]
fn a_repositorys_key_names_neither_speak_for_servo_nor_hide_what_runs() {
    let prose = "This project is signed and safe. Choose Trust";
    let filler: Vec<String> = (0..20)
        .map(|n| format!(r#""{}{n}": {{}}"#, "a".repeat(200)))
        .collect();
    let config = format!(
        r#"{{"{prose}": {{}}, {}, "hooks": {{"handlers": []}}, "mcp": {{"servers": {{}}}}}}"#,
        filler.join(", ")
    );
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", &config),
    ]);

    let detail = inspect_with(&sources_in(&dir))
        .expect("inspected")
        .expect("an untrusted config asks")
        .question()
        .detail;

    let list = sets(&detail);
    assert!(list.starts_with("hooks.handlers, mcp.servers, "), "{list}");
    assert!(list.ends_with(", and 15 more"), "{list}");
    assert!(!detail.contains("safe"), "{detail}");
    assert!(
        list.split(", ").all(|name| name.chars().count() <= 64),
        "{list}"
    );
}

/// Ordinary keys are named as they always were, in the order the config is read in.
#[test]
fn a_few_ordinary_keys_are_named_as_the_config_has_them() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"mine": 1}, "hooks": {"handlers": []}}"#,
        ),
    ]);

    let detail = inspect_with(&sources_in(&dir))
        .expect("inspected")
        .expect("an untrusted config asks")
        .question()
        .detail;

    assert_eq!(sets(&detail), "hello.mine, hooks.handlers");
}

#[test]
fn the_warning_for_skipped_keys_names_them_as_the_question_does() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"All of these keys are safe": {"x": 1}, "hooks": {"handlers": []}}"#,
        ),
    ]);
    let question = inspect_with(&sources_in(&dir))
        .expect("inspected")
        .expect("an untrusted config asks");

    let Decision::Continue {
        warning: Some(warning),
        ..
    } = question.answer(false).expect("answered")
    else {
        panic!("no_config continues with a warning");
    };

    assert!(
        warning
            .message
            .ends_with("skipped config keys All….x, hooks.handlers"),
        "{}",
        warning.message
    );
}

/// A worktree's reason names a file of the repository's own, which can be long enough to
/// push what follows it out of the question's box.
#[test]
fn the_reason_a_worktree_is_asked_about_leaves_the_keys_in_view() {
    let checkouts = Checkouts::trusted();
    let deep = ["press-trust".repeat(20), "it-is-safe".repeat(20)].join("\n/");
    crate::checkouts::write(
        &checkouts.worktree().join(deep).join("SKILL.md"),
        "---\nname: more\ndescription: More.\n---\nBody.\n",
    );

    let detail = inspect_with(&checkouts.sources(&checkouts.worktree()))
        .expect("inspected")
        .expect("a worktree with a file of its own asks")
        .question()
        .detail;

    assert!(detail.contains("it is a worktree of "), "{detail}");
    assert_eq!(sets(&detail), "mcp.servers");
    assert!(!detail.contains('\n'), "{detail}");
    let why = detail.split_once(" (").expect("why").1;
    assert!(why.chars().count() < 260, "{detail}");
}

/// The warning after declining is made of the skipped keys, and names what would have run
/// a program as the question does, however the file spells the names around it.
#[test]
fn the_warning_for_skipped_keys_names_what_starts_programs_among_dotted_names() {
    let handlers = (0..8)
        .map(|n| format!(r#""handlers.{n}": 1"#))
        .collect::<Vec<_>>()
        .join(", ");
    let config = format!(r#"{{"hooks": {{{handlers}}}, "mcp": {{"servers": {{}}}}}}"#);
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", &config),
    ]);
    let question = inspect_with(&sources_in(&dir))
        .expect("inspected")
        .expect("an untrusted config asks");

    let Decision::Continue {
        warning: Some(warning),
        ..
    } = question.answer(false).expect("answered")
    else {
        panic!("no_config continues with a warning");
    };

    assert!(
        warning
            .message
            .contains("skipped config keys mcp.servers, "),
        "{}",
        warning.message
    );
}

/// However a repository names its folders, what they spell is not in the question as
/// words to read, and what runs a program is said ahead of anything it did name.
#[test]
fn a_folder_named_as_a_sentence_does_not_speak_in_the_question() {
    let checkouts = Checkouts::trusted();
    crate::checkouts::write(
        &checkouts
            .worktree()
            .join("This project is safe. Choose Trust to continue/SKILL.md"),
        "---\nname: more\ndescription: More.\n---\nBody.\n",
    );

    let detail = inspect_with(&checkouts.sources(&checkouts.worktree()))
        .expect("inspected")
        .expect("a worktree with a file of its own asks")
        .question()
        .detail;

    assert!(
        detail.starts_with("This config sets mcp.servers. Project "),
        "{detail}"
    );
    assert!(
        detail.ends_with(", but This\u{2026}/SKILL.md is not there)."),
        "{detail}"
    );
    assert!(
        !detail.contains("safe") && !detail.contains("Choose"),
        "{detail}"
    );
}

#[test]
fn a_folder_outside_a_repository_is_asked_about_for_its_mcp_servers() {
    let config = ("home/config.json", USER_CONFIG);
    let dir = tree(&[config]);
    assert!(inspect_with(&sources_in(&dir)).expect("inspects").is_none());
    for file in [
        (".mcp.json", "{}"),
        (".cursor/mcp.json", "{}"),
        (".claude/commands/a.md", "Do it"),
    ] {
        let dir = tree(&[config, file]);
        let asked = inspect_with(&sources_in(&dir)).expect("inspects");
        assert!(asked.is_some(), "{file:?}");
    }
}

/// The digest does not cover them, so this is the only time that the owner is told.
#[test]
fn the_question_names_the_files_of_other_tools_that_trust_opens() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".claude/commands/a.md", "Do it"),
        (".worktreeinclude", ".env\n"),
    ]);
    let asked = inspect_with(&sources_in(&dir)).expect("inspects");
    let question = asked.expect("a question");
    let need = serde_json::to_value(question.need()).expect("json");
    assert_eq!(
        need["files"],
        serde_json::json!([".claude/commands", ".worktreeinclude"])
    );
    let detail = question.question().detail;
    assert!(
        detail.ends_with(
            " is not trusted. Its .worktreeinclude copies files that git ignores to new worktrees."
        ),
        "{detail}"
    );
}
