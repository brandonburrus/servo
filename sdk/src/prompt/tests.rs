use super::*;

struct Fixed {
    id: &'static str,
    order: i32,
    text: Option<String>,
}

impl PromptContribution for Fixed {
    fn id(&self) -> &'static str {
        self.id
    }

    fn order(&self) -> i32 {
        self.order
    }

    fn render(&self, _: &PromptEnv) -> Option<String> {
        self.text.clone()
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

#[test]
fn the_render_can_decline_to_contribute() {
    let silent = Fixed {
        id: "silent",
        order: 0,
        text: None,
    };
    assert_eq!(silent.render(&env()), None);
}

#[test]
fn the_order_is_readable_through_the_trait_object() {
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
        contributions[0].render(&env()),
        Some("earlier".to_owned()),
        "the sorted order is what the builder renders"
    );
}

#[test]
fn a_contribution_can_be_named_at_run_time() {
    struct Remote(String);
    impl PromptContribution for Remote {
        fn id(&self) -> &str {
            &self.0
        }

        fn order(&self) -> i32 {
            0
        }

        fn render(&self, _: &PromptEnv) -> Option<String> {
            None
        }
    }

    assert_eq!(Remote(format!("remote-{}", 1)).id(), "remote-1");
}
