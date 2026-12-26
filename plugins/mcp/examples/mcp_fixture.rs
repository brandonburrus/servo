//! The MCP fixture server over stdio, which integration tests start as a real child
//! process.
//!
//! Set `FIXTURE_FAIL_START` and it writes a line to stderr and exits with status 3
//! before it speaks MCP, as a server with a broken setup does. Set `FIXTURE_START_LOG` to a
//! path and every start appends a line to it first, so a test can count how many times the
//! program was started without depending on how long that took. Set `FIXTURE_TAGS` to the
//! path of a JSON object and each tool is listed with the annotations it has for its name,
//! as the file reads when the tools are asked for. Set `FIXTURE_OFFERS` and it has prompts and
//! resources too.

use std::sync::Arc;

use rmcp::ServiceExt;

#[path = "../tests/fixture/server.rs"]
mod server;

#[tokio::main]
async fn main() {
    if let Some(log) = std::env::var_os("FIXTURE_START_LOG") {
        use std::io::Write as _;
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(log, "started");
        }
    }
    if std::env::var_os("FIXTURE_FAIL_START").is_some() {
        eprintln!("fixture: refusing to start because FIXTURE_FAIL_START is set");
        std::process::exit(3);
    }
    // A process that dies takes its pipes with it, which is what `die` is for.
    let fixture = server::Fixture::new(Arc::new(|| std::process::exit(1)))
        .tagging_from(std::env::var_os("FIXTURE_TAGS").map(Into::into))
        .offering(std::env::var_os("FIXTURE_OFFERS").is_some());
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
