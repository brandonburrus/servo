//! What else a plugin can add: <https://getservo.dev/reference/harness-plugins/>

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::Result;
use servo_agent_plugin_sdk::program::{PluginBuilder, Tool, ToolContext, join_session};

/// Each field is a flag of the command.
#[derive(Deserialize, JsonSchema)]
struct Asked {
    /// The path of the file
    file: String,
}

#[derive(Serialize)]
struct Counted {
    file: String,
    words: usize,
}

async fn count_words(asked: Asked, _: ToolContext) -> std::io::Result<Counted> {
    let text = tokio::fs::read_to_string(&asked.file).await?;
    Ok(Counted {
        file: asked.file,
        words: text.split_whitespace().count(),
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    // A command in the model's shell.
    let tool = Tool::new("count-words", "Count the words of a file", count_words).reads_only();
    let session = join_session(PluginBuilder::new("Counts words").tool(tool)).await?;
    session.closed().await;
    Ok(())
}
