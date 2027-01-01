use std::sync::Mutex;

use servo_agent_plugin_sdk::{
    ModelPick, ProviderAdded, ProviderChecked, ProviderChoices, ProviderRemoved, ProviderSetUp,
    ProviderSetup,
};

use super::*;
use crate::testing::{Fake, Said};

#[derive(Default)]
struct Admin {
    providers: Vec<ConfiguredProvider>,
    removed: Mutex<Vec<String>>,
    fails: bool,
}

#[async_trait]
impl ProviderAdmin for Admin {
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>> {
        Ok(self.providers.clone())
    }

    async fn needs_setup(&self) -> Result<bool> {
        Ok(false)
    }

    async fn choices(&self) -> Result<ProviderChoices> {
        Ok(ProviderChoices::default())
    }

    async fn check(&self, _setup: &ProviderSetup) -> Result<ProviderChecked> {
        Ok(ProviderChecked::default())
    }

    async fn add(&self, _setup: &ProviderSetup) -> Result<ProviderAdded> {
        Ok(ProviderAdded::default())
    }

    async fn remove(&self, name: &str) -> Result<ProviderRemoved> {
        if self.fails {
            return Err(Error::Other("the config cannot be written".to_owned()));
        }
        self.removed.lock().expect("not poisoned").push(name.into());
        Ok(ProviderRemoved::new(
            "config.json",
            Some("provider/b".into()),
        ))
    }

    async fn test(&self, name: &str) -> Result<String> {
        match self.fails {
            true => Err(Error::Other(format!("{name} could not be asked"))),
            false => Ok(format!("{name} lists 2 models")),
        }
    }
}

/// Provider `a`, which serves the default model, and `b`.
fn two() -> Admin {
    Admin {
        providers: vec![
            ConfiguredProvider::new("a", "messages", "$A (set)")
                .with_default_model(Some("one".to_owned())),
            ConfiguredProvider::new("b", "chat_completions", "keychain"),
        ],
        ..Admin::default()
    }
}

fn surface(admin: Admin) -> (Said, Arc<Admin>) {
    let admin = Arc::new(admin);
    let mut said = Said::new();
    said.providers = Some(Arc::clone(&admin) as Arc<dyn ProviderAdmin>);
    (said, admin)
}

async fn run(args: &str, surface: &Said, session: Arc<Fake>) {
    Provider
        .run(args, surface, session)
        .await
        .expect("it says what is wrong itself");
}

fn warned(surface: &Said) -> String {
    let warnings = surface.warnings.lock().expect("not poisoned");
    let said = warnings.iter().map(|warning| format!("{warning:?}"));
    said.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn it_lists_the_providers_without_a_key() {
    let (said, _) = surface(two());
    run("", &said, Fake::ready()).await;
    let table = said.said().join("");
    assert!(
        table.contains("| a | messages | $A (set) | one |"),
        "{table}"
    );
    assert!(
        table.contains("| b | chat_completions | keychain |  |"),
        "{table}"
    );
    assert!(said.heard_done());

    let (said, _) = surface(Admin::default());
    run("", &said, Fake::ready()).await;
    assert!(said.said().join("").contains("/provider add"));
}

#[tokio::test]
async fn a_provider_that_was_set_up_is_loaded_and_its_model_asked() {
    let (mut said, _) = surface(two());
    let pick = ModelPick::new("c/new").with_save_default(true);
    said.set_up = Some(ProviderSetUp::new("c", Some(pick)));
    let session = Fake::ready();
    run("add", &said, session.clone()).await;
    assert_eq!(session.switches(), ["c/new"]);
    assert_eq!(said.said(), ["c was added", "The model is now c/new"]);
    assert_eq!(warned(&said), "", "the setup saved the default itself");
}

#[tokio::test]
async fn a_setup_that_was_left_says_nothing() {
    let (said, _) = surface(two());
    run("add", &said, Fake::ready()).await;
    assert!(said.said().is_empty() && warned(&said).is_empty());
}

/// The config has it either way, so only what the session does not know is said.
#[tokio::test]
async fn a_session_that_cannot_reload_says_so() {
    for session in [Fake::mid_turn(), Fake::reload_failing()] {
        let (mut said, _) = surface(two());
        said.set_up = Some(ProviderSetUp::new("c", Some(ModelPick::new("c/new"))));
        run("add", &said, session.clone()).await;
        let warned = warned(&said);
        assert!(warned.contains("c was added, but"), "{warned}");
        assert!(warned.contains("/reload"), "{warned}");
        assert!(session.switches().is_empty());
    }
}

#[tokio::test]
async fn one_is_removed_only_after_a_yes() {
    for (takes, gone) in [(None, 0), (Some(1), 0), (Some(0), 1)] {
        let (mut said, admin) = surface(two());
        said.takes = takes;
        run("rm b", &said, Fake::showing("a", "one")).await;
        let removed = admin.removed.lock().expect("not poisoned").len();
        assert_eq!(removed, gone, "{takes:?}");
        assert_eq!(*said.offered.lock().expect("not poisoned"), ["Remove b?"]);
        assert_eq!(said.said().len(), gone);
    }
}

#[tokio::test]
async fn one_that_is_in_use_or_not_there_is_not_removed() {
    for (name, session, why) in [
        ("b", Fake::showing("b", "m"), "this session asks b/m"),
        ("a", Fake::showing("b", "m"), "new sessions start on a/one"),
        ("c", Fake::ready(), "the configured ones are a, b"),
    ] {
        let (mut said, admin) = surface(two());
        said.takes = Some(0);
        run(&format!("rm {name}"), &said, session).await;
        assert!(warned(&said).contains(why), "{}", warned(&said));
        assert!(admin.removed.lock().expect("not poisoned").is_empty());
    }
}

#[tokio::test]
async fn a_test_prints_what_it_found_or_why_it_failed() {
    let (said, _) = surface(two());
    run("test a", &said, Fake::ready()).await;
    assert_eq!(said.said(), ["a lists 2 models"]);

    let (mut said, _) = surface(Admin {
        fails: true,
        ..two()
    });
    said.takes = Some(0);
    run("test a", &said, Fake::ready()).await;
    run("rm b", &said, Fake::ready()).await;
    let warned = warned(&said);
    assert!(warned.contains("a could not be asked"), "{warned}");
    assert!(warned.contains("cannot be written"), "{warned}");
}

#[tokio::test]
async fn any_other_form_is_refused_with_the_ones_there_are() {
    for args in ["rm", "test", "add x", "rm a b", "what"] {
        let (said, _) = surface(two());
        run(args, &said, Fake::ready()).await;
        assert!(warned(&said).contains("/provider rm <name>"), "{args}");
    }
    let nowhere = Said::new();
    let refused = Provider.run("", &nowhere, Fake::ready()).await;
    assert!(refused.is_err());
}
