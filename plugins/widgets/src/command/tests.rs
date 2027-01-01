use super::*;
use crate::testing::{Owner, World, folder as write_folder, script};
use servo_agent_plugin_sdk::{Asked, QuestionHost};

const LINE: &str = r#"{"about":"The time","run":["sh","main.sh"],"line":"top"}"#;
const TICKS: &str = r#"  [ "$method" = tick ] && show '{"line":["ticks"]}'"#;

/// Asks through the session, which the tests answer.
struct Asks(Arc<crate::testing::Session>);

#[async_trait]
impl QuestionHost for Asks {
    async fn ask_question(&self, request: &QuestionRequest) -> Result<Asked> {
        let reply = self.0.ask_owner(request.clone()).await?;
        Ok(match reply {
            Some(reply @ QuestionReply::AnsweredChoices { .. }) => Asked::Answered(reply),
            _ => Asked::Declined,
        })
    }
}

fn put(world: &World, name: &str, does: &str) -> String {
    let at = world.scratch().join(name);
    write_folder(&at, LINE, "");
    fs::remove_file(at.join("main.py")).unwrap();
    fs::write(at.join("main.sh"), script(does)).unwrap();
    at.display().to_string()
}

async fn run_it(world: &World, argv: &[&str]) -> (i32, String) {
    let command = WidgetCommand(Arc::clone(&world.hub));
    let (out, err) = (world.temp.path().join("out"), world.temp.path().join("err"));
    let open = async |path| tokio::fs::File::create(path).await.unwrap();
    let io = CommandIo::new(open(&out).await, open(&err).await)
        .with_question_host(Arc::new(Asks(Arc::clone(&world.session))));
    let session = world.session.clone() as Arc<dyn SessionOps>;
    let argv = argv.iter().map(|word| (*word).to_owned()).collect();
    let invocation = Invocation::new(argv, world.project()).with_session(session);
    let code = command.invoke(invocation, io).await.unwrap();
    // A file that is dropped may still be writing.
    for _ in 0..200 {
        let said = [&out, &err]
            .map(|file| fs::read_to_string(file).unwrap())
            .concat();
        if !said.is_empty() {
            return (code, said);
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("it said nothing");
}

#[tokio::test]
async fn it_is_there_only_once_the_owner_used_the_word() {
    let world = World::new();
    let command = WidgetCommand(Arc::clone(&world.hub));
    assert!(!command.available());
    world.hub.offered.store(true, Ordering::SeqCst);
    assert!(command.available());
    assert!(command.requires_owner() && command.honors_read_only());
    assert!(command.spec().unlisted);
    assert_eq!(command.effect(&[]).await, CommandEffect::Session);
    let (code, said) = run_it(&world, &["guide"]).await;
    assert_eq!((code, said.as_str()), (0, GUIDE));
    for argv in [&[][..], &["check"], &["add", "--help"], &["remove", "x"]] {
        let (code, said) = run_it(&world, argv).await;
        assert_eq!(code, 2);
        assert!(said.contains("usage: widget guide"), "{said}");
    }
}

/// The program in the guide has to run as it is.
#[test]
fn the_example_of_the_guide_is_a_program() {
    let example = GUIDE.split_once("\"every\": 1:\n\n").unwrap().1;
    let mut python = std::process::Command::new("python3");
    let Ok(done) = python
        .args([
            "-I",
            "-c",
            "import ast,sys; ast.parse(sys.argv[1])",
            example,
        ])
        .status()
    else {
        return;
    };
    assert!(done.success());
}

#[tokio::test]
async fn a_widget_is_tried_and_turned_on_after_a_yes() {
    let world = World::new();
    let at = put(&world, "clock", TICKS);
    let (code, said) = run_it(&world, &["check", &at]).await;
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("line (top): ticks"), "{said}");
    assert!(world.store().all().unwrap().is_empty());

    world.owner([Owner::Chooses("Turn it on")]);
    let (code, said) = run_it(&world, &["add", &at]).await;
    assert_eq!((code, &*said), (0, "The user turned clock on.\n"));
    assert_eq!(world.store().on().unwrap()[0].kept.name, "clock");
    let noticed = world.noticed.lock().unwrap().clone();
    assert_eq!(noticed, ["clock is on. /widgets turns it off"]);

    let (code, said) = run_it(&world, &["add", &at]).await;
    assert_eq!(
        (code, &*said),
        (0, "clock is on already, with the same files.\n")
    );

    // Another version of it asks again, and what was on stays on after a no.
    put(
        &world,
        "clock",
        r#"  [ "$method" = tick ] && show '{"line":["more"]}'"#,
    );
    world.owner([Owner::Chooses("No")]);
    let (code, said) = run_it(&world, &["add", &at]).await;
    assert_eq!(code, 1);
    assert!(
        said.contains("the user said no, so clock was not turned on"),
        "{said}"
    );
    assert_eq!(world.store().on().unwrap().len(), 1);
    let questions = world.session.questions.lock().unwrap();
    assert_eq!(questions[1].question, "Turn on clock again?");
}

#[tokio::test]
async fn one_that_breaks_is_not_asked_about() {
    let world = World::new();
    let at = put(&world, "bad", "  exit 5");
    let (code, said) = run_it(&world, &["check", &at]).await;
    assert_eq!(code, 1, "{said}");
    let (code, said) = run_it(&world, &["add", &at]).await;
    assert_eq!(code, 1);
    assert!(said.contains("the user was not asked"), "{said}");
    assert!(world.session.questions.lock().unwrap().is_empty());
}

/// It reads files for the model, so it reads none that are closed to it.
#[tokio::test]
async fn what_is_closed_to_commands_stays_closed() {
    let world = World::new();
    let other = world.scratch().join("../../ses_2/tmp/theirs");
    write_folder(&other, LINE, "");
    for at in [other.display().to_string(), "/nowhere/at-all".to_owned()] {
        let (code, said) = run_it(&world, &["check", &at]).await;
        assert_eq!(code, 2);
        assert!(
            said.contains("closed to this session") || said.contains("could not be read"),
            "{said}"
        );
    }
    let secret = world.project().join("tool");
    write_folder(&secret, LINE, "");
    world
        .session
        .denied
        .lock()
        .unwrap()
        .push(secret.join("main.py"));
    let (code, said) = run_it(&world, &["check", "tool"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("closed to this session"), "{said}");
}

#[test]
fn what_is_open_depends_on_what_is_closed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let own = root.join("sessions/a/tmp");
    fs::create_dir_all(&own).unwrap();
    let denied = [root.join("sessions")];
    let open = |real: &Path| is_open(real, &own, Some(&denied), None);
    assert!(open(&own.join("w")));
    assert!(!open(&root.join("sessions/b/tmp/w")));
    assert!(open(&root.join("w")));
    assert!(!open(&root));
    // Nobody can say what is closed, so only what is surely the session's own is open.
    assert!(is_open(&own.join("w"), &own, None, None));
    assert!(is_open(
        &root.join("p/w"),
        &own,
        None,
        Some(&root.join("p"))
    ));
    assert!(!is_open(&root.join("w"), &own, None, Some(&root.join("p"))));
}

#[tokio::test]
async fn an_agent_can_add_nothing() {
    let world = World::at(1);
    let at = put(&world, "clock", TICKS);
    let (code, said) = run_it(&world, &["add", &at]).await;
    assert_eq!(code, 2);
    assert!(said.contains("an agent cannot"), "{said}");
}
