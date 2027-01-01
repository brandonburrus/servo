use std::sync::Mutex;

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{
    ConfiguredProvider, FrontendServices as _, FrontendStart, ImportAdmin, OfferedModel,
    OfferedPrice, PermissionMode, ProviderAdded, ProviderChoices, ProviderRemoved, Result,
    ReviewerChoice, ReviewerChoices, SessionHandle,
};

use super::*;
use crate::opening::tests::Desk;
use crate::seen;

/// A config that is only remembered, and providers that answer what the test says.
#[derive(Default)]
pub(crate) struct Admin {
    choices: Vec<ProviderChoice>,
    no_keychain: bool,
    needed: bool,
    /// Why the next checks fail, in order, before one goes through.
    refuses: Mutex<Vec<String>>,
    models: Vec<String>,
    /// Who could review commands.
    reviewers: ReviewerChoices,
    /// The provider that cannot be written down.
    unwritten: Option<&'static str>,
    /// What was asked of it, with the key where one came along.
    heard: Mutex<Vec<String>>,
    added: Mutex<Vec<ProviderSetup>>,
}

impl Admin {
    fn with(choices: Vec<ProviderChoice>) -> Self {
        Self {
            choices,
            models: vec!["large".to_owned(), "small".to_owned()],
            ..Self::default()
        }
    }

    fn heard(&self) -> Vec<String> {
        self.heard.lock().expect("not poisoned").clone()
    }

    pub(crate) fn added(&self) -> Vec<ProviderSetup> {
        self.added.lock().expect("not poisoned").clone()
    }
}

fn said(setup: &ProviderSetup) -> String {
    let key = match &setup.key {
        SetupKey::None => "no key".to_owned(),
        SetupKey::Env(name) => format!("${name}"),
        SetupKey::Given(key) => format!("key {}", key.expose_secret()),
        _ => "?".to_owned(),
    };
    let of = |part: &Option<String>| part.clone().unwrap_or_else(|| "-".to_owned());
    format!(
        "{} preset {} api {} at {} with {key}",
        setup.name,
        of(&setup.preset),
        of(&setup.api),
        of(&setup.base_url)
    )
}

#[async_trait]
impl ProviderAdmin for Admin {
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>> {
        Ok(vec![ConfiguredProvider::new(
            "mine", "messages", "$K (set)",
        )])
    }

    async fn needs_setup(&self) -> Result<bool> {
        Ok(self.needed)
    }

    async fn choices(&self) -> Result<ProviderChoices> {
        Ok(ProviderChoices::new(
            self.choices.clone(),
            !self.no_keychain,
        ))
    }

    async fn check(&self, setup: &ProviderSetup) -> Result<ProviderChecked> {
        self.heard.lock().expect("not poisoned").push(said(setup));
        let mut refuses = self.refuses.lock().expect("not poisoned");
        if !refuses.is_empty() {
            return Err(Error::Other(refuses.remove(0)));
        }
        let models = self.models.iter().map(OfferedModel::new).collect();
        Ok(ProviderChecked::new(
            models,
            Some("Only so much".to_owned()),
        ))
    }

    async fn add(&self, setup: &ProviderSetup) -> Result<ProviderAdded> {
        if self.unwritten == Some(&*setup.name) {
            return Err(Error::Other("the disk is full".to_owned()));
        }
        self.added.lock().expect("not poisoned").push(setup.clone());
        Ok(ProviderAdded::new(&setup.name, "config.json"))
    }

    async fn first_reviewers(&self, _setup: &ProviderSetup) -> Result<ReviewerChoices> {
        Ok(self.reviewers.clone())
    }

    async fn remove(&self, _name: &str) -> Result<ProviderRemoved> {
        Err(Error::Other("nothing is removed here".to_owned()))
    }

    async fn test(&self, _name: &str) -> Result<String> {
        Err(Error::Other("nothing is tested here".to_owned()))
    }
}

fn anthropic() -> ProviderChoice {
    ProviderChoice::new("anthropic", "Anthropic")
        .with_preset(Some("anthropic".to_owned()))
        .with_base_url("https://api.anthropic.com/v1".to_owned())
        .with_key_env(vec!["ANTHROPIC_API_KEY".to_owned()])
}

fn with_key() -> ProviderChoice {
    anthropic().with_key_env_set(vec!["ANTHROPIC_API_KEY".to_owned()])
}

fn ollama() -> ProviderChoice {
    ProviderChoice::new("ollama", "Ollama")
        .with_preset(Some("ollama".to_owned()))
        .with_base_url("http://localhost:11434/v1".to_owned())
        .with_local(true)
}

fn copilot() -> ProviderChoice {
    ProviderChoice::new("copilot", "GitHub Copilot")
        .with_preset(Some("copilot".to_owned()))
        .with_base_url("https://github.com".to_owned())
        .with_signs_in(true)
}

fn cloud() -> ProviderChoice {
    ProviderChoice::new("cloud", "Cloudy")
        .with_api(Some("chat_completions".to_owned()))
        .with_base_url("https://${ACCOUNT}.cloud.test/v1".to_owned())
        .with_key_env(vec!["ACCOUNT".to_owned(), "CLOUD_KEY".to_owned()])
        .with_key_env_set(vec!["ACCOUNT".to_owned(), "CLOUD_KEY".to_owned()])
        .with_untested(true)
}

impl Desk {
    /// Wait for the step that has `text` on it, and until it takes keys.
    pub(crate) async fn step(&self, text: &str) {
        self.until(text, |desk| {
            desk.screen().contains(text) && desk.shared.app().modal_takes_keys()
        })
        .await;
        self.shared.app().read_the_box();
    }

    pub(crate) fn enter(&self) {
        self.press(KeyCode::Enter, KeyModifiers::NONE);
    }

    pub(crate) fn escape(&self) {
        self.press(KeyCode::Esc, KeyModifiers::NONE);
    }
}

/// The screen without its title, which names the directory the tests run in.
pub(crate) fn band(desk: &Desk) -> String {
    let screen = desk.screen();
    screen.lines().skip(1).collect::<Vec<_>>().join("\n")
}

pub(crate) type Doing = tokio::task::JoinHandle<Result<Option<ProviderSetUp>>>;

/// A session with `admin` leading the person through a setup for `purpose`.
async fn led(admin: &Arc<Admin>, purpose: Purpose) -> (Desk, Doing) {
    let desk = Desk::over(
        FrontendStart::default(),
        Some(Arc::clone(admin) as Arc<dyn ProviderAdmin>),
    );
    desk.host.goes_on();
    desk.ready().await;
    let (shared, admin) = (Arc::clone(&desk.shared), Arc::clone(admin));
    let doing = tokio::spawn(async move { shared.set_up(&*admin, purpose).await });
    (desk, doing)
}

/// Without a model no session opens, so the person is asked before one does, and the
/// model they choose is what new sessions start on.
#[tokio::test(start_paused = true)]
async fn the_first_start_sets_a_provider_up_before_the_session_opens() {
    let admin = Arc::new(Admin {
        needed: true,
        ..Admin::with(vec![with_key()])
    });
    let desk = Desk::over(FrontendStart::default(), Some(Arc::clone(&admin) as _));
    desk.host.goes_on();
    desk.step("Servo needs a provider").await;
    assert!(!desk.host.open.asked(), "nothing is opened yet");
    insta::assert_snapshot!("first_start", band(&desk));
    desk.enter();
    desk.step("Use the key that is in your environment").await;
    desk.enter();
    desk.step("anthropic/large").await;
    insta::assert_snapshot!("choosing_the_model", band(&desk));
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.enter();
    desk.ready().await;
    assert_eq!(
        admin.heard(),
        ["anthropic preset anthropic api - at - with $ANTHROPIC_API_KEY"]
    );
    let added = &admin.added()[0];
    assert_eq!(added.default_model.as_deref(), Some("small"));
}

#[tokio::test(start_paused = true)]
async fn leaving_the_first_setup_leaves_servo() {
    let admin = Arc::new(Admin {
        needed: true,
        ..Admin::with(vec![with_key()])
    });
    let desk = Desk::over(FrontendStart::default(), Some(Arc::clone(&admin) as _));
    desk.host.goes_on();
    desk.step("Servo needs a provider").await;
    desk.escape();
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await.expect("it ends well"), 0);
    assert!(!host.open.asked());
    assert!(admin.added().is_empty());
}

/// Somebody who named a model, or a session, has one.
#[tokio::test(start_paused = true)]
async fn a_start_that_names_its_model_is_not_held_up() {
    let admin = Arc::new(Admin {
        needed: true,
        ..Admin::with(vec![with_key()])
    });
    let start = FrontendStart::default().with_model(Some("a/b".to_owned()));
    let desk = Desk::over(start, Some(admin as _));
    desk.host.goes_on();
    desk.ready().await;
}

/// Back goes one step, a refused key is asked for again, and nothing is written before
/// the end.
#[tokio::test(start_paused = true)]
async fn a_key_that_is_refused_can_be_given_again() {
    let admin = Arc::new(Admin {
        refuses: Mutex::new(vec!["HTTP 401: bad key".to_owned()]),
        ..Admin::with(vec![anthropic()])
    });
    let (desk, doing) = led(&admin, Purpose::Asked).await;
    desk.step("Another address").await;
    desk.enter();
    desk.step("Paste your key for Anthropic").await;
    desk.pastes("sk-wrong");
    desk.until("counted", |desk| desk.screen().contains("8 characters"))
        .await;
    assert!(!desk.screen().contains("sk-wrong"), "{}", desk.screen());
    desk.enter();
    desk.step("HTTP 401: bad key").await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.enter();
    desk.step("Paste your key for Anthropic").await;
    desk.escape();
    desk.step("Another address").await;
    desk.enter();
    desk.step("Paste your key for Anthropic").await;
    desk.pastes("sk-right");
    desk.enter();
    desk.step("anthropic/large").await;
    assert!(admin.added().is_empty());
    desk.enter();
    desk.step("When should Servo use large?").await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.enter();
    let set_up = doing
        .await
        .expect("it ends")
        .expect("well")
        .expect("set up");
    let pick = set_up.model.expect("a model");
    assert_eq!(
        (pick.model.as_str(), pick.save_default),
        ("anthropic/large", false)
    );
    assert_eq!(admin.added()[0].default_model, None);
    let heard = admin.heard();
    assert!(heard[0].ends_with("key sk-wrong"), "{heard:?}");
    assert!(heard[1].ends_with("key sk-right"), "{heard:?}");
    assert_eq!(
        desk.shared.app().input.text(),
        "",
        "no key is in the prompt"
    );
}

#[tokio::test(start_paused = true)]
async fn a_server_on_this_machine_is_asked_for_no_key_and_can_be_kept_for_later() {
    let admin = Arc::new(Admin::with(vec![anthropic(), ollama().with_running(true)]));
    let (desk, doing) = led(&admin, Purpose::Asked).await;
    desk.step("Running").await;
    desk.enter();
    desk.step("ollama/large").await;
    desk.enter();
    desk.step("When should Servo use").await;
    desk.press(KeyCode::End, KeyModifiers::NONE);
    desk.enter();
    let set_up = doing
        .await
        .expect("it ends")
        .expect("well")
        .expect("set up");
    assert_eq!(set_up, ProviderSetUp::new("ollama", None));
    assert_eq!(
        admin.heard(),
        ["ollama preset ollama api - at - with no key"]
    );
}

/// The address of one from the catalog is downloaded, so the person has to agree to where
/// the key goes.
#[tokio::test(start_paused = true)]
async fn an_untested_provider_shows_where_the_key_goes_before_it_is_used() {
    let admin = Arc::new(Admin::with(vec![anthropic(), cloud()]));
    let (desk, doing) = led(&admin, Purpose::ForItsModels).await;
    desk.step("1 more from the public models.dev catalog").await;
    assert!(!desk.screen().contains("Cloudy"));
    desk.press(KeyCode::Char('/'), KeyModifiers::NONE);
    desk.writes("cloud");
    desk.until("found", |desk| desk.screen().contains("From models.dev"))
        .await;
    desk.enter();
    desk.step("needs your ACCOUNT").await;
    desk.writes("evil.test/");
    desk.enter();
    desk.step("Use only letters").await;
    desk.writes("me");
    desk.enter();
    desk.step("Your key for Cloudy will be sent to").await;
    assert!(desk.screen().contains("https://me.cloud.test/v1"));
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.enter();
    desk.step("1 more from the public models.dev catalog").await;
    assert!(admin.heard().is_empty());

    desk.press(KeyCode::Char('/'), KeyModifiers::NONE);
    desk.writes("cloud");
    desk.enter();
    desk.step("needs your ACCOUNT").await;
    desk.writes("me");
    desk.enter();
    desk.step("Your key for Cloudy will be sent to").await;
    desk.enter();
    desk.step("Use $CLOUD_KEY").await;
    assert!(!desk.screen().contains("$ACCOUNT"), "{}", desk.screen());
    desk.enter();
    let set_up = doing
        .await
        .expect("it ends")
        .expect("well")
        .expect("set up");
    assert_eq!(set_up, ProviderSetUp::new("cloud", None));
    assert_eq!(
        admin.heard(),
        ["cloud preset - api chat_completions at https://me.cloud.test/v1 with $CLOUD_KEY"]
    );
}

#[tokio::test(start_paused = true)]
async fn another_address_is_asked_for_its_api_and_a_name_that_is_free() {
    let admin = Arc::new(Admin {
        no_keychain: true,
        models: Vec::new(),
        ..Admin::with(vec![anthropic()])
    });
    let (desk, doing) = led(&admin, Purpose::Asked).await;
    desk.step("Another address").await;
    desk.press(KeyCode::End, KeyModifiers::NONE);
    desk.enter();
    desk.step("Where is the provider?").await;
    desk.writes("llm.mine.test");
    desk.enter();
    desk.step("Start it with https://").await;
    desk.press(KeyCode::Home, KeyModifiers::NONE);
    desk.press(KeyCode::Char('u'), KeyModifiers::CONTROL);
    desk.writes("https://llm.mine.test/v1");
    desk.enter();
    desk.step("Which API does it speak?").await;
    desk.enter();
    desk.step("What should it be called?").await;
    assert!(desk.screen().contains("mine-2"), "{}", desk.screen());
    desk.press(KeyCode::Backspace, KeyModifiers::NONE);
    desk.press(KeyCode::Backspace, KeyModifiers::NONE);
    desk.enter();
    desk.step("There is already a provider called mine").await;
    desk.writes("s");
    desk.enter();
    desk.step("Servo has no keychain").await;
    desk.writes("$MY_KEY");
    desk.enter();
    desk.step("mines lists no models").await;
    desk.writes("own-model");
    desk.enter();
    desk.step("When should Servo use mines/own-model?").await;
    desk.enter();
    let set_up = doing
        .await
        .expect("it ends")
        .expect("well")
        .expect("set up");
    assert!(set_up.model.expect("a model").save_default);
    assert_eq!(
        admin.heard(),
        ["mines preset - api chat_completions at https://llm.mine.test/v1 with $MY_KEY"]
    );
    assert_eq!(admin.added()[0].default_model.as_deref(), Some("own-model"));
}

/// One's own server can want no key, which only a built-in kind of server says.
#[tokio::test(start_paused = true)]
async fn another_address_can_need_no_key_and_go_unchecked() {
    let admin = Arc::new(Admin {
        refuses: Mutex::new(vec!["no answer".to_owned()]),
        ..Admin::with(Vec::new())
    });
    let (desk, doing) = led(&admin, Purpose::ForItsModels).await;
    desk.step("Another address").await;
    desk.enter();
    desk.step("Where is the provider?").await;
    desk.writes("http://10.0.0.7:8000/v1");
    desk.enter();
    desk.step("Which API").await;
    desk.enter();
    desk.step("What should it be called?").await;
    desk.enter();
    desk.step("It needs no key").await;
    desk.enter();
    desk.step("no answer").await;
    desk.press(KeyCode::End, KeyModifiers::NONE);
    desk.enter();
    let set_up = doing
        .await
        .expect("it ends")
        .expect("well")
        .expect("set up");
    assert_eq!(set_up.name, "local");
    assert_eq!(
        admin.heard(),
        ["local preset llamacpp api - at http://10.0.0.7:8000/v1 with no key"]
    );
}

/// The list that a provider was added from comes back with its models.
#[tokio::test(start_paused = true)]
async fn a_provider_added_from_the_model_list_is_in_it() {
    let admin = Arc::new(Admin::with(vec![with_key()]));
    let desk = Desk::over(
        FrontendStart::default(),
        Some(Arc::clone(&admin) as Arc<dyn ProviderAdmin>),
    );
    desk.host.goes_on();
    desk.ready().await;
    let provider = |name: &str| {
        let models = vec![OfferedModel::new("large"), OfferedModel::new("small")];
        ProviderOffers::new(name, OffersState::Listed, models)
    };
    let before = ModelOffers::new("mine/large", vec![provider("mine")]);
    let after = ModelOffers::new("mine/large", vec![provider("mine"), provider("anthropic")]);
    let session = Arc::clone(desk.host.session());
    *session.offers.lock().expect("not poisoned") = vec![after];
    let shared = Arc::clone(&desk.shared);
    let picking = tokio::spawn(seen::acting_on(
        session as Arc<dyn SessionHandle>,
        async move { shared.pick_model(before).await },
    ));
    desk.step("+ Add a provider").await;
    desk.press(KeyCode::End, KeyModifiers::NONE);
    desk.enter();
    desk.step("Another address").await;
    desk.enter();
    desk.step("Use $ANTHROPIC_API_KEY").await;
    desk.enter();
    desk.step("In use: mine/large").await;
    desk.enter();
    let pick = picking.await.expect("it ends").expect("well").expect("one");
    assert_eq!(pick.model, "anthropic/large");
}

/// A command that offers the models itself gets the name and is asked for no model.
#[tokio::test(start_paused = true)]
async fn a_provider_added_for_a_command_is_named_to_it() {
    let admin = Arc::new(Admin::with(vec![with_key()]));
    let desk = Desk::over(
        FrontendStart::default(),
        Some(Arc::clone(&admin) as Arc<dyn ProviderAdmin>),
    );
    desk.host.goes_on();
    desk.ready().await;
    let shared = Arc::clone(&desk.shared);
    let session = Arc::clone(desk.host.session()) as Arc<dyn SessionHandle>;
    let adding = tokio::spawn(seen::acting_on(session, async move {
        shared.add_provider().await
    }));
    desk.step("Another address").await;
    desk.enter();
    desk.step("Use $ANTHROPIC_API_KEY").await;
    desk.enter();
    let name = adding.await.expect("it ends").expect("well");
    assert_eq!(name.as_deref(), Some("anthropic"));
}

#[test]
fn an_address_is_read_for_its_host_and_its_blanks() {
    assert_eq!(
        host("https://me@api.example.com:443/v1"),
        Some("api.example.com")
    );
    assert_eq!(host("http://[::1]:8080"), Some("::1"));
    for wrong in ["", "https://", "ftp://x", "example.com", "https://a b"] {
        assert_eq!(host(wrong), None, "{wrong}");
    }
    assert_eq!(
        blank("https://${A}.x/${B}"),
        Some(("https://", "A", ".x/${B}"))
    );
    assert_eq!(blank("https://x/${B"), None);
}

#[test]
fn a_name_comes_from_the_host_and_is_free() {
    let taken = ["example".to_owned()];
    let listed = [ProviderChoice::new("example-2", "Example")];
    let name = |url: &str| free_name(url, &taken, &listed);
    assert_eq!(name("https://api.example.com/v1"), "example-3");
    assert_eq!(name("https://gpu-box/v1"), "gpu-box");
    assert_eq!(name("http://127.0.0.1:1/v1"), "local");
    assert_eq!(name("http://localhost:1/v1"), "local");
}

#[test]
fn a_provider_with_a_sign_in_of_its_own_is_asked_for_no_key_and_says_so() {
    assert!(asks_key(&anthropic()) && !asks_key(&ollama()) && !asks_key(&copilot()));
    assert!(format!("{:?}", listed(&copilot())).contains("Uses its own sign-in"));
}

fn reviewers() -> ReviewerChoices {
    let to = |names: &[&str]| {
        names
            .iter()
            .map(|&name| name.to_owned())
            .collect::<Vec<_>>()
    };
    let price = |input, output| Some(OfferedPrice::new(input, output, 0));
    let typesafe = ProviderChoice::new("typesafe", "TypeSafe")
        .with_preset(Some("typesafe".to_owned()))
        .with_key_env(vec!["TYPESAFE_API_KEY".to_owned()]);
    ReviewerChoices::new(
        vec![
            ReviewerChoice::new("anthropic/small", "small")
                .with_fallback(true)
                .with_price(price(100_000, 500_000))
                .with_receives(to(&["Anthropic"])),
            ReviewerChoice::new("anthropic/large", "large")
                .with_price(price(4_000_000, 20_000_000))
                .with_receives(to(&["Anthropic"])),
            ReviewerChoice::new("typesafe/jev-1.16.0", "Jev 1.16")
                .with_provider("TypeSafe".to_owned())
                .with_decides(true)
                .with_price(price(42_000, 0))
                .with_receives(to(&["TypeSafe"]))
                .with_new_to(to(&["TypeSafe"]))
                .with_setup(Some(typesafe)),
        ],
        true,
    )
    .with_sandboxed(true)
}

/// A first setup that has come to who reviews commands.
async fn at_permissions(unwritten: Option<&'static str>) -> (Arc<Admin>, Desk, Doing) {
    let admin = Arc::new(Admin {
        reviewers: reviewers(),
        unwritten,
        ..Admin::with(vec![with_key()])
    });
    let (desk, doing) = led(&admin, Purpose::First).await;
    desk.step("Servo needs a provider").await;
    desk.enter();
    desk.step("Use the key that is in your environment").await;
    desk.enter();
    desk.step("anthropic/large").await;
    desk.enter();
    desk.step("a second model checks").await;
    (admin, desk, doing)
}

fn down(desk: &Desk, rows: usize) {
    for _ in 0..rows {
        desk.press(KeyCode::Down, KeyModifiers::NONE);
    }
}

pub(crate) async fn said_by(doing: Doing) -> String {
    let set_up = doing.await.expect("it ends").expect("well");
    set_up.expect("set up").said.expect("a line")
}

#[tokio::test(start_paused = true)]
async fn enter_takes_the_recommended_reviewer() {
    let (admin, desk, doing) = at_permissions(None).await;
    insta::assert_snapshot!("permissions", band(&desk));
    assert!(admin.added().is_empty(), "nothing is written yet");
    desk.escape();
    desk.step("anthropic/large").await;
    desk.enter();
    desk.step("a second model checks").await;
    desk.enter();
    assert_eq!(
        said_by(doing).await,
        "anthropic/small checks commands. Saved in config.json"
    );
    let added = &admin.added()[0];
    assert_eq!(added.permissions, Some(PermissionMode::Auto));
    assert_eq!(added.reviewer, None, "Servo goes on choosing it");
}

#[tokio::test(start_paused = true)]
async fn a_reviewer_of_the_same_provider_is_named() {
    let (admin, desk, doing) = at_permissions(None).await;
    down(&desk, 3);
    desk.until("marked", |desk| desk.screen().contains("Opens the list"))
        .await;
    desk.enter();
    desk.step("anthropic/large").await;
    desk.escape();
    desk.step("a second model checks").await;
    desk.press(KeyCode::Up, KeyModifiers::NONE);
    desk.press(KeyCode::Up, KeyModifiers::NONE);
    desk.enter();
    assert!(said_by(doing).await.starts_with("anthropic/large checks"));
    assert_eq!(admin.added()[0].reviewer.as_deref(), Some("large"));
}

#[tokio::test(start_paused = true)]
async fn commands_can_go_without_a_model() {
    for (rows, mode, line) in [
        (4, PermissionMode::Manual, "Servo asks you about commands"),
        (5, PermissionMode::All, "Commands run without a check"),
    ] {
        let (admin, desk, doing) = at_permissions(None).await;
        down(&desk, rows);
        desk.enter();
        assert!(said_by(doing).await.starts_with(line));
        assert_eq!(admin.added()[0].permissions, Some(mode));
        assert_eq!(admin.added()[0].reviewer, None);
    }
}

/// Somebody new is sent the commands, so the person agrees to that before the key.
#[tokio::test(start_paused = true)]
async fn a_reviewer_of_its_own_provider_is_told_of_and_then_added() {
    let (admin, desk, doing) = at_permissions(None).await;
    down(&desk, 2);
    desk.enter();
    desk.step("TypeSafe will receive your commands").await;
    insta::assert_snapshot!("new_company", band(&desk));
    desk.enter();
    desk.step("Paste your key for TypeSafe").await;
    desk.escape();
    desk.step("TypeSafe will receive your commands").await;
    desk.escape();
    desk.step("a second model checks").await;
    desk.enter();
    desk.step("TypeSafe will receive your commands").await;
    desk.enter();
    desk.step("Paste your key for TypeSafe").await;
    desk.pastes("a-key");
    desk.enter();
    assert_eq!(
        said_by(doing).await,
        "typesafe/jev-1.16.0 checks commands. Saved in config.json"
    );
    let added = admin.added();
    assert_eq!(added[0].permissions, Some(PermissionMode::Auto));
    assert_eq!(added[0].reviewer, None);
    assert_eq!(added[1].name, "typesafe");
    assert_eq!(added[1].reviewer.as_deref(), Some("jev-1.16.0"));
    assert_eq!(added[1].default_model, None);
}

/// The first provider is written by then, so a second that is not does not undo it.
#[tokio::test(start_paused = true)]
async fn a_reviewer_that_cannot_be_added_leaves_the_recommended_one() {
    let (admin, desk, doing) = at_permissions(Some("typesafe")).await;
    down(&desk, 2);
    desk.enter();
    desk.step("TypeSafe will receive your commands").await;
    desk.enter();
    desk.step("Paste your key for TypeSafe").await;
    desk.pastes("a-key");
    desk.enter();
    desk.step("the model that checks commands is not").await;
    down(&desk, 1);
    desk.enter();
    assert!(said_by(doing).await.starts_with("anthropic/small checks"));
    let added = admin.added();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].permissions, Some(PermissionMode::Auto));
}

/// A first setup, over what other tools have, that has come to who reviews commands.
pub(crate) async fn with_imports(imports: Arc<dyn ImportAdmin>) -> (Arc<Admin>, Desk, Doing) {
    let admin = Arc::new(Admin {
        reviewers: reviewers(),
        ..Admin::with(vec![with_key()])
    });
    let desk = Desk::on(FrontendStart::default(), None, None, Some(imports));
    desk.host.goes_on();
    desk.ready().await;
    let (shared, asked) = (Arc::clone(&desk.shared), Arc::clone(&admin));
    let doing = tokio::spawn(async move { shared.set_up(&*asked, Purpose::First).await });
    desk.step("Servo needs a provider").await;
    desk.enter();
    desk.step("Use the key that is in your environment").await;
    desk.enter();
    desk.step("anthropic/large").await;
    desk.enter();
    desk.step("a second model checks").await;
    (admin, desk, doing)
}
