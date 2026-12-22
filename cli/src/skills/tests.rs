use std::sync::{Arc, Mutex};

use servo_agent_core::PluginSettings;
use tokio::io::AsyncWriteExt;

use super::*;
use crate::plugins;
use servo_agent_core::PluginSet;

/// A `Write` a test can read back.
#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn every_write_reaches_the_stream_without_a_flush_from_the_caller() {
    let sink = Sink::default();
    let mut out = Immediate(sink.clone());
    out.write_all(b"one ").await.unwrap();
    out.write_all(b"two").await.unwrap();
    assert_eq!(*sink.0.lock().unwrap(), b"one two");
}

/// The refusal `servo skill ls` gives over a build configured by `settings`.
fn require_enabled(set: &PluginSet) -> Result<(), Fail> {
    let ls = crate::verbs::resolve(crate::args::HelpTopic::Skill, "ls").expect("a verb");
    crate::app::require_plugin(set, ls.plugin)
}

fn set_with(settings: &PluginSettings) -> PluginSet {
    crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        settings,
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the build loads")
}

#[test]
fn a_build_with_the_skills_plugin_on_can_be_asked() {
    require_enabled(&set_with(&PluginSettings::default())).expect("on by default");
}

#[test]
fn a_disabled_plugin_says_how_to_turn_it_back_on() {
    let mut settings = PluginSettings::default();
    settings.insert(
        "skills".to_owned(),
        serde_json::json!({ "disabled": true })
            .as_object()
            .cloned()
            .unwrap(),
    );
    let fail = require_enabled(&set_with(&settings)).expect_err("the plugin is off");
    assert!(
        fail.to_string().contains("`skills` plugin is off"),
        "{fail}"
    );
    assert!(
        fail.message()
            .contains("turn it on with `servo plugin enable skills`"),
        "{}",
        fail.message()
    );
    assert!(
        fail.message().contains("servo plugin enable skills"),
        "{}",
        fail.message()
    );
}

#[test]
fn a_bash_tool_call_is_the_model_and_a_terminal_is_a_person() {
    assert_eq!(audience(Access::AgentBash), Audience::Model);
    assert_eq!(audience(Access::Human), Audience::Person);
}
