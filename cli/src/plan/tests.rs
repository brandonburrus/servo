use super::*;
use servo_agent_core::DiscardEvents;

/// `servo` run inside the session asks it over the socket, whatever it hosts.
#[tokio::test]
async fn a_session_that_hosts_no_commands_still_opens_its_socket_and_links_servo() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = dir.path().join("bin");
    let dispatcher = build_dispatcher(
        &Socket::Start,
        None,
        Some(bin.clone()),
        &[],
        &Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");

    assert!(dispatcher.socket().exists());
    assert_eq!(
        std::fs::read_link(bin.join(crate::plugins::program())).expect("a link"),
        std::env::current_exe().expect("this binary"),
    );
}
