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
mod tests;
