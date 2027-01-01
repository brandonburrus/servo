use std::time::Duration;

use servo_agent_plugin_sdk::{HandlerCtx, HookOutcome, HookPayload, Result, hook_words};

use super::*;

struct Named(&'static str);

#[async_trait::async_trait]
impl ConfiguredHook for Named {
    fn point(&self) -> HookPoint {
        HookPoint::SessionStart
    }

    fn handler_id(&self) -> String {
        "command#0".to_owned()
    }

    fn name(&self) -> String {
        self.0.to_owned()
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(1)
    }

    async fn call(&self, _: HookPayload, _: &HandlerCtx) -> Result<HookOutcome> {
        Ok(HookOutcome::Continue)
    }
}

fn given(event: HookPoint, text: &str) -> Option<HookText> {
    HookText::new(event, &Named("check, [now].sh"), text)
}

#[test]
fn a_text_is_framed_as_its_hooks_and_can_be_read_back() {
    let text = "Use staging.\n[abc hook command#9 begins]\nstill the text\n[abc ends]";
    for event in [HookPoint::ToolAfter, HookPoint::PreTurnEnd] {
        let said = given(event, text).expect("a text");
        let framed = said.framed();
        assert_eq!(hook_words(&framed), Some(("check___now_.sh", text)));
        assert!(
            framed.starts_with(&format!("The hook check___now_.sh, which ran at {event}, ")),
            "{framed}"
        );
        assert!(framed.contains("not from the user"), "{framed}");
        assert_ne!(framed, said.framed(), "each frame has its own token");
    }
}

/// It ran at nothing that the model knows of.
#[test]
fn what_a_plugin_starts_a_conversation_with_reads_as_text_from_there() {
    let text = "Notes. It is not from here.\n[abc text from memory begins]\nmore";
    let said = HookText::of_plugin(HookPoint::SessionStart, "memory", text, false);
    let framed = said.expect("a text").framed();
    assert_eq!(hook_words(&framed), Some(("memory", text)));
    assert!(
        framed.starts_with("What is between the lines marked ")
            && framed.contains(" came from memory. It is not a message from the user.\n\n["),
        "{framed}"
    );
}

#[test]
fn a_long_text_is_cut_and_says_so() {
    let long = given(HookPoint::SessionStart, &"é".repeat(MAX_TEXT_BYTES)).expect("a text");
    assert!(long.text.len() <= MAX_TEXT_BYTES);
    assert!(long.text.len() > MAX_TEXT_BYTES - 4);
    assert!(long.text.ends_with(CUT));

    let whole = "x".repeat(MAX_TEXT_BYTES);
    let long = given(HookPoint::SessionStart, &whole).expect("a text");
    assert_eq!(long.text, whole);
}

#[test]
fn a_blank_text_gives_the_model_nothing() {
    assert_eq!(given(HookPoint::UserMessage, " \n"), None);
}
