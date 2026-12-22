use async_trait::async_trait;

use super::*;

struct Fixed {
    id: &'static str,
    order: i32,
    text: Option<String>,
}

#[async_trait]
impl PromptContribution for Fixed {
    fn id(&self) -> &'static str {
        self.id
    }

    fn order(&self) -> i32 {
        self.order
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        self.text.clone().map(PromptBlock::new)
    }
}

fn env() -> PromptEnv {
    PromptEnv::new("linux", "x86_64", "/repo", "2026-12-09")
}

/// Contributions are handed out behind a trait object, so both the borrowed
/// and the owned form have to compile.
#[test]
fn a_contribution_is_usable_as_a_trait_object() {
    fn borrowed(_: &dyn PromptContribution) {}
    fn owned(_: Box<dyn PromptContribution>) {}
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn PromptContribution>();
    let _: [fn(&dyn PromptContribution); 1] = [borrowed];
    let _: [fn(Box<dyn PromptContribution>); 1] = [owned];
}

#[tokio::test]
async fn the_render_can_decline_to_contribute() {
    let silent = Fixed {
        id: "silent",
        order: 0,
        text: None,
    };
    assert_eq!(silent.render(&env()).await, None);
}

#[tokio::test]
async fn the_order_is_readable_through_the_trait_object() {
    let mut contributions: Vec<Box<dyn PromptContribution>> = vec![
        Box::new(Fixed {
            id: "index",
            order: 100,
            text: Some("index".to_owned()),
        }),
        Box::new(Fixed {
            id: "earlier",
            order: -10,
            text: Some("earlier".to_owned()),
        }),
        Box::new(Fixed {
            id: "base",
            order: 0,
            text: Some("base".to_owned()),
        }),
    ];
    contributions.sort_by_key(|contribution| contribution.order());
    let order: Vec<i32> = contributions
        .iter()
        .map(|contribution| contribution.order())
        .collect();
    assert_eq!(order, vec![-10, 0, 100]);
    assert_eq!(
        contributions[0].render(&env()).await,
        Some(PromptBlock::new("earlier")),
        "the sorted order is what the builder renders"
    );
}

#[test]
fn a_contribution_can_be_named_at_run_time() {
    struct Remote(String);
    #[async_trait]
    impl PromptContribution for Remote {
        fn id(&self) -> &str {
            &self.0
        }

        fn order(&self) -> i32 {
            0
        }

        async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
            None
        }
    }

    assert_eq!(Remote(format!("remote-{}", 1)).id(), "remote-1");
}

fn rules() -> InstructionSource {
    InstructionSource {
        path: "/repo/AGENTS.md".to_owned(),
        contribution: "context_files.root".to_owned(),
        kind: "root".to_owned(),
        bytes: 12,
        truncated: false,
    }
}

#[test]
fn a_block_carries_the_instruction_files_it_loaded() {
    let block = PromptBlock::new("Follow these.").with_instructions(vec![rules()]);

    assert_eq!(block.text, "Follow these.");
    assert_eq!(block.instructions, vec![rules()]);
}

#[test]
fn a_block_crosses_a_process_boundary_as_data() {
    let block = PromptBlock::new("Follow these.").with_instructions(vec![rules()]);

    let wire = serde_json::to_value(&block).unwrap();

    assert_eq!(wire["instructions"][0]["path"], "/repo/AGENTS.md");
    assert_eq!(serde_json::from_value::<PromptBlock>(wire).unwrap(), block);
}

#[test]
fn a_block_with_no_instruction_files_says_nothing_about_them() {
    let wire = serde_json::to_value(PromptBlock::new("Be brief.")).unwrap();

    assert_eq!(wire, serde_json::json!({ "text": "Be brief." }));
    assert_eq!(
        serde_json::from_value::<PromptBlock>(wire).unwrap(),
        PromptBlock::new("Be brief.")
    );
}

#[test]
fn a_block_without_text_is_refused() {
    let error = serde_json::from_value::<PromptBlock>(serde_json::json!({ "instructions": [] }))
        .unwrap_err();

    assert!(
        error.to_string().contains("missing field `text`"),
        "{error}"
    );
}
