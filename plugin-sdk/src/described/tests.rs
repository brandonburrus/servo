use tokio::sync::mpsc;

use super::*;

/// Echoes the name, and never answers `wait`.
struct Echo(mpsc::UnboundedSender<u64>);

#[async_trait]
impl CommandProgram for Echo {
    async fn run(&self, run: RunCommand) -> Result<CommandDone> {
        if run.command == "wait" {
            std::future::pending::<()>().await;
        }
        Ok(CommandDone::new(format!(
            "{} {:?}",
            run.command, run.subcommand
        )))
    }

    async fn hook(&self, run: RunHook) -> Result<HookAnswer> {
        match run.at {
            HookAt::ToolBefore { line, .. } if line == "wait" => std::future::pending().await,
            _ => Ok(HookAnswer::Refuse {
                reason: run.subagent.to_string(),
            }),
        }
    }

    fn cancel(&self, call: u64) {
        let _ = self.0.send(call);
    }
}

#[tokio::test]
async fn a_command_runs_in_the_program_that_is_there() {
    let link = ProgramLink::default();
    let cancel = CancellationToken::new();
    let gone = link.run("find", None, Map::new(), &cancel).await;
    assert!(gone.expect_err("nobody").to_string().contains("not there"));

    let (cancelled, mut heard) = mpsc::unbounded_channel();
    let attached = link.attach(Arc::new(Echo(cancelled)));
    let ran = link
        .run("orders", Some("refund"), Map::new(), &cancel)
        .await;
    assert_eq!(ran.expect("it ran").text, "orders Some(\"refund\")");
    assert!(heard.try_recv().is_err(), "nothing was given up");

    let stop = async { cancel.cancel() };
    let (ran, ()) = tokio::join!(link.run("wait", None, Map::new(), &cancel), stop);
    assert!(ran.is_err());
    assert!(heard.try_recv().is_ok(), "the program hears of it");

    drop(attached);
    let cancel = CancellationToken::new();
    assert!(link.run("find", None, Map::new(), &cancel).await.is_err());
}

#[tokio::test]
async fn a_hook_is_asked_in_the_program_and_one_that_is_given_up_is_cancelled() {
    let link = ProgramLink::default();
    let before = |line: &str| HookAt::ToolBefore {
        line: line.to_owned(),
        about: String::new(),
    };
    assert!(link.hook(false, before("ls")).await.is_err(), "nobody");
    let (cancelled, mut heard) = mpsc::unbounded_channel();
    let _attached = link.attach(Arc::new(Echo(cancelled)));
    let said = link.hook(true, before("ls")).await;
    let reason = "true".to_owned();
    assert_eq!(said.expect("an answer"), HookAnswer::Refuse { reason });
    assert!(heard.try_recv().is_err(), "nothing was given up");
    let limit = std::time::Duration::from_millis(10);
    let late = tokio::time::timeout(limit, link.hook(true, before("wait"))).await;
    assert!(late.is_err());
    assert!(heard.try_recv().is_ok(), "the program hears of it");
}

#[test]
fn the_key_is_in_no_debug_output() {
    let agent = DescribedAgent::new("anthropic/claude", "Help.")
        .with_key(Some(crate::protocol::rpc::SecretKey::new("sk-secret")));
    let given = GivenAgent::new(agent);
    assert!(!format!("{given:?}").contains("sk-secret"));
    let told = serde_json::to_string(&given).expect("it is written");
    let read: GivenAgent = serde_json::from_str(&told).expect("it is read");
    assert_eq!(read, given);
}
