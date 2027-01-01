//! Files that decide what runs later, or what an agent is told: the workflows of CI,
//! skills, commands, and agent definitions, and which ignored files a new worktree
//! gets. A change to one is never a plain edit.

use std::path::{Component, Path};

use servo_agent_plugin_sdk::folded_name;

/// Folders whose `skills`, `agents`, and `commands` hold what a coding agent is told.
const AGENT_FOLDERS: [&str; 9] = [
    ".servo", ".agents", ".claude", ".pi", ".codex", ".gemini", ".github", ".copilot", ".cursor",
];
/// Folders that hold nothing but the settings of a CI service.
const CI_FOLDERS: [&str; 2] = [".circleci", ".buildkite"];
/// Files that are one by their name.
const FILES: [&str; 7] = [
    ".gitlab-ci.yml",
    ".travis.yml",
    "azure-pipelines.yml",
    "bitbucket-pipelines.yml",
    "jenkinsfile",
    "skill.md",
    ".worktreeinclude",
];

/// Whether `path` is one of those files, or a folder that holds them and would take
/// them along when moved, copied over, or removed.
pub(super) fn steers(path: &Path) -> bool {
    // Compared without case wherever it runs, which only reviews more.
    let parts: Vec<String> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .map(|name| folded_name(&name.to_ascii_lowercase()))
        .collect();
    let Some(last) = parts.last().map(String::as_str) else {
        return false;
    };
    let holder = |name: &str| AGENT_FOLDERS.contains(&name) || CI_FOLDERS.contains(&name);
    if holder(last) || FILES.contains(&last) {
        return true;
    }
    if parts.iter().any(|part| CI_FOLDERS.contains(&part.as_str())) {
        return true;
    }
    parts.windows(2).any(|pair| {
        let (folder, inside) = (pair[0].as_str(), pair[1].as_str());
        (AGENT_FOLDERS.contains(&folder) && matches!(inside, "skills" | "agents" | "commands"))
            || (folder == ".github" && matches!(inside, "workflows" | "actions"))
    })
}
