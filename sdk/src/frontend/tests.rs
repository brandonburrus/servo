use super::*;
use async_trait::async_trait;

#[test]
fn a_line_sent_while_a_turn_runs_steers_unless_told_otherwise() {
    assert_eq!(SubmitWhileRunning::default(), SubmitWhileRunning::Steer);
}

#[test]
fn every_submit_mode_is_named_by_its_config_value() {
    for mode in SubmitWhileRunning::ALL {
        assert_eq!(SubmitWhileRunning::parse(mode.as_str()), Some(mode));
        assert_eq!(mode.to_string(), mode.as_str());
    }
}

#[test]
fn a_name_that_is_not_a_submit_mode_parses_to_nothing() {
    for name in ["", "Steer", "queued", "interrupt"] {
        assert_eq!(SubmitWhileRunning::parse(name), None, "{name:?}");
    }
}

#[test]
fn the_alternate_submit_does_the_other_thing_and_twice_is_the_same() {
    assert_eq!(
        SubmitWhileRunning::Steer.inverse(),
        SubmitWhileRunning::Queue
    );
    assert_eq!(
        SubmitWhileRunning::Queue.inverse(),
        SubmitWhileRunning::Steer
    );
    for mode in SubmitWhileRunning::ALL {
        assert_eq!(mode.inverse().inverse(), mode);
    }
}

struct Plain;

#[async_trait]
impl SlashCommand for Plain {
    fn name(&self) -> &str {
        "plain"
    }

    fn summary(&self) -> &str {
        "does nothing"
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

/// A doc is built from its name and summary, and each `with_*` sets its own field
/// and leaves the rest.
#[test]
fn a_command_doc_is_built_up_from_a_name_and_a_summary() {
    let bare = CommandDoc::new("review", "Reviews");
    assert_eq!(bare.spelled(), "/review");
    assert_eq!(
        (bare.kind.as_deref(), bare.aliases.is_empty()),
        (None, true)
    );
    let doc = CommandDoc::new("review", "Reviews")
        .with_usage("[pr]")
        .with_kind(Some("Skill".to_owned()))
        .with_details("In full.")
        .with_aliases(vec!["rv".to_owned()]);
    assert_eq!(doc.spelled(), "/review [pr]");
    assert_eq!(doc.kind.as_deref(), Some("Skill"));
    assert_eq!(
        (doc.details.as_str(), doc.aliases.as_slice()),
        ("In full.", ["rv".to_owned()].as_slice())
    );
    assert_eq!(doc.summary, "Reviews");
}

/// A registration is an ordinary one unless it names a kind.
#[test]
fn a_slash_command_has_no_kind_unless_it_names_one() {
    let plain = SlashCommandEntry::ordinary(Arc::new(Plain));
    assert_eq!(plain.kind(), None);
    assert!(!plain.yields());
    let skill = SlashCommandEntry::new(
        Arc::new(Plain),
        SlashCommandOptions::default().yielding().with_kind("Skill"),
    );
    assert_eq!(skill.kind(), Some("Skill"));
    assert!(skill.yields());
}

/// A command runs to the end unless it says a person may cancel it.
#[test]
fn a_slash_command_cannot_be_cancelled_unless_it_says_so() {
    assert!(!Plain.cancellable());
}

/// A command's line is part of what is on screen unless it says otherwise.
#[test]
fn a_slash_command_is_echoed_unless_it_says_otherwise() {
    assert!(Plain.echoed());
}

/// A surface that implements only what the trait requires, and remembers what
/// it was asked to print.
#[derive(Default)]
struct Bare {
    printed: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl FrontendServices for Bare {
    fn print(&self, markdown: &str) {
        self.printed.lock().unwrap().push(markdown.to_owned());
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn manager(&self) -> Arc<dyn SessionManager> {
        unreachable!("the test never asks for the manager")
    }

    async fn switch_to(&self, _: Arc<dyn SessionHandle>) -> Result<()> {
        Ok(())
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

/// A surface with no style for a warning still says it is one.
#[test]
fn a_surface_with_no_warning_style_prints_it_with_a_label() {
    let surface = Bare::default();
    surface.warn("the config is odd");
    assert_eq!(
        *surface.printed.lock().unwrap(),
        ["Warning: the config is odd"]
    );
}

/// A surface with no colours to change refuses a theme rather than saying it
/// applied one, and a surface with no list to move through still lets the
/// choice be made, without ever calling the preview.
#[tokio::test]
async fn a_surface_with_no_colours_refuses_a_theme_and_never_previews() {
    let surface = Bare::default();
    assert_eq!(
        surface.theme(),
        Theme::default(),
        "it has no theme of its own"
    );
    let error = surface.set_theme(Theme::dark()).unwrap_err();
    assert!(
        matches!(&error, crate::Error::Invalid(message) if message.contains("cannot change its theme")),
        "{error}"
    );
    let previewed = std::sync::atomic::AtomicUsize::new(0);
    let chosen = surface
        .pick_previewing("Theme", vec![PickItem::new("dark")], 0, &|_| {
            previewed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
        .await
        .unwrap();
    assert_eq!(chosen, None, "the plain pick answered");
    assert_eq!(previewed.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn a_frontend_starts_on_the_dark_theme_unless_told_otherwise() {
    assert_eq!(FrontendStart::default().theme.name(), "dark");
}

/// A surface with nowhere to float an answer waits for it and prints it under
/// its title.
#[tokio::test]
async fn a_surface_with_no_box_prints_the_aside_under_its_title() {
    let surface = Bare::default();
    surface
        .aside(
            "btw",
            Box::pin(async { Ok("because it is lazy".to_owned()) }),
        )
        .await
        .expect("the answer arrives");
    assert_eq!(
        *surface.printed.lock().unwrap(),
        ["**btw**\n\nbecause it is lazy"]
    );
}

/// A reply that fails is the command's failure, and nothing is printed for it.
#[tokio::test]
async fn an_aside_that_fails_prints_nothing_and_reports_the_failure() {
    let surface = Bare::default();
    let error = surface
        .aside(
            "btw",
            Box::pin(async { Err(crate::Error::Other("no route".to_owned())) }),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no route"), "{error}");
    assert!(surface.printed.lock().unwrap().is_empty());
}

#[test]
fn a_surface_that_cannot_start_a_turn_refuses_to_submit() {
    let error = Bare::default().submit("hello".to_owned()).unwrap_err();
    assert!(
        matches!(&error, crate::Error::Invalid(message) if message.contains("cannot send a turn")),
        "{error}"
    );
}
