use super::*;
use crate::Error;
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

#[test]
fn every_editing_mode_is_named_by_its_config_value() {
    assert_eq!(EditingMode::default(), EditingMode::Default);
    for mode in EditingMode::ALL {
        assert_eq!(EditingMode::parse(mode.as_str()), Some(mode));
        assert_eq!(mode.to_string(), mode.as_str());
    }
    for name in ["", "Vim", "vi", "emacs"] {
        assert_eq!(EditingMode::parse(name), None, "{name:?}");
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

    fn activity(&self) -> crate::CommandActivity {
        crate::CommandActivity::new("Testing")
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
    let sub = CommandDoc::new("list", "Lists the reviews");
    let doc = CommandDoc::new("review", "Reviews")
        .with_usage("[pr]")
        .with_kind(Some("Skill".to_owned()))
        .with_details("In full.")
        .with_aliases(vec!["rv".to_owned()])
        .with_subcommands(vec![sub.clone()]);
    assert_eq!(doc.spelled(), "/review [pr]");
    assert_eq!(doc.kind.as_deref(), Some("Skill"));
    assert_eq!(
        (doc.details.as_str(), doc.aliases.as_slice()),
        ("In full.", ["rv".to_owned()].as_slice())
    );
    assert_eq!(doc.summary, "Reviews");
    assert_eq!(doc.subcommands, [sub]);
    assert!(bare.subcommands.is_empty());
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

/// A registration is for the session unless it says it is for the surface, and saying
/// so changes nothing else about it.
#[test]
fn a_slash_command_is_for_the_session_unless_it_says_it_is_for_the_surface() {
    let plain = SlashCommandEntry::ordinary(Arc::new(Plain));
    assert!(!plain.is_for_surface());
    assert!(!plain.options().is_for_surface());
    let skill = SlashCommandOptions::new().yielding().with_kind("Skill");
    assert!(!skill.is_for_surface());

    let options = skill.for_surface();
    let surface = SlashCommandEntry::new(Arc::new(Plain), options.clone());
    assert!(surface.is_for_surface());
    assert_eq!(surface.options(), &options);
    assert!(surface.yields());
    assert_eq!(surface.kind(), Some("Skill"));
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

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("the test never asks for the manager")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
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
    surface.warn(&crate::Warning::new("the config is odd", "fix it"));
    assert_eq!(
        *surface.printed.lock().unwrap(),
        ["Warning: the config is odd"],
        "the default surface names only the text; its own style carries the hint"
    );
    surface.notice(crate::protocol::NoticeKind::Compaction, "compacted");
    assert_eq!(
        *surface.printed.lock().unwrap(),
        ["Warning: the config is odd", "compacted"]
    );
}

/// A command says that it did its work wherever it runs, and a surface that holds nothing
/// behind one shows nothing for it.
#[test]
fn a_surface_that_holds_no_lines_shows_nothing_for_a_command_that_is_done() {
    let surface = Bare::default();
    surface.done();
    assert!(surface.printed.lock().unwrap().is_empty());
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

/// A surface with nowhere to show a page says so, so a command can print what it
/// has instead of showing nothing.
#[tokio::test]
async fn a_surface_with_no_pages_refuses_to_show_one() {
    let error = Bare::default()
        .page(Page::text("Title", "body"))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, crate::Error::Invalid(message) if message.contains("cannot show a page")),
        "{error}"
    );
}

/// A text page holds the text as given, and a table keeps its headings and its
/// rows in the order they were handed over.
#[test]
fn a_page_is_built_from_its_title_and_what_it_holds() {
    let text = Page::text("System prompt", "line one\nline two");
    assert_eq!(text.title, "System prompt");
    assert_eq!(
        text.content,
        PageContent::Text("line one\nline two".to_owned())
    );

    let parts = Page::parts("System prompt", vec![crate::PagePart::Rule]);
    assert_eq!(parts.title, "System prompt");
    assert_eq!(
        parts.content,
        PageContent::Parts(vec![crate::PagePart::Rule])
    );

    let table = Page::table(
        "Messages",
        ["Id", "Role"],
        vec![PageRow::new(["msg_1", "user"]), PageRow::new(["msg_2"])],
    );
    let PageContent::Table { columns, rows } = table.content else {
        panic!("a table page holds a table");
    };
    assert_eq!(columns, ["Id", "Role"]);
    assert_eq!(rows[0].cells, ["msg_1", "user"]);
    assert_eq!(
        rows[1].cells,
        ["msg_2"],
        "a short row is kept as it was given"
    );
}

/// A row has nothing to open until it is given something.
#[test]
fn a_page_row_opens_only_when_it_has_a_detail() {
    let bare = PageRow::new(["a"]);
    assert_eq!(bare.detail, None);
    let rich = PageRow::new(["a"]).with_detail("the whole record");
    assert_eq!(
        rich.detail.as_ref().map(|detail| detail.text()),
        Some(Cow::Borrowed("the whole record"))
    );
    assert_eq!(rich.cells, bare.cells, "a detail leaves the cells alone");
}

/// A lazy detail runs when it is read, and cloning a row shares its provider
/// rather than building the detail again.
#[test]
fn a_lazy_detail_is_built_only_when_read() {
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&reads);
    let row = PageRow::new(["a"]).with_detail_lazy(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        "built on open".to_owned()
    });
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    let cloned = row.clone();
    assert_eq!(cloned, row, "a clone shares the same provider");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    let detail = row.detail.as_ref().expect("a detail");
    assert_eq!(detail.text(), "built on open");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn a_command_can_answer_to_aliases_it_owns() {
    struct Remote(Vec<String>);
    #[async_trait]
    impl SlashCommand for Remote {
        fn name(&self) -> &str {
            "remote"
        }

        fn aliases(&self) -> Vec<&str> {
            self.0.iter().map(String::as_str).collect()
        }

        fn summary(&self) -> &str {
            "lives elsewhere"
        }

        fn activity(&self) -> crate::CommandActivity {
            crate::CommandActivity::new("Testing")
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

    let command = Remote(vec![format!("r{}", 1), "rem".to_owned()]);
    assert_eq!(command.aliases(), ["r1", "rem"]);
    assert!(Remote(Vec::new()).aliases().is_empty());
    assert!(
        Plain.aliases().is_empty(),
        "a command has none unless it says"
    );
}

#[test]
fn a_switch_request_and_its_answer_cross_a_wire() {
    for (to, written) in [
        (
            SwitchTo::Stored(StoredSession::new("01J")),
            serde_json::json!({"type": "stored", "id": "01J"}),
        ),
        (
            SwitchTo::New(NewSession::default()),
            serde_json::json!({"type": "new", "worktree": "auto"}),
        ),
        (
            SwitchTo::New(
                NewSession::default()
                    .with_cwd("/work")
                    .with_worktree(Some("feature".to_owned())),
            ),
            serde_json::json!({"type": "new", "cwd": "/work", "worktree": {"new": "feature"}}),
        ),
        (
            SwitchTo::New(NewSession::default().without_worktree()),
            serde_json::json!({"type": "new", "worktree": "off"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(&to).unwrap(), written);
        assert_eq!(serde_json::from_value::<SwitchTo>(written).unwrap(), to);
    }

    let switched = Switched::new("01J".into()).with_cwd(Some("/work".into()));
    let written = serde_json::to_value(&switched).unwrap();
    assert_eq!(written, serde_json::json!({"id": "01J", "cwd": "/work"}));
    assert_eq!(
        serde_json::from_value::<Switched>(written).unwrap(),
        switched
    );
}

/// A row shows its value until it is given something else to show.
#[test]
fn a_completion_shows_its_value_unless_it_is_given_a_label() {
    let plain = Completion::new("jobs logs", "Read a log");
    assert_eq!(
        (&*plain.value, plain.label.as_deref(), &*plain.detail),
        ("jobs logs", None, "Read a log")
    );
    assert_eq!(plain.with_label("Logs").label.as_deref(), Some("Logs"));
}

#[test]
fn an_activity_names_what_the_line_is_about() {
    let activity = CommandActivity::new("Opening jobs")
        .with_argument("Opening {}")
        .with_form("kill", "Stopping {}");
    for (args, said) in [
        ("", "Opening jobs"),
        ("  --all ", "Opening jobs"),
        ("kill", "Stopping"),
        ("kill dev server --now", "Stopping dev server"),
        ("rate limiter\nand more", "Opening rate limiter"),
    ] {
        assert_eq!(activity.of(args), said, "{args}");
    }
    assert_eq!(CommandActivity::new("Copying").of("2"), "Copying");
}

#[test]
fn an_activity_is_words_for_a_person() {
    assert!(CommandActivity::new("Opening jobs").is_proper());
    for text in [
        "",
        "opening jobs",
        "Opening jobs.",
        "Running /jobs",
        "Opening\njobs",
    ] {
        assert!(!CommandActivity::new(text).is_proper(), "{text}");
        assert!(
            !CommandActivity::new("Opening")
                .with_form("ls", text)
                .is_proper()
        );
        assert!(
            !CommandActivity::new("Opening")
                .with_argument(text)
                .is_proper()
        );
    }
}
