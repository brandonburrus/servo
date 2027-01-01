use servo_agent_plugin_sdk::{
    AutomationRun, ChildSpec, SessionId, SessionOps, SessionRef, Spawned,
};

use super::*;
use crate::desk::tests::Office;

struct Session {
    automation: bool,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::new("mine")
    }
    fn depth(&self) -> u8 {
        0
    }
    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[REDACTED]")
    }
    fn automation(&self) -> Option<AutomationRun> {
        self.automation.then(|| AutomationRun::new("news"))
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        unreachable!("it starts nothing")
    }
}

/// Run the command with `argv`, and give its exit code with what the owner was shown.
async fn run_in(session: Session, argv: &[&str]) -> (i32, Vec<String>) {
    let office = Office::new();
    let command = Notify::new(Arc::clone(&office.host) as _);
    let argv = argv.iter().map(ToString::to_string).collect();
    let mut invocation = Invocation::new(argv, office.host.home.clone());
    invocation.session = Some(Arc::new(session));
    let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
    let code = command.invoke(invocation, io).await.expect("it ran");
    let told = office.host.told.lock().expect("told").clone();
    (code, told)
}

async fn run(argv: &[&str]) -> (i32, Vec<String>) {
    run_in(Session { automation: true }, argv).await
}

#[tokio::test]
async fn the_owner_is_shown_the_text_on_one_line() {
    assert_eq!(
        run(&["3 new\nissues", "need\u{1b}[31m you\u{202e}"]).await,
        (0, vec!["Automation news: 3 new issues need you".to_owned()])
    );
}

#[tokio::test]
async fn a_long_text_is_cut_and_an_empty_one_is_refused() {
    let (code, told) = run(&["é".repeat(500).as_str()]).await;
    assert_eq!(code, 0);
    assert_eq!(
        told,
        [format!("Automation news: {}…", "é".repeat(MOST - 1))]
    );
    for argv in [&[][..], &[" \n"]] {
        assert_eq!(run(argv).await, (2, Vec::new()));
    }
}

#[tokio::test]
async fn a_secret_is_not_shown_even_where_the_text_is_cut() {
    let (_, told) = run(&[&format!("{} hunter2", "a".repeat(MOST - 4))]).await;
    assert!(!told[0].contains("hun"), "{told:?}");
}

#[tokio::test]
async fn a_session_that_no_automation_started_is_refused() {
    let session = Session { automation: false };
    assert_eq!(run_in(session, &["hello"]).await, (2, Vec::new()));
}
