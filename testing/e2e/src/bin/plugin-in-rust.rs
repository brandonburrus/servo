//! The plugin in Rust of the guide, `docs/content/latest/reference/harness-plugins.mdx`, which
//! a test holds to this file.

// deploys/src/main.rs
use std::convert::Infallible;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::Error;
use servo_agent_plugin_sdk::program::{
    Before, CommandContext, HookContext, PluginBuilder, SlashCommand, StoreScope, Tool, ToolCall,
    ToolContext, join_session,
};

#[derive(Deserialize, JsonSchema)]
struct Asked {
    /// Such as api
    service: String,
}

#[derive(Serialize)]
struct Deployed {
    service: String,
    looked_up: u32,
}

async fn deploys(asked: Asked, context: ToolContext) -> Result<Deployed, Error> {
    let store = context.session.store(StoreScope::Project);
    let looked_up = store.get::<u32>("count").await?.unwrap_or(0) + 1;
    store.set("count", looked_up).await?;
    Ok(Deployed {
        service: asked.service,
        looked_up,
    })
}

async fn check(call: ToolCall, _: HookContext) -> Result<Before, Infallible> {
    Ok(match call.line.contains("terraform apply") {
        true => Before::Refuse("Only CI applies Terraform.".to_owned()),
        false => Before::Run,
    })
}

async fn deploy(service: String, context: CommandContext) -> Result<(), Error> {
    let session = context.session;
    session
        .set_status(Some(&format!("Deploying {service}")))
        .await?;
    session.send(format!("Deploy {service}."), "/deploy").await
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let plugin = PluginBuilder::new("What is deployed")
        .tool(Tool::new("deploys", "Show what runs where", deploys).reads_only())
        .tool_before(check)
        .command(SlashCommand::new("deploy", "Deploy a service", deploy).usage("<service>"));
    join_session(plugin).await?.closed().await;
    Ok(())
}
