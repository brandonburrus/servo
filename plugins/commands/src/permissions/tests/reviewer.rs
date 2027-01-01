//! Choosing the model that reviews, by the keys a person presses.

use servo_agent_plugin_sdk::{
    ConfiguredProvider, ModelPick, OfferedPrice, PageKey, ProviderAdded, ProviderAdmin,
    ProviderChecked, ProviderChoice, ProviderChoices, ProviderRemoved, ProviderSetup,
    ReviewerChoice, ReviewerChoices, SetupKey,
};

use super::screen::*;
use super::*;
use crate::testing::Does;

/// Offers `choices`, and remembers what it was asked and told.
#[derive(Debug, Default)]
struct Reviewers {
    choices: Vec<ReviewerChoice>,
    keeps_keys: bool,
    /// How many keys the provider refuses before it takes one.
    refuses: std::sync::Mutex<usize>,
    asked: std::sync::Mutex<Vec<(Vec<String>, Option<String>)>>,
    added: std::sync::Mutex<Vec<ProviderSetup>>,
}

#[async_trait]
impl ProviderAdmin for Reviewers {
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>> {
        Ok(Vec::new())
    }

    async fn needs_setup(&self) -> Result<bool> {
        Ok(false)
    }

    async fn choices(&self) -> Result<ProviderChoices> {
        Err(Error::Invalid("nobody asks for these".to_owned()))
    }

    async fn check(&self, _: &ProviderSetup) -> Result<ProviderChecked> {
        let mut refuses = self.refuses.lock().expect("nobody panicked");
        if *refuses > 0 {
            *refuses -= 1;
            return Err(Error::Invalid("TypeSafe refused the key".to_owned()));
        }
        Ok(ProviderChecked::default())
    }

    async fn add(&self, setup: &ProviderSetup) -> Result<ProviderAdded> {
        let mut added = self.added.lock().expect("nobody panicked");
        added.push(setup.clone());
        Ok(ProviderAdded::new(
            setup.name.clone(),
            "/home/me/.servo/config.json".to_owned(),
        ))
    }

    async fn remove(&self, _: &str) -> Result<ProviderRemoved> {
        Err(Error::Invalid("nobody asks for this".to_owned()))
    }

    async fn reviewers(&self, used: &[String], also: Option<&str>) -> Result<ReviewerChoices> {
        let mut asked = self.asked.lock().expect("nobody panicked");
        asked.push((used.to_vec(), also.map(str::to_owned)));
        Ok(ReviewerChoices::new(self.choices.clone(), self.keeps_keys))
    }

    async fn test(&self, _: &str) -> Result<String> {
        Err(Error::Invalid("nobody asks for this".to_owned()))
    }
}

fn some(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

const JEV: &str = "typesafe/jev-1.16.0 false";
const SMALL: &str = "anthropic/small false";
const LARGE: &str = "anthropic/large true";

fn reviewers(set: &[&str]) -> Reviewers {
    let typesafe = ProviderChoice::new("typesafe", "TypeSafe")
        .with_preset(Some("typesafe".to_owned()))
        .with_key_env(some(&["TYPESAFE_API_KEY"]))
        .with_key_env_set(some(set));
    let choices = vec![
        ReviewerChoice::new("typesafe/jev-1.16.0", "Jev 1.16")
            .with_provider("TypeSafe".to_owned())
            .with_decides(true)
            .with_price(Some(OfferedPrice::new(42_000, 0, 0)))
            .with_flag_above(Some("0.22".to_owned()))
            .with_receives(some(&["TypeSafe"]))
            .with_new_to(some(&["TypeSafe"]))
            .with_setup(Some(typesafe)),
        ReviewerChoice::new("openrouter/typesafe/jev-1.16", "Jev 1.16")
            .with_provider("OpenRouter".to_owned())
            .with_decides(true)
            .with_receives(some(&["OpenRouter", "TypeSafe"]))
            .with_new_to(some(&["OpenRouter", "TypeSafe"])),
        ReviewerChoice::new("anthropic/small", "small")
            .with_provider("Anthropic".to_owned())
            .with_price(Some(OfferedPrice::new(1_000_000, 5_500_000, 0)))
            .with_receives(some(&["Anthropic"])),
        ReviewerChoice::new("ollama/tiny", "tiny").with_provider("Ollama".to_owned()),
        ReviewerChoice::new("anthropic/large", "The model you start with")
            .with_provider("Anthropic".to_owned())
            .with_receives(some(&["Anthropic"]))
            .with_fallback(true),
    ];
    Reviewers {
        choices,
        keeps_keys: true,
        ..Reviewers::default()
    }
}

/// `/permissions` where the person changes the reviewer and then does `does`.
async fn choosing(
    admin: Reviewers,
    report: PermissionReport,
    picks: Option<&str>,
    does: Vec<Does>,
) -> (Ran, Arc<Reviewers>) {
    let admin = Arc::new(admin);
    let mut fake = session(report);
    fake.current = Some(("anthropic".to_owned(), "large".to_owned()));
    fake.offers = Some(servo_agent_plugin_sdk::ModelOffers::new(
        "anthropic/large",
        Vec::new(),
    ));
    let picks = picks.map(|model| Some(ModelPick::new(model)));
    let mut script = vec![act("reviewer", "mode auto")];
    script.extend(does);
    let ran = on(admin.clone(), picks, fake, config(), script).await;
    (ran, admin)
}

fn setups(admin: &Reviewers) -> Vec<ProviderSetup> {
    admin.added.lock().expect("nobody panicked").clone()
}

#[tokio::test]
async fn auto_offers_other_reviewers_where_the_surface_can() {
    let without = after(Vec::new()).await;
    let has = |ran: &Ran| {
        let auto = labels(ran.row("mode auto"));
        auto.contains(&("Change reviewer", Some(PageKey::Letter('r'))))
    };
    assert!(!has(&without), "nothing can list them");
    let script = Vec::new();
    let with = on(
        Arc::new(reviewers(&[])),
        None,
        session(report()),
        config(),
        script,
    )
    .await;
    assert!(has(&with));
    let manual = labels(with.row("mode manual"));
    assert!(manual.iter().all(|(label, _)| *label != "Change reviewer"));
}

#[tokio::test]
async fn the_list_says_what_each_is_and_who_receives_the_commands() {
    let (ran, admin) = choosing(reviewers(&[]), report(), None, Vec::new()).await;
    assert_eq!(ran.page().title, "Mode › Reviewer");
    let rows: Vec<_> = ran.browser().rows.iter().map(|row| &*row.text).collect();
    assert_eq!(
        rows,
        [
            "Made for decisions",
            "Jev 1.16",
            "Jev 1.16",
            "Your models",
            "small",
            "tiny",
            "The model you start with",
            "All models"
        ]
    );
    let current = ran.row(SMALL);
    assert_eq!(current.mark.text, "●");
    assert!(current.actions.is_empty(), "it reviews already");
    assert_eq!(ran.browser().rows[ran.browser().start].id, SMALL);
    assert_eq!(labels(ran.row(JEV)), [("Use", Some(PageKey::Enter))]);

    let jev = ran.sheet(JEV);
    for says in [
        "Made for decisions. It answers yes or no",
        "Price: $0.042 per 1M tokens, answers free",
        "Flags at: 0.22 and above, an estimate, not measured on this version",
        "Key: needed, you add it next",
        "TypeSafe doesn't get them today",
        "facts about the project, and the earlier commands. Known secrets are removed.",
    ] {
        assert!(jev.contains(says), "`{says}` is not in:\n{jev}");
    }
    let through = "openrouter/typesafe/jev-1.16 false";
    let title = ran.row(through).title.as_deref();
    assert_eq!(title, Some("Jev 1.16, through OpenRouter"));
    let through = ran.sheet(through);
    assert!(
        through.contains("OpenRouter, which passes them on to TypeSafe"),
        "{through}"
    );
    assert!(through.contains("Price: not known"), "{through}");
    let small = ran.sheet(SMALL);
    assert!(
        small.contains("$1 in and $5.50 out per 1M tokens"),
        "{small}"
    );
    assert!(small.contains("Gets them already"), "{small}");
    let tiny = ran.sheet("ollama/tiny false");
    assert!(tiny.contains("Nobody else"), "{tiny}");
    let anyway = ran.sheet(LARGE);
    assert!(anyway.contains("so anthropic/large reviews"), "{anyway}");

    let asked = admin.asked.lock().expect("nobody panicked").clone();
    let used = some(&["anthropic/large", "anthropic/small"]);
    assert_eq!(asked, [(used, None)]);
}

#[tokio::test]
async fn one_that_gets_the_commands_already_is_used_without_a_question() {
    let mut now = report();
    let reviewer = now.reviewer.as_mut().expect("one reviews");
    reviewer.model = "openai/other".to_owned();
    let does = vec![act("use", SMALL)];
    let (ran, _) = choosing(reviewers(&[]), now, None, does).await;
    assert!(ran.asked().is_empty());
    assert_eq!(ran.wrote(), [set("model.permissions", "anthropic/small")]);
    assert_eq!(
        ran.session
            .applied
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert_eq!(
        ran.said(),
        ["anthropic/small reviews from the next command. Saved in /home/me/.servo/config.json"]
    );
}

#[tokio::test]
async fn the_model_that_reviews_anyway_takes_the_reviewer_out() {
    let does = vec![act("use", LARGE)];
    let (ran, _) = choosing(reviewers(&[]), report(), None, does).await;
    assert_eq!(ran.wrote(), [("model.permissions".to_owned(), None)]);
}

#[tokio::test]
async fn who_is_new_to_the_commands_is_said_before_anything_is_saved() {
    let through = "openrouter/typesafe/jev-1.16 false";
    let does = vec![act("use", through), chose(1), act("use", through), back()];
    let (ran, _) = choosing(reviewers(&[]), report(), None, does).await;
    assert_eq!(ran.wrote(), []);
    let asked = ran.asked();
    let question = asked[0];
    assert_eq!(
        question.title,
        "OpenRouter and TypeSafe will receive your commands"
    );
    assert_eq!(
        question.path,
        ["Permissions", "Mode", "Reviewer", "Jev 1.16"]
    );
    let says = text(&question.text);
    for part in [
        "OpenRouter gets the following and passes it on to TypeSafe:",
        "• What you typed",
        "• The earlier commands, and whether they ran",
        "the model's replies are never sent",
    ] {
        assert!(says.contains(part), "`{part}` is not in:\n{says}");
    }
    assert!(!says.contains("script"), "{says}");

    let does = vec![act("use", through), chose(0)];
    let (ran, _) = choosing(reviewers(&[]), report(), None, does).await;
    let wrote = set("model.permissions", "openrouter/typesafe/jev-1.16");
    assert_eq!(ran.wrote(), [wrote]);
}

#[tokio::test]
async fn one_without_a_key_is_added_once_its_key_is_taken() {
    let admin = reviewers(&["TYPESAFE_API_KEY"]);
    *admin.refuses.lock().expect("nobody panicked") = 1;
    let does = vec![
        act("use", JEV),
        chose(0),
        typed(" sk-secret "),
        chose(0),
        chose(0),
    ];
    let (ran, admin) = choosing(admin, report(), None, does).await;
    let titles: Vec<_> = ran.asked().iter().map(|asked| &*asked.title).collect();
    assert_eq!(
        titles,
        [
            "TypeSafe will receive your commands",
            "Paste your key for TypeSafe",
            "TypeSafe could not be set up",
            "Paste your key for TypeSafe",
        ]
    );
    let field = ran.asked()[1].field.clone().expect("a box");
    assert!(field.secret);
    assert!(!format!("{:?}", ran.seen).contains("sk-secret"));
    let added = setups(&admin);
    let [setup] = added.as_slice() else {
        panic!("{added:?}");
    };
    assert_eq!(setup.reviewer.as_deref(), Some("jev-1.16.0"));
    assert_eq!(setup.preset.as_deref(), Some("typesafe"));
    assert_eq!(setup.default_model, None);
    assert!(matches!(&setup.key, SetupKey::Env(name) if name == "TYPESAFE_API_KEY"));
    assert_eq!(ran.wrote(), [], "the entry and the reviewer are one write");
}

#[tokio::test]
async fn going_back_from_the_key_adds_nothing() {
    // One step back is who receives the commands, and back from there is the list.
    let does = vec![act("use", JEV), chose(0), back(), back()];
    let (ran, admin) = choosing(reviewers(&[]), report(), None, does).await;
    assert_eq!(ran.asked().len(), 3);
    assert!(setups(&admin).is_empty());
}

#[tokio::test]
async fn without_a_keychain_it_asks_which_variable_has_the_key() {
    let mut admin = reviewers(&[]);
    admin.keeps_keys = false;
    let does = vec![act("use", JEV), chose(0), typed("$MY_KEY")];
    let (ran, admin) = choosing(admin, report(), None, does).await;
    let field = ran.asked()[1].field.clone().expect("a box");
    assert!(!field.secret, "it is a name");
    assert_eq!(field.hint, "TYPESAFE_API_KEY");
    assert!(matches!(&setups(&admin)[0].key, SetupKey::Env(name) if name == "MY_KEY"));
}

#[tokio::test]
async fn any_other_model_is_chosen_from_the_whole_list() {
    let does = vec![act("all", "all models")];
    let (ran, admin) = choosing(reviewers(&[]), report(), Some("ollama/tiny"), does.clone()).await;
    assert_eq!(ran.wrote(), [set("model.permissions", "ollama/tiny")]);
    let asked = admin.asked.lock().expect("nobody panicked").clone();
    assert_eq!(asked[1].1.as_deref(), Some("ollama/tiny"));
    // The one that reviews already changes nothing.
    let (ran, _) = choosing(reviewers(&[]), report(), Some("anthropic/small"), does).await;
    assert_eq!(ran.wrote(), []);
}

#[tokio::test]
async fn outside_auto_the_reviewer_is_not_said_to_get_commands_today() {
    let mut now = report();
    now.mode = PermissionMode::Manual;
    now.reviewer.as_mut().expect("one is set").reviews.clear();
    let does = vec![act("use", LARGE)];
    let (ran, admin) = choosing(reviewers(&[]), now, None, does).await;
    let asked = admin.asked.lock().expect("nobody panicked").clone();
    assert_eq!(asked[0].0, some(&["anthropic/large"]));
    assert!(
        ran.said()[0].contains("once you use Auto"),
        "{:?}",
        ran.said()
    );
}
