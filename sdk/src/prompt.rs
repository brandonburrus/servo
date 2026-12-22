//! What a plugin adds to the system prompt.

use crate::protocol::PromptEnv;

/// One instruction file loaded into the prompt, reported to hooks without contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionSource {
    pub path: String,
    pub contribution: String,
    pub kind: String,
    pub bytes: u64,
    pub truncated: bool,
}

/// One block of the system prompt.
///
/// Contributions are rendered once per session (tech spec A5), ordered by
/// [`order`](PromptContribution::order), and measured one by one so the budget
/// report can name what to trim.
///
/// A contribution says something about the session, not about the moment: the
/// prompt is hashed into `session.created`, so rendering anything time-varying
/// would make two identical sessions differ and defeat provider prompt caching.
/// [`PromptEnv`] is the whole vocabulary for that.
pub trait PromptContribution: Send + Sync {
    /// The block's name inside its plugin, e.g. `base` or `index`.
    ///
    /// The host attributes the block as `<plugin id>.<id>` in the budget
    /// breakdown, so two blocks from one plugin stay distinguishable and a size
    /// report names the thing to trim rather than the whole plugin.
    fn id(&self) -> &'static str;

    /// Lower renders first. Core owns 0 (the base prompt) and 100 (the command
    /// index), leaving negative orders for a contribution that must precede the
    /// base and everything above 100 for one that follows the index.
    fn order(&self) -> i32;

    /// The block's text, or `None` to contribute nothing.
    ///
    /// `None` is how a contribution stays silent without the caller guessing at
    /// an empty string, and it keeps a conditional block out of the size
    /// breakdown instead of reporting zero tokens.
    fn render(&self, env: &PromptEnv) -> Option<String>;

    /// Render the block while reporting each instruction file it loaded.
    ///
    /// The default reports nothing, so only contributions backed by files opt in.
    fn render_reporting(
        &self,
        env: &PromptEnv,
        _report: &mut dyn FnMut(InstructionSource),
    ) -> Option<String> {
        self.render(env)
    }
}

#[cfg(test)]
mod tests {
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
}
