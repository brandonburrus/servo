//! The MCP servers that a client gives a session, and a client that ends its session as it goes.

use servo_agent_plugin_sdk::GivenServers;
use servo_agent_plugin_sdk::protocol::connection::{
    GiveServers, GivenServer, Leave, ServerReached,
};

use super::*;

fn http(name: &str, url: &str) -> GivenServer {
    let reached = ServerReached::Http {
        url: url.to_owned(),
        headers: [("Authorization".to_owned(), "a key".to_owned())].into(),
    };
    GivenServer::new(name, reached)
}

/// A host whose turn runs until a test ends it, and the servers it has.
async fn at_work() -> (Host, Surface, GivenServers) {
    let given = GivenServers::default();
    let host = Host::with(Contributed {
        given: Some(given.clone()),
        ..Contributed::default()
    });
    let surface = host.join().await;
    surface.open().await;
    surface.send("first").await;
    host.model.reply(0).await;
    (host, surface, given)
}

#[tokio::test]
async fn servers_that_are_given_while_a_turn_runs_wait_for_its_end() {
    let (_host, surface, given) = at_work().await;
    let servers = vec![http("far", "https://example.com/mcp")];
    let call = GiveServers::new(servers.clone());
    let answer = surface
        .client
        .call(call.clone())
        .await
        .expect("they are taken");
    assert!(answer.waits);
    assert!(answer.servers.is_empty());
    assert_eq!(given.servers(), servers);
    // The same ones again are nothing new, and wait all the same.
    let answer = surface.client.call(call).await.expect("they are taken");
    assert!(answer.waits);
    assert_eq!(given.version(), 1);
}

/// Another program could listen there next, and would be sent the same key.
#[tokio::test]
async fn a_server_on_the_clients_own_machine_goes_with_it() {
    let (_host, surface, given) = at_work().await;
    let far = http("far", "https://example.com/mcp");
    let near = http("near", "http://127.0.0.1:4000/mcp");
    let call = GiveServers::new(vec![far.clone(), near]);
    surface.client.call(call).await.expect("they are taken");
    surface
        .client
        .call(Leave::default())
        .await
        .expect("it goes");
    soon("the server goes too", async {
        while given.servers().len() > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(given.servers(), [far]);
}

#[tokio::test]
async fn a_host_can_take_no_servers() {
    let host = Host::start();
    let surface = host.join().await;
    surface.open().await;
    let error = surface.client.call(GiveServers::new(Vec::new())).await;
    let error = error.expect_err("it takes none").to_string();
    assert!(error.contains("takes no MCP servers"), "{error}");
}

#[tokio::test]
async fn the_last_client_can_end_the_session_as_it_goes() {
    let (host, surface, _) = at_work().await;
    let leave = Leave::default().with_end(true);
    soon("it ends", surface.client.call(leave))
        .await
        .expect("it goes");
    assert!(host.session.activity().ended);
}

#[tokio::test]
async fn a_client_that_goes_leaves_the_session_to_another() {
    let (host, surface, _) = at_work().await;
    let mut other = host.join().await;
    other.open().await;
    let leave = Leave::default().with_end(true);
    soon("it goes", surface.client.call(leave))
        .await
        .expect("it goes");
    // Only the turn stops.
    other.turn().await;
    assert!(!host.session.activity().ended);
}
