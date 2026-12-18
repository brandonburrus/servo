//! The MCP fixture server over stdio, which integration tests start as a real child
//! process.
//!
//! Set `FIXTURE_FAIL_START` and it writes a line to stderr and exits with status 3
//! before it speaks MCP, as a server with a broken setup does.

use std::sync::Arc;

use rmcp::ServiceExt;

#[path = "../tests/fixture/server.rs"]
mod server;

#[tokio::main]
async fn main() {
    if std::env::var_os("FIXTURE_FAIL_START").is_some() {
        eprintln!("fixture: refusing to start because FIXTURE_FAIL_START is set");
        std::process::exit(3);
    }
    // A process that dies takes its pipes with it, which is what `die` is for.
    let fixture = server::Fixture::new(Arc::new(|| std::process::exit(1)));
    match fixture
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
    {
        Ok(running) => {
            let _ = running.waiting().await;
            // Stdin has closed. Exit rather than let the runtime wait on its blocking reader.
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("fixture: the handshake failed: {error}");
            std::process::exit(2);
        }
    }
}
