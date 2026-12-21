use super::*;
use crate::testing::eventually;
use crate::testing::server::Fixture;
use rmcp::ServiceExt;
use tokio::time::Instant;

fn quiet_fixture() -> Fixture {
    Fixture::new(Arc::new(|| {}))
}

/// Serve the fixture on one half of a pipe and return the other half.
fn served() -> tokio::io::DuplexStream {
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        if let Ok(running) = quiet_fixture().serve(server_io).await {
            let _ = running.waiting().await;
        }
    });
    client_io
}

#[tokio::test]
async fn a_server_that_answers_gets_a_connected_client_that_can_list_its_tools() {
    let client = serve(served(), Arc::default(), None)
        .await
        .expect("connects");

    let tools = client.peer().list_all_tools().await.expect("lists");

    assert!(tools.iter().any(|tool| tool.name == "echo"));
    assert!(!client.is_closed());
}

#[tokio::test]
async fn the_tool_list_is_not_stale_until_the_server_says_it_changed() {
    let stale = Arc::new(AtomicBool::new(false));

    let client = serve(served(), Arc::clone(&stale), None)
        .await
        .expect("connects");
    client.peer().list_all_tools().await.expect("lists");

    assert!(!stale.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_list_changed_notification_marks_the_tool_list_stale() {
    let stale = Arc::new(AtomicBool::new(false));
    let client = serve(served(), Arc::clone(&stale), None)
        .await
        .expect("connects");

    client
        .peer()
        .call_tool(rmcp::model::CallToolRequestParams::new("grow"))
        .await
        .expect("grows");

    eventually("the client noted the change", || async {
        stale.load(Ordering::SeqCst)
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_the_handshake_fails_permanently_after_thirty_seconds() {
    let (_silent, client_io) = tokio::io::duplex(1024);
    let started = Instant::now();

    let error = serve(client_io, Arc::default(), None)
        .await
        .expect_err("the handshake times out");

    assert!(
        matches!(&error, StartError::Permanent(detail)
                if detail == "the handshake took longer than 30 seconds"),
        "{error:?}"
    );
    assert_eq!(started.elapsed(), HANDSHAKE_TIMEOUT);
}

#[tokio::test]
async fn a_server_that_hangs_up_during_the_handshake_fails_with_a_one_line_reason_worth_retrying() {
    let (server_io, client_io) = tokio::io::duplex(1024);
    drop(server_io);

    let error = serve(client_io, Arc::default(), None)
        .await
        .expect_err("there is nobody to answer");

    match error {
        StartError::Failed(detail) => {
            assert!(!detail.is_empty());
            assert!(!detail.contains('\n'), "{detail:?}");
        }
        other => panic!("expected a failure worth retrying, got {other:?}"),
    }
}

#[allow(deprecated)]
#[test]
fn the_roots_capability_and_answer_are_present_only_when_the_host_has_a_project_root() {
    let with_root = Handler {
        stale: Arc::new(AtomicBool::new(false)),
        project_root: Some("/repo/project".into()),
    };
    assert!(with_root.get_info().capabilities.roots.is_some());
    let roots = with_root.roots();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].uri, "file:///repo/project");

    let without_root = Handler {
        stale: Arc::new(AtomicBool::new(false)),
        project_root: None,
    };
    assert!(without_root.get_info().capabilities.roots.is_none());
    assert!(without_root.roots().is_empty());
}
