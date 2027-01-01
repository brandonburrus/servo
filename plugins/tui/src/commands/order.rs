//! The orders in which a person reads Servo's commands, whichever plugin registers them.
//!
//! They are three because a list that is read whole goes by what is used most and a topic by
//! what belongs together. They are here side by side, and a test has every command in each
//! list it belongs in, because one that is missing only shows as an odd place in a list.

/// The order that slash completion lists commands in: sessions, models,
/// daily drivers, security, and configuration and updates, with help and the two that
/// leave at the end. Skills are not listed here: they follow every other command.
pub(super) const LISTED: [&str; 44] = [
    "new",
    "sessions",
    "fork",
    "handoff",
    "rename",
    "copy",
    "model",
    "effort",
    "provider",
    "mcp",
    "worktree",
    "branch",
    "undo",
    "diff",
    "plan",
    "goal",
    "auto-merge",
    "cost",
    "usage",
    "agents",
    "jobs",
    "workflows",
    "automation",
    "btw",
    "voice",
    "compact",
    "plugin",
    "memory",
    "reflect",
    "permissions",
    "sandbox",
    "inspect",
    "storage",
    "theme",
    "keybinds",
    "config",
    "widgets",
    "import",
    "update",
    "changelog",
    "reload",
    "help",
    "detach",
    "quit",
];

/// The order `/help` offers this surface's commands and the `commands` plugin's in: two
/// plugins register them, and a person reads one list.
pub(super) const OFFERED: [&str; 26] = [
    "new",
    "sessions",
    "fork",
    "handoff",
    "rename",
    "copy",
    "diff",
    "cost",
    "usage",
    "model",
    "inspect",
    "effort",
    "plugin",
    "permissions",
    "sandbox",
    "storage",
    "theme",
    "keybinds",
    "config",
    "import",
    "update",
    "changelog",
    "reload",
    "help",
    "detach",
    "quit",
];

/// The commands in the order their topics list them. One that is not here follows them.
pub(crate) const IN_TOPICS: [&str; 44] = [
    "new",
    "sessions",
    "fork",
    "handoff",
    "rename",
    "detach",
    "quit",
    "btw",
    "copy",
    "compact",
    "inspect",
    "cost",
    "usage",
    "voice",
    "model",
    "provider",
    "effort",
    "diff",
    "undo",
    "branch",
    "worktree",
    "auto-merge",
    "agents",
    "jobs",
    "plan",
    "goal",
    "workflows",
    "automation",
    "memory",
    "reflect",
    "permissions",
    "sandbox",
    "config",
    "theme",
    "keybinds",
    "import",
    "plugin",
    "mcp",
    "widgets",
    "storage",
    "reload",
    "update",
    "changelog",
    "help",
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn a_command_has_its_place_in_every_order() {
        let all = HashSet::from(LISTED);
        assert_eq!(all.len(), LISTED.len(), "each is there once");
        assert_eq!(HashSet::from(IN_TOPICS), all);
        assert_eq!(IN_TOPICS.len(), LISTED.len());
        assert!(HashSet::from(OFFERED).is_subset(&all));
        for command in crate::commands::builtins() {
            assert!(all.contains(command.name()), "{}", command.name());
        }
    }
}
