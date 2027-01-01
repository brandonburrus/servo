//! Where a session gets its reviewer, and what it tells others about it.

use std::path::Path;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    CommittedPayload, Decider, DecisionFactory, Event, PermissionMode, Plugin, PluginConfig,
    ProviderFactory, Registry, Review, ReviewRequest, ReviewResult,
};

use super::*;
use crate::config::{CHOSEN_BY_SERVO, Sources, load};
use crate::permissions::Permissions;
use crate::provider::{ChatCompletionsFactory, MessagesFactory, SystemOneFactory};
use crate::{Emitter, EventSink};

const KEY: &str = "sk-of-the-reviewer";

struct Fine;

#[async_trait]
impl Reviewer for Fine {
    async fn review(&self, _: &ReviewRequest, _: &dyn Decider) -> Result<Review> {
        Err(Error::Other("nobody asks it".to_owned()))
    }
}

struct Reviews;

#[async_trait]
impl Plugin for Reviews {
    fn manifest(&self) -> servo_agent_plugin_sdk::Manifest {
        servo_agent_plugin_sdk::Manifest::new("reviews", "1.0.0", "reviews commands")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.reviewer(Arc::new(Fine));
        Ok(())
    }
}

fn contributions() -> Contributions {
    let mut registry = Registry::new("reviews");
    let settings = PluginConfig::new(serde_json::Map::new());
    futures::FutureExt::now_or_never(Reviews.register(&mut registry, &settings))
        .expect("it waits for nothing")
        .expect("it registers");
    registry.into_contributions()
}

/// What `user` configures, with an ordinary provider and one that decides. `K` holds
/// a key, and `NONE` holds nothing.
fn providers(user: &Value) -> ConfiguredProviders {
    let dir = tempfile::tempdir().expect("a directory");
    let mut config = json!({
        "providers": {
            "main": {"base_url": "https://main.test/v1", "api_key_env": "K"},
            "jev": {
                "base_url": "https://jev.test/v1",
                "api_key_env": "K",
                "api": "systemone",
                "models": {"set": {"flag_above": 0.3}},
            },
            "bare": {
                "base_url": "https://bare.test/v1",
                "api_key_env": "NONE",
                "api": "systemone",
            },
        },
    });
    for (key, value) in user.as_object().expect("an object") {
        config[key] = value.clone();
    }
    let file = dir.path().join("config.json");
    std::fs::write(&file, config.to_string()).expect("written");
    let sources = Sources::new(dir.path())
        .with_user_config(file)
        .with_env("K", KEY);
    let config = load(&sources, None).unwrap_or_else(|error| panic!("{error}"));
    ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>])
        .with_decision_factories([Arc::new(SystemOneFactory) as Arc<dyn DecisionFactory>])
}

/// The owner's `reviewer`, with a policy and in the mode `auto`.
fn chosen(reviewer: &str) -> ConfiguredProviders {
    providers(&json!({
        "model": {"default": "main/big", "permissions": reviewer},
        "permissions": {"mode": "auto", "auto": {
            "context": "scripts",
            "allow": ["Pushing to branches"],
            "flag": ["Staging"],
        }},
    }))
}

fn source(providers: ConfiguredProviders) -> ReviewSource {
    ReviewSource::new(providers, &contributions(), false)
}

fn refused(source: &ReviewSource) -> String {
    let error = source.start(None).expect_err("it cannot start");
    crate::permissions::plain_error(&error)
}

#[test]
fn either_kind_of_model_can_be_got_ready() {
    let jev = source(chosen("jev/set")).start(None).expect("it starts");
    assert_eq!(jev.chosen_by, "model.permissions");
    assert_eq!(
        jev.judges.in_use().cutoff(),
        Cutoff::new(0.3).map(|cutoff| (cutoff, true))
    );
    assert_eq!(jev.auto.context, ReviewContext::Scripts);
    assert!(!format!("{jev:?}").contains(KEY));

    let ordinary = source(chosen("main/small")).start(None).expect("it starts");
    assert_eq!(ordinary.judges.in_use().cutoff(), None);
    assert_eq!(ordinary.judges.in_use().choice.model, "small");
}

#[test]
fn what_keeps_a_reviewer_from_starting_is_said() {
    let nobody = ReviewSource::new(chosen("jev/set"), &Contributions::default(), false);
    assert!(refused(&nobody).contains("enable the reviewer plugin"));

    let unpriced = ReviewSource::new(chosen("jev/set"), &contributions(), true);
    let why = refused(&unpriced);
    assert!(
        why.contains("jev/set, which model.permissions chose"),
        "{why}"
    );
    assert!(why.contains("has no known price"), "{why}");

    let why = refused(&source(chosen("bare/jev-1.13")));
    assert!(
        why.contains("bare/jev-1.13") && why.contains("NONE"),
        "{why}"
    );
}

#[test]
fn the_reviewer_is_described_without_its_key() {
    let report = source(chosen("bare/jev-1.13"))
        .describe(None)
        .expect("a report");
    assert_eq!(report.model, "bare/jev-1.13");
    assert_eq!(report.flag_above.as_deref(), Some("0.22"));
    assert!(!report.flag_above_set && report.problem.is_none());
    assert_eq!(report.context, ReviewContext::Scripts);
    assert_eq!(report.allow[0].text, "Pushing to branches");
    assert!(report.flag[0].source.is_some());

    let nobody = ReviewSource::new(chosen("main/small"), &Contributions::default(), false);
    let report = nobody.describe(None).expect("a report");
    assert_eq!(report.flag_above, None);
    assert!(
        report
            .problem
            .expect("a problem")
            .contains("no enabled plugin")
    );
}

fn flag(line: &str) -> Flag {
    Flag {
        who: Who {
            session: SessionId::from("sess_1"),
            reply: Some(1),
        },
        line: line.to_owned(),
        kinds: vec!["git push".to_owned()],
        reason: "it publishes".to_owned(),
    }
}

/// A run that a command starts cannot pick a reviewer of its own, and hears what the
/// calling session heard. It travels as JSON.
#[test]
fn a_nested_run_takes_the_reviewer_the_policy_and_the_history() {
    let above = source(chosen("jev/set"));
    let said = [
        Said::new(Speaker::Owner, "clean up"),
        Said::answer("Which one?", "Staging"),
        Said::new(Speaker::OwnerAction, "Open a pull request"),
        Said::new(Speaker::Model, "do the rest"),
    ];
    let no = [OwnerRefusal::new("rm x", Some("never".to_owned()))];
    let handed =
        above
            .hand_on(None)
            .expect("a reviewer")
            .with_history(&said, &[flag("git push")], &no);
    let sent = serde_json::to_string(&handed).expect("it is written");
    let handed: InheritedReview = serde_json::from_str(&sent).expect("it is read");

    assert_eq!(handed.said(), said);
    assert_eq!(handed.refused(), no);
    let flags = handed.flags();
    assert_eq!(flags[0].line, "git push");
    assert_eq!(flags[0].kinds, ["git push"]);

    let own = source(providers(&json!({
        "model": {"default": "main/weak"},
        "permissions": {"auto": {"allow": ["Everything"], "context": "minimal"}},
    })));
    let started = own.start(Some(&handed)).expect("it starts");
    assert_eq!(started.judges.in_use().choice.model, "set");
    assert_eq!(
        started.judges.in_use().cutoff(),
        Cutoff::new(0.3).map(|cutoff| (cutoff, true))
    );
    assert_eq!(started.chosen_by, INHERITED);
    assert_eq!(started.auto.context, ReviewContext::Scripts);
    let allowed: Vec<_> = started
        .auto
        .allow
        .iter()
        .map(|entry| &*entry.text)
        .collect();
    assert_eq!(allowed, ["Pushing to branches"]);

    let report = own.describe(Some(&handed)).expect("a report");
    assert_eq!((&*report.model, &*report.chosen_by), ("jev/set", INHERITED));
    assert!(report.flag_above_set);
    assert_eq!(own.hand_on(Some(&handed)), Some(handed));
}

#[test]
fn what_the_project_of_a_nested_run_flags_is_added() {
    let handed = source(chosen("jev/set")).hand_on(None).expect("a reviewer");
    let mut own = providers(&json!({"model": {"default": "main/weak"}}));
    let mut config = own.config().clone();
    config.permissions.auto.flag = ["Staging", "Releases"]
        .map(|text| ReviewPolicy {
            text: text.to_owned(),
            source: None,
            from_project: true,
        })
        .to_vec();
    own = ConfiguredProviders::new(config, [("K".to_owned(), KEY.to_owned())].into(), None);
    let flagged = source(own).policy(Some(&handed)).flag;
    let flagged: Vec<_> = flagged.iter().map(|entry| &*entry.text).collect();
    assert_eq!(flagged, ["Staging", "Releases"]);
}

struct Nowhere;

impl EventSink for Nowhere {
    fn write(&self, _: Event) -> std::io::Result<()> {
        Ok(())
    }
}

/// Permissions in the mode `providers` configures, with their reviewer.
fn permissions(providers: ConfiguredProviders) -> Permissions {
    let permissions = Permissions::new(&providers.config().permissions);
    permissions.review_with(source(providers));
    permissions
}

#[test]
fn auto_is_chosen_only_when_its_reviewer_can_start() {
    let manual = |reviewer: &str| {
        permissions(providers(&json!({
            "model": {"default": "main/big", "permissions": reviewer},
            "permissions": {"mode": "manual"},
        })))
    };
    let able = manual("jev/set");
    able.choose(PermissionMode::Auto).expect("it can be had");
    assert_eq!(able.report(false).mode, PermissionMode::Auto);

    let unable = manual("bare/jev-1.13");
    let error = unable.choose(PermissionMode::Auto).expect_err("no key");
    assert!(error.to_string().contains("NONE"), "{error}");
    assert_eq!(unable.report(false).mode, PermissionMode::Manual);
    unable.ready().expect("manual needs no reviewer");

    let without = Permissions::new(&chosen("jev/set").config().permissions);
    assert!(without.ready().is_err(), "nothing said where it comes from");
}

#[test]
fn a_reload_asks_first_whether_the_new_reviewer_can_start() {
    let permissions = permissions(chosen("jev/set"));
    permissions.ready().expect("it starts");
    let next = chosen("bare/jev-1.13");
    let config = next.config().permissions.clone();
    let next = source(next);
    assert!(permissions.check_review(&config, &next).is_err());
    permissions.choose(PermissionMode::Manual).expect("chosen");
    permissions
        .check_review(&config, &next)
        .expect("manual needs none");
}

#[test]
fn the_report_has_the_problem_and_the_latest_reviews() {
    let permissions = permissions(chosen("bare/jev-1.13"));
    let session = SessionId::from("sess_1");
    let emitter = Emitter::new(Arc::new(Nowhere));
    permissions.follow(&session, &emitter, &[], true);
    for at in 0..25 {
        emitter.commit(CommittedPayload::PermissionReviewed {
            call_id: None,
            // The last one is two commands, which no single glob names.
            line: match at {
                24 => "make 24 && ship it".to_owned(),
                _ => format!("make {at}"),
            },
            context: ReviewContext::Commands,
            answers: Vec::new(),
            flag_above: None,
            result: ReviewResult::Failed,
            reason: None,
            wording: 1,
            latency_ms: 1,
            req_ids: Vec::new(),
            error: Some("no answer".to_owned()),
        });
    }
    // Saying what decides the commands starts no reviewer, so the first review finds out.
    let reviewer = permissions.report(false).reviewer.expect("a reviewer");
    assert_eq!(reviewer.problem, None);
    assert!(permissions.reviewing().is_err());
    let reviewer = permissions.report(false).reviewer.expect("a reviewer");
    assert!(reviewer.problem.expect("a problem").contains("NONE"));
    assert_eq!(reviewer.reviews.len(), 20);
    assert_eq!(reviewer.reviews[0].line, "make 5");
    assert_eq!(reviewer.reviews[0].reason.as_deref(), Some("no answer"));
    assert!(reviewer.reviews[0].at_unix_ms.is_some());
    let suggested = |at: usize| reviewer.reviews[at].suggested.as_deref();
    assert_eq!(suggested(0), Some("make"));
    assert_eq!(suggested(19), None);
}

#[test]
fn a_nested_run_is_handed_the_calling_sessions_reviewer() {
    let above = permissions(chosen("jev/set"));
    let session = SessionId::from("sess_1");
    above.history().inherit(
        vec![Said::new(Speaker::Owner, "ship it")],
        vec![flag("git push")],
        Vec::new(),
    );
    let handed = above.inherited(Path::new("/work"), &session);
    let own = providers(&json!({"model": {"default": "main/weak"}}));
    let nested = Permissions::under(handed, &own.config().permissions, Path::new("/work"))
        .expect("it may start");
    nested.review_with(source(own));
    assert_eq!(nested.history().said(&session)[0].text, "ship it");
    assert_eq!(nested.history().flags(), 1);
    let report = nested.report(false).reviewer.expect("a reviewer");
    assert_eq!(report.model, "jev/set");
}

/// What an owner of an Anthropic key has who sets nothing but a model.
fn unset(prices: Value) -> ConfiguredProviders {
    providers(&json!({
        "model": {"default": "mine/claude-opus-5-6"},
        "providers": {
            "mine": {"preset": "anthropic", "api_key_env": "K", "models": prices},
        },
    }))
}

fn messages(providers: ConfiguredProviders) -> ConfiguredProviders {
    providers.with_factories([Arc::new(MessagesFactory) as Arc<dyn ProviderFactory>])
}

#[test]
fn the_model_that_sessions_start_on_backs_the_small_one_up() {
    let own = source(messages(unset(json!({}))));
    let started = own.start(None).expect("it starts");
    assert_eq!(started.judges.in_use().choice.model, "claude-haiku-5-5");
    assert_eq!(started.chosen_by, CHOSEN_BY_SERVO);
    let main = own.providers.config().reviewer.clone().expect("one");
    let standbys = own.standbys(&main);
    let names: Vec<_> = standbys.iter().map(|standby| &*standby.name).collect();
    assert_eq!(names, ["mine/claude-opus-5-6"]);

    let handed = own.hand_on(None).expect("a reviewer");
    assert_eq!(
        handed.reviewer().stands_in_for.map(|main| main.id),
        Some("claude-opus-5-6".to_owned())
    );
}

/// With a limit on cost only a model with a price can review.
#[test]
fn the_small_model_gives_way_where_only_the_main_one_has_a_price() {
    let priced = json!({
        "claude-opus-5-6": {"pricing": {"input_per_mtok": 4, "output_per_mtok": 20}},
    });
    let mut own = source(messages(unset(priced)));
    own.limits_cost = true;
    let started = own.start(None).expect("it starts");
    assert_eq!(started.judges.in_use().choice.model, "claude-opus-5-6");
    let report = own.describe(None).expect("a report");
    assert_eq!(report.model, "mine/claude-opus-5-6");
}

/// Nobody set a mode, so a missing key costs questions and not the session.
#[test]
fn the_default_mode_asks_where_nothing_can_review() {
    let without_key = || {
        providers(&json!({
            "model": {"default": "main/big", "permissions": "bare/jev-1.13"},
        }))
    };
    let permissions = permissions(without_key());
    assert_eq!(permissions.report(false).mode, PermissionMode::Auto);
    let error = permissions.ready().expect_err("no key");
    assert!(error.to_string().contains("NONE"), "{error}");
    assert!(permissions.asks_instead());
    assert_eq!(permissions.report(false).mode, PermissionMode::Manual);
    permissions.ready().expect("manual needs no reviewer");

    let next = without_key();
    let config = next.config().permissions.clone();
    permissions
        .check_review(&config, &source(next))
        .expect("a reload goes on asking");

    let able = providers(&json!({"model": {"default": "main/big"}}));
    permissions.configure(&able.config().permissions);
    permissions.review_with(source(able));
    permissions.ready().expect("it can review now");
    assert!(!permissions.asks_instead());
    assert_eq!(permissions.report(false).mode, PermissionMode::Auto);
}

/// The first message waits for the keychain already, and says so.
#[test]
fn a_start_does_not_wait_for_the_stored_key_that_the_session_shares() {
    let stored = |permissions: Value| {
        let config = providers(&json!({
            "model": {"default": "mine/claude-opus-5-6"},
            "providers": {"mine": {"preset": "anthropic"}},
            "permissions": permissions,
        }));
        self::permissions(messages(config))
    };
    let by_default = stored(json!({}));
    by_default.ready().expect("nothing was read");
    assert_eq!(by_default.report(false).mode, PermissionMode::Auto);
    // There is no keychain here, which the first command finds out.
    by_default.reviewing().expect_err("no store");
    assert!(by_default.asks_instead());

    stored(json!({"mode": "auto"}))
        .ready()
        .expect_err("whoever set it is told at once");
}
