//! The Rust examples of the guide "Programmatic Agents", word for word, on the real `servo` with a
//! model that is scripted. The last test holds the guide to what is here.

#![cfg(unix)]
#![allow(
    clippy::items_after_statements,
    clippy::print_stdout,
    clippy::unused_async,
    dead_code,
    reason = "the examples are written for a reader"
)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_e2e::common::agents::{runs, says};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;
use servo_agent_sdk as sdk;

/// What the examples bring in, line by line as they have it.
#[rustfmt::skip]
mod as_the_guide_has_them {
    #![allow(unused_imports, reason = "what counts is that each line compiles")]
    mod a { use servo_agent_sdk::Agent; }
    mod b { use servo_agent_sdk::Tool; }
    mod c { use servo_agent_sdk::{Agent, Call, Tool}; }
    mod d { use servo_agent_sdk::{Decision, Tool}; }
    mod e { use servo_agent_sdk::Shell; }
    mod f { use servo_agent_sdk::{Memory, Web}; }
    mod i { use servo_agent_sdk::{Before, Hooks}; }
    mod g { use servo_agent_sdk::Event; }
    mod h { use servo_agent_sdk::Limits; }
}
use sdk::{
    Before, Call, Decision, Event, Hooks, Limits, Mcp, Memory, PermissionMode, Shell, Tool, Web,
};

type Done = Result<(), Box<dyn std::error::Error>>;

thread_local! {
    /// Where the model of the test on this thread listens.
    static MODEL: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Stands in for the type of this name, so that an example with a real model reaches the
/// scripted one. The shell is not sandboxed, so the test runs on any system.
struct Agent(sdk::Agent);

impl Agent {
    fn new(name: &str) -> Self {
        Self(
            sdk::Agent::new(name)
                .servo(harness::binary("servo"))
                .api_key("key-of-the-shop")
                .setting("providers.mock.base_url", MODEL.with_borrow(Clone::clone))
                .shell(Shell::scratch().unsandboxed()),
        )
    }

    fn model(self, model: &str) -> sdk::Agent {
        assert_eq!(model, "openai/gpt-6.2-sol");
        self.0.model("mock/scenario")
    }

    /// One below another has no model of its own in the guide, and nothing else of this stand-in.
    fn about(self, text: &str) -> sdk::Agent {
        self.0.about(text)
    }
}

/// A model that gives `replies`. The relative paths of the examples are in a folder of the
/// tests from here on.
fn model(replies: Vec<Reply>) -> Mock {
    static FOLDER: OnceLock<tempfile::TempDir> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = tempfile::tempdir().expect("a folder");
        std::env::set_current_dir(folder.path()).expect("it is there");
        folder
    });
    let mock = Mock::start(replies);
    MODEL.set(mock.base_url());
    mock
}

fn shop() -> sdk::Agent {
    Agent::new("support").model("openai/gpt-6.2-sol")
}

/// What the model read last, at request `at`.
fn read_at(mock: &Mock, at: usize) -> String {
    let request = &mock.requests()[at];
    let messages = request["messages"].as_array().expect("messages");
    messages.last().expect("one").to_string()
}

#[test]
fn ask_a_question() {
    #[tokio::main]
    async fn main() -> Result<(), Box<dyn std::error::Error>> {
        let agent = Agent::new("support")
            .model("openai/gpt-6.2-sol")
            .instructions("You help the customers of a bike shop. Be brief.");
        let result = agent.run("How often should I oil my chain?").await?;
        println!("{}", result.output);
        Ok(())
    }
    let mock = model(vec![says("Every 200 km.")]);
    main().expect("it works");
    assert!(read_at(&mock, 0).contains("oil my chain"));
}

#[tokio::test]
async fn a_conversation_that_goes_on() -> Done {
    let mock = model(vec![says("28 x 1.75"), says("Studded ones.")]);
    let agent = shop();

    let session = agent.session().await?;
    session.run("Which tires fit a 28 inch wheel?").await?;
    let result = session.run("And for winter?").await?;

    assert_eq!(result.output, "Studded ones.");
    assert!(mock.requests()[1].to_string().contains("28 inch"));
    Ok(())
}

#[tokio::test]
async fn give_it_something_to_do() -> Done {
    let mock = model(vec![
        runs("opening-hours --day monday"),
        runs("for day in saturday sunday; do opening-hours --day $day; done | grep -v closed"),
        runs("opening-hours --help"),
        says("Until 6 pm."),
    ]);
    let agent = shop();

    #[derive(Deserialize, JsonSchema)]
    struct OpeningHours {
        /// The day, such as `monday`.
        day: String,
    }

    let hours = Tool::new(
        "opening-hours",
        "Say when the shop is open on a day.",
        |args: OpeningHours| async move {
            match args.day.as_str() {
                "sunday" => Err("the shop is closed on sundays"),
                _ => Ok("9 am to 6 pm"),
            }
        },
    );
    let agent = agent.tool(hours);

    agent.run("When are you open?").await?;
    assert!(read_at(&mock, 1).contains("9 am to 6 pm"));
    let filtered = read_at(&mock, 2);
    assert_eq!(filtered.matches("9 am to 6 pm").count(), 1, "{filtered}");
    let help = read_at(&mock, 3);
    assert!(help.contains("The day, such as `monday`."), "{help}");
    Ok(())
}

#[tokio::test]
async fn take_the_user_from_the_session() -> Done {
    mod orders {
        pub(super) async fn find(id: &str, customer: u32) -> Option<&'static str> {
            (id == "A-1001" && customer == 7).then_some("it is on its way")
        }
    }
    struct SignedIn {
        id: u32,
    }
    let mock = model(vec![
        runs("find-order --id A-1001"),
        says("On its way."),
        runs("find-order --id A-1001"),
        says("There is none."),
    ]);
    for (id, reads) in [(7, "it is on its way"), (8, "has no such order")] {
        let signed_in = SignedIn { id };

        /// Who is signed in.
        struct Customer {
            id: u32,
        }

        #[derive(Deserialize, JsonSchema)]
        struct FindOrder {
            /// The number of the order, such as `A-1001`.
            id: String,
        }

        let agent = Agent::new("support")
            .model("openai/gpt-6.2-sol")
            .instructions("You help the customers of a bike shop with their orders.")
            .tool(Tool::new(
                "find-order",
                "Find one order of the customer.",
                |args: FindOrder, call: Call| async move {
                    let customer = call.context::<Customer>().ok_or("nobody is signed in")?;
                    orders::find(&args.id, customer.id)
                        .await
                        .ok_or("this customer has no such order")
                },
            ));

        let session = agent
            .session()
            .context(Customer { id: signed_in.id })
            .await?;
        let result = session.run("Where is order A-1001?").await?;

        assert!(!result.output.is_empty());
        let read = read_at(&mock, mock.requests().len() - 1);
        assert!(read.contains(reads), "{read}");
    }
    Ok(())
}

#[tokio::test]
async fn ask_before_a_call() -> Done {
    #[derive(Deserialize, JsonSchema)]
    struct CancelOrder {
        id: String,
    }
    async fn cancel(args: CancelOrder) -> Result<String, String> {
        Ok(format!("{} is canceled", args.id))
    }
    async fn confirm(line: &str) -> bool {
        line.contains("A-1001")
    }
    let mock = model(vec![
        runs("cancel-order --id A-1001"),
        runs("cancel-order --id A-1002"),
        says("Done."),
    ]);
    let agent = shop();

    let agent = agent
        .tool(Tool::new("cancel-order", "Cancel an order.", cancel).ask())
        .on_permission(|asked| async move {
            if confirm(&asked.line).await {
                Decision::Allow
            } else {
                Decision::deny("the customer said no")
            }
        });

    agent.run("Cancel both.").await?;
    assert!(read_at(&mock, 1).contains("A-1001 is canceled"));
    let denied = read_at(&mock, 2);
    assert!(denied.contains("the customer said no"), "{denied}");
    Ok(())
}

#[tokio::test]
async fn run_it_in_a_container() -> Done {
    let mock = model(vec![runs("echo from the shell"), says("Done.")]);
    let agent = shop();

    let agent = agent.shell(Shell::scratch().unsandboxed());

    agent.run("Say something.").await?;
    assert!(read_at(&mock, 1).contains("from the shell"));
    Ok(())
}

#[tokio::test]
async fn add_tools_of_servo() -> Done {
    let customer_id = "7";
    let mock = model(vec![
        runs("memory --help; fetch --help; fetch https://example.org"),
        says("Done."),
        says("Again."),
    ]);
    let agent = shop();

    let agent = agent
        .home("./agent-data")
        .tool(Web::new().allow_hosts(["docs.example.com"]));

    // For each customer who writes:
    let for_customer = agent.clone().tool(Memory::for_user(customer_id));

    let session = for_customer.session().await?;
    session.run("What can you do?").await?;
    let read = read_at(&mock, 1);
    for part in ["memory save", "Markdown", "example.org"] {
        assert!(read.contains(part), "{part}: {read}");
    }
    assert!(Path::new("agent-data/sessions").is_dir());

    // As the text below it says.
    let id = session.id().clone();
    session.close().await?;
    let session = for_customer.resume(&id).await?;
    assert_eq!(session.run("And now?").await?.output, "Again.");
    assert!(read_at(&mock, 2).contains("And now?"));
    Ok(())
}

#[tokio::test]
async fn hand_tasks_to_another_agent() -> Done {
    let mock = model(vec![runs("agent start --help"), says("Done.")]);
    let agent = shop();

    let researcher = Agent::new("researcher")
        .about("Finds facts in the documentation.")
        .instructions("Answer from the documentation only, and name the page.")
        .tool(Web::new().allow_hosts(["docs.example.com"]));
    let agent = agent.agent(researcher);

    agent.run("What can you do?").await?;
    let first = mock.requests()[0].to_string();
    assert!(
        first.contains("Finds facts in the documentation."),
        "{first}"
    );
    assert!(!first.contains("- fetch"), "{first}");
    let read = read_at(&mock, 1);
    assert!(read.contains("agent start"), "{read}");
    Ok(())
}

#[tokio::test]
async fn see_and_change_what_it_does() -> Done {
    let mock = model(vec![runs("echo card-number 4000"), says("Done.")]);
    let agent = shop();

    let agent = agent.hooks(
        Hooks::new()
            .tool_before(|at| async move {
                println!("{}: {}", at.about, at.line);
                Before::Continue
            })
            .tool_after(|at| async move {
                let has_card = at.text.contains("card-number");
                has_card.then(|| "This text had a card number in it.".to_owned())
            })
            .run_end(|at| async move {
                println!("{} requests", at.usage.requests);
            }),
    );

    agent.run("Show the card.").await?;
    let read = read_at(&mock, 1);
    assert!(read.contains("had a card number in it"), "{read}");
    Ok(())
}

#[tokio::test]
async fn get_an_answer_your_code_can_use() -> Done {
    let _mock = model(vec![says(
        r#"{"urgent": true, "summary": "The brakes fail."}"#,
    )]);
    let supported = serde_json::json!(["response_format"]);
    let agent = shop().setting("providers.mock.capabilities.request_params", supported);
    let session = agent.session().await?;

    #[derive(Deserialize, JsonSchema)]
    struct Triage {
        urgent: bool,
        /// One sentence.
        summary: String,
    }

    let result = session.run_as::<Triage>("Triage this message: ...").await?;
    if result.output.urgent {
        println!("Call them: {}", result.output.summary);
    }

    assert_eq!(result.output.summary, "The brakes fail.");
    assert_eq!(result.usage.requests, 1);
    Ok(())
}

#[tokio::test]
async fn show_progress() -> Done {
    let _mock = model(vec![says("It is on its way.")]);
    let session = shop().session().await?;

    let mut run = session.stream("Where is order A-1001?").await?;
    while let Some(event) = run.next().await {
        match event {
            Event::Text(more) => print!("{more}"),
            Event::Again => println!("\n(trying again)"),
            _ => {}
        }
    }
    let result = run.result().await?;

    assert_eq!(result.output, "It is on its way.");
    Ok(())
}

#[tokio::test]
async fn limit_what_it_spends() -> Done {
    let _mock = model((0..30).map(|_| runs("true")).collect());
    let agent = shop();

    let agent = agent.limits(
        Limits::new()
            .requests(20)
            .cost_micros(50_000)
            .time(Duration::from_secs(120)),
    );

    let error = agent.run("Go on forever.").await.expect_err("a limit");
    let said = error.to_string();
    assert!(said.starts_with("the run was stopped: "), "{said}");
    Ok(())
}

/// What the text and the tables name beside the examples.
#[tokio::test]
async fn what_the_text_names_is_there() -> Done {
    let mock = model(vec![runs("orders cancel --id A-1001"), says("Done.")]);
    std::fs::create_dir_all("data")?;
    std::fs::create_dir_all("skills")?;
    #[derive(Deserialize, JsonSchema)]
    struct CancelOrder {
        id: String,
    }
    let orders = Tool::group("orders", "Look up and change orders.").subtool(
        "cancel",
        "Cancel one.",
        |args: CancelOrder| async move { Ok::<_, String>(format!("{} is canceled", args.id)) },
    );
    let agent = shop()
        .tool(orders)
        .shell(Shell::workspace("./data").unsandboxed())
        .permissions(PermissionMode::All)
        .tool(Memory::shared())
        .tool(sdk::Jobs::new())
        .tool(sdk::ContextFiles::new())
        .skills("./skills")
        .on_question(|_| async { sdk::Reply::declined() });
    agent.run("Cancel it.").await?;
    let read = read_at(&mock, 1);
    assert!(read.contains("A-1001 is canceled"), "{read}");

    let _ = Shell::workspace("./data").read_only();
    let _ = Shell::scratch().allow_hosts(["example.com"]);
    let _ = Mcp::http("shop", "https://example.com/mcp");
    let _ = Mcp::program("shop", "node", ["server.js"]);
    let _ = sdk::AgentLoop::new("support").api_key_env("NAME");
    Ok(())
}

/// `code` as it counts: the same however rustfmt breaks its lines.
fn plain(code: &str) -> String {
    let joined: String = code.split_whitespace().collect();
    joined.replace(",)", ")").replace(",}", "}")
}

#[test]
fn every_example_of_the_guide_is_one_of_these() {
    let guide = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/content/latest/reference/programmatic-agents.mdx");
    let guide = std::fs::read_to_string(guide).expect("the guide");
    let here = include_str!("agents_guide.rs");
    let tested = plain(here);
    let mut blocks = 0;
    for block in guide.split("```rust\n").skip(1) {
        let block = block.split("```").next().expect("a first part");
        let (brought, code): (Vec<_>, Vec<_>) =
            block.lines().partition(|line| line.starts_with("use "));
        for line in brought {
            assert!(here.contains(line), "bring this in here too: {line}");
        }
        let code = code.join("\n");
        assert!(
            tested.contains(&plain(&code)),
            "test this example here as the guide has it:\n{code}"
        );
        blocks += 1;
    }
    assert_eq!(blocks, 12, "the guide has its examples");
}
