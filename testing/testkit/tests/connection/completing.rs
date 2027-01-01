//! What a person types, completed by the host: only it has the workspace and the plugins.

use servo_agent_plugin_sdk::protocol::connection::Complete;
use servo_agent_plugin_sdk::{CommandActivity, Completion, Completions};
use tokio::sync::Notify;

use super::remote::joined;
use super::remote_commands::Person;
use super::*;

/// `/pick`, or `/p`, which does what the test types after it.
#[derive(Default)]
struct Pick {
    asked: Arc<Notify>,
    dropped: Arc<Notify>,
}

/// Tells `0` once it goes.
struct Tells(Arc<Notify>);

impl Drop for Tells {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

#[async_trait]
impl SlashCommand for Pick {
    fn name(&self) -> &str {
        "pick"
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["p"]
    }

    fn summary(&self) -> &str {
        "Picks"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn completions(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        match args {
            "wait" => {
                let _held = Tells(Arc::clone(&self.dropped));
                self.asked.notify_one();
                std::future::pending().await
            }
            "panic" => panic!("it broke"),
            "many" => {
                let rows = (0..500).map(|n| Completion::new(n.to_string(), "one of many"));
                rows.collect()
            }
            "me" => {
                services.print("for nobody");
                services.quit();
                let asked = services.ask("well?").await.unwrap_or_default();
                let picked = services.pick("which?", Vec::new()).await;
                let moved = services
                    .switch_to(SwitchTo::New(NewSession::default()))
                    .await;
                let said = format!("{asked:?} {picked:?} {}", moved.is_err());
                vec![Completion::new(said, "")]
            }
            typed => {
                let docs = services.slash_docs();
                let host = format!("{} knows {}", session.id(), docs[0].name);
                vec![Completion::new(format!("{typed}!"), host).with_label("Yes")]
            }
        }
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

pub(super) fn picking() -> (Host, Arc<Notify>, Arc<Notify>) {
    let pick = Pick::default();
    let (asked, dropped) = (Arc::clone(&pick.asked), Arc::clone(&pick.dropped));
    let host = Host::with(Contributed {
        commands: vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(pick)))],
        ..Contributed::default()
    });
    (host, asked, dropped)
}

fn values(found: &Completions) -> Vec<&str> {
    found.rows.iter().map(|row| row.value.as_str()).collect()
}

/// Ask until the workspace has been read.
async fn files(client: &Client, typed: &str) -> Vec<String> {
    soon("the workspace is read", async {
        loop {
            let found = client
                .call(Complete::file(typed))
                .await
                .expect("it is live");
            if !found.reading {
                return values(&found).into_iter().map(str::to_owned).collect();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

#[tokio::test]
async fn a_client_is_offered_the_files_of_the_host() {
    let host = Host::start();
    std::fs::create_dir(host.cwd.join("src")).expect("a directory");
    std::fs::write(host.cwd.join("src/main.rs"), "").expect("a file");
    let surface = host.join().await;
    let first = surface.client.call(Complete::file("src")).await;
    assert!(first.expect("it is live").reading, "nobody asked before");
    assert_eq!(files(&surface.client, "src").await, ["src/", "src/main.rs"]);
    let here = host.session.complete("src/m").await.expect("it is live");
    assert_eq!(values(&here), ["src/main.rs"], "the same in process");
    assert_eq!(
        files(&surface.client, "nothing").await,
        Vec::<String>::new()
    );
}

/// One reading serves them all.
#[tokio::test]
async fn two_clients_complete_at_once() {
    let host = Host::start();
    std::fs::write(host.cwd.join("a.txt"), "").expect("a file");
    std::fs::write(host.cwd.join("b.txt"), "").expect("a file");
    let (one, two) = (host.join().await, host.join().await);
    let (a, b) = tokio::join!(files(&one.client, "a"), files(&two.client, "b"));
    assert_eq!((a, b), (vec!["a.txt".to_owned()], vec!["b.txt".to_owned()]));
}

#[tokio::test]
async fn a_client_is_offered_what_the_command_of_the_host_offers() {
    let (host, ..) = picking();
    let surface = host.join().await;
    for name in ["pick", "p"] {
        let asked = Complete::arguments(name, "it");
        let found = surface.client.call(asked).await.expect("it is there");
        let detail = format!("{} knows pick", host.session.id());
        let row = Completion::new("it!", detail).with_label("Yes");
        assert_eq!(found, Completions::new(vec![row]));
    }
    let gone = surface.client.call(Complete::arguments("gone", "")).await;
    let gone = gone.expect_err("there is no such command");
    assert_eq!(gone.message(), "there is no /gone");
}

/// A command that is only asked what could come next has no surface to do anything to.
#[tokio::test]
async fn completing_shows_nothing_and_opens_nothing() {
    let (host, ..) = picking();
    let mut surface = host.join().await;
    let found = surface.client.call(Complete::arguments("pick", "me")).await;
    let found = found.expect("it answers");
    assert_eq!(values(&found), [r#""" Ok(None) true"#]);
    surface.open().await;
    surface.send("go on").await;
    host.model.say(0, "done").await;
    // A page, a question, or a printed line would come before these and not be an event.
    surface.turn().await;
}

/// A plugin that panics costs its list, and not the connection.
#[tokio::test]
async fn a_command_that_panics_offers_nothing() {
    let (host, ..) = picking();
    let surface = host.join().await;
    let broken = surface.client.call(Complete::arguments("pick", "panic"));
    assert_eq!(broken.await, Ok(Completions::default()));
    let next = surface.client.call(Complete::arguments("pick", "it")).await;
    assert_eq!(values(&next.expect("it goes on")), ["it!"]);
}

#[tokio::test]
async fn the_rows_of_an_answer_are_bounded() {
    let (host, ..) = picking();
    let surface = host.join().await;
    let many = surface.client.call(Complete::arguments("pick", "many"));
    assert_eq!(many.await.expect("it answers").rows.len(), 100);
}

/// Neither the calls of the same client nor those of another wait for a slow answer, and
/// nobody goes on with one whose client is gone.
#[tokio::test]
async fn a_slow_answer_holds_up_nothing_and_ends_with_its_client() {
    let (host, asked, dropped) = picking();
    let (slow, other) = (host.join().await, host.join().await);
    let client = slow.client.clone();
    let waits = tokio::spawn(async move {
        let asked = Complete::arguments("pick", "wait");
        client.call(asked).await
    });
    asked.notified().await;
    for client in [&slow.client, &other.client] {
        let next = client.call(Complete::arguments("pick", "it")).await;
        assert_eq!(values(&next.expect("it goes on")), ["it!"]);
    }
    waits.abort();
    let _ = waits.await;
    drop(slow);
    soon("the work ends", dropped.notified()).await;
    let next = other.client.call(Complete::arguments("pick", "it")).await;
    assert_eq!(values(&next.expect("it goes on")), ["it!"]);
}

/// A surface asks the command it has, which only stands in for the one in the host.
#[tokio::test]
async fn a_command_of_the_host_offers_a_surface_what_the_host_offers() {
    let (host, ..) = picking();
    let (session, left) = joined(&host).await;
    let commands = session.slash_commands();
    let [pick] = commands.as_slice() else {
        panic!("the host has one command");
    };
    let person = Person::default();
    let offered = async |typed: &str| {
        let session: Arc<dyn SessionHandle> = session.clone();
        soon(
            "it answers",
            pick.command().completions(typed, &person, session),
        )
        .await
    };
    let detail = format!("{} knows pick", host.session.id());
    let row = Completion::new("it!", detail).with_label("Yes");
    assert_eq!(offered("it").await, [row]);
    assert_eq!(offered("panic").await, []);
    left.abort();
    assert_eq!(offered("it").await, [], "the host is gone");
}

/// The number 7, which is an issue.
struct Issues;

#[async_trait]
impl servo_agent_plugin_sdk::NameSource for Issues {
    fn id(&self) -> &str {
        "issues"
    }

    fn sign(&self) -> servo_agent_plugin_sdk::NameSign {
        servo_agent_plugin_sdk::NameSign::Hash
    }

    fn holds(&self, _: &str, _: bool) -> bool {
        true
    }

    async fn complete(&self, typed: &str) -> Completions {
        match typed {
            "9" => Completions::default().with_problem(Some("timed out".to_owned())),
            _ => Completions::new(vec![Completion::new("7", "issue").with_label("#7: Crash")]),
        }
    }

    async fn resolve(&self, name: &str) -> Result<Option<servo_agent_plugin_sdk::Reference>> {
        if name != "7" {
            return Err(Error::Invalid("no such issue".to_owned()));
        }
        let issue = servo_agent_plugin_sdk::Reference::new("github-reference")
            .with_attribute("kind", "issue")
            .with_attribute("number", name);
        Ok(Some(issue.with_body(Some("It exits.".to_owned()))))
    }
}

/// A client in another process has the list of issues, what one says goes with the message,
/// and what could not be found is said to it.
#[tokio::test]
async fn a_client_names_the_issues_of_the_host() {
    let host = Host::with(Contributed {
        name_sources: vec![Arc::new(Issues)],
        ..Contributed::default()
    });
    let mut surface = host.join().await;
    surface.open().await;
    let ask = async |typed: &str| {
        let found = surface.client.call(Complete::reference(typed)).await;
        found.expect("it is live")
    };
    let found = ask("").await;
    assert_eq!((values(&found), found.absent), (vec!["7"], false));
    assert_eq!(found.rows[0].label.as_deref(), Some("#7: Crash"));
    assert_eq!(ask("9").await.problem.as_deref(), Some("timed out"));

    let sent = SendInput::new("fix #7 and #8").with_expand([4..6, 11..13].to_vec());
    surface.client.call(sent).await.expect("it is taken");
    host.model.say(0, "done").await;
    let read = "fix #7 and #8\n\n<github-reference kind=\"issue\" number=\"7\">\n\
                It exits.\n</github-reference>";
    let warned = "warned: #8 was sent as typed: no such issue";
    assert_eq!(super::names::said(&surface.turn().await), [read, warned]);
}

/// With no plugin that knows issues there is no list, which is not the same as an empty one.
#[tokio::test]
async fn a_client_hears_that_there_are_no_issues() {
    let host = Host::start();
    let surface = host.join().await;
    let found = surface.client.call(Complete::reference("")).await;
    assert!(found.expect("it is live").absent);
}
