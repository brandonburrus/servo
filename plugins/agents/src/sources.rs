//! What another plugin may know of the definitions here: see [`AgentSources`].

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::protocol::rpc::WriteAgent;
use servo_agent_plugin_sdk::{AgentDraft, AgentSources, KnownAgent, SpendLimits};

use crate::catalog::{discover, files, open};
use crate::definition::{Definition, parse};
use crate::settings::Dirs;
use crate::writing::written;

pub(crate) struct Sources(pub(crate) Dirs);

impl AgentSources for Sources {
    fn find(&self) -> Vec<KnownAgent> {
        let root = self.0.project_root.as_deref();
        let root = root.and_then(|root| std::fs::canonicalize(root).ok());
        let known = discover(&self.0).definitions.into_iter().map(|definition| {
            let dir = definition.path.parent();
            let is_own = self
                .0
                .project
                .iter()
                .any(|known| Some(known.as_path()) == dir)
                && !definition.path.is_symlink();
            let text = is_own.then(|| open(&definition.path, root.as_deref()).ok());
            let file = text.flatten().map(|(_, text)| (definition.path, text));
            KnownAgent::new(definition.name, definition.description).with_file(file)
        });
        known.collect()
    }

    fn folder(&self) -> Option<PathBuf> {
        if !self.0.project_trusted {
            return None;
        }
        let count = |dir: &PathBuf| {
            let files = files(dir, &mut Vec::new());
            let text = files
                .iter()
                .filter_map(|path| open(path, None).ok().map(|it| (path, it)));
            text.filter(|(path, (_, text))| parse(text, path).is_ok())
                .count()
        };
        // The first one of those that have as many.
        let most = self.0.project.iter().rev().max_by_key(|dir| count(dir));
        most.cloned()
    }

    fn write(&self, old: Option<&str>, draft: &AgentDraft) -> Result<String, String> {
        let was = old.map(|old| parse(old, Path::new(""))).transpose()?;
        let asked = WriteAgent::new(&*draft.name, &*draft.description, &*draft.instructions)
            .with_read_only(draft.read_only);
        let asked = match was {
            None => asked,
            Some(was) => asked
                .with_model(was.model)
                .with_effort(was.effort)
                .with_worktree(was.worktree)
                .with_limits(was.limits),
        };
        written(old, &asked)
    }

    fn check(&self, text: &str) -> Result<AgentDraft, String> {
        let is = parse(text, Path::new(""))?;
        let others = others(&is);
        Ok(AgentDraft::new(is.name, is.description)
            .with_instructions(is.instructions.unwrap_or_default())
            .with_read_only(is.read_only)
            .with_others(others))
    }
}

fn others(definition: &Definition) -> Vec<String> {
    let fields = [
        ("model", definition.model.is_some()),
        ("effort", definition.effort.is_some()),
        ("worktree", definition.worktree),
        ("commands", definition.commands.is_some()),
        ("skills", !definition.skills.is_empty()),
        ("limits", definition.limits != SpendLimits::default()),
    ];
    let named = fields.into_iter().filter(|(_, is_there)| *is_there);
    named.map(|(name, _)| name.to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn sources(root: &Path, trusted: bool) -> Sources {
        let mut dirs = Dirs::only(root.join("home"));
        dirs.project = vec![root.join(".servo/agents"), root.join(".claude/agents")];
        dirs.project_root = Some(root.to_path_buf());
        dirs.project_trusted = trusted;
        Sources(dirs)
    }

    fn put(root: &Path, file: &str, text: &str) {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    #[test]
    fn a_new_one_goes_where_most_of_them_are() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let known = sources(root, true);
        assert_eq!(known.folder(), Some(root.join(".servo/agents")));
        put(root, ".claude/agents/notes.md", "no definition");
        assert_eq!(known.folder(), Some(root.join(".servo/agents")));
        let one = "---\nname: one\ndescription: Does one thing\n---\nDo it.\n";
        put(root, ".claude/agents/one.md", one);
        assert_eq!(known.folder(), Some(root.join(".claude/agents")));
        assert_eq!(sources(root, false).folder(), None);

        put(root, "home/two.md", &one.replace("one", "two"));
        let all = known.find();
        let file = Some((root.join(".claude/agents/one.md"), one.to_owned()));
        assert_eq!((all[0].name.as_str(), &all[0].file), ("one", &file));
        assert_eq!((all[1].name.as_str(), &all[1].file), ("two", &None));
    }

    #[test]
    fn a_change_leaves_the_other_fields() {
        let home = tempfile::tempdir().unwrap();
        let sources = sources(home.path(), true);
        let draft = AgentDraft::new("races", "Looks for races: use it after async code changed")
            .with_instructions("Change nothing.".to_owned())
            .with_read_only(true);
        let new = sources.write(None, &draft).unwrap();
        assert_eq!(sources.check(&new), Ok(draft.clone()));

        let old =
            "---\nname: races\nmodel: small\ncommands: [mcp-*]\ndescription: Races\n---\nLook.\n";
        let changed = sources.write(Some(old), &draft).unwrap();
        let others = vec!["model".to_owned(), "commands".to_owned()];
        assert_eq!(sources.check(&changed), Ok(draft.with_others(others)));
        assert!(changed.contains("commands: [mcp-*]"));
        assert!(
            sources
                .write(Some("no front matter"), &AgentDraft::new("a", "b"))
                .is_err()
        );
        assert!(
            sources
                .write(None, &AgentDraft::new("Not a name", "b"))
                .is_err()
        );
        assert!(sources.check("---\nname: a\n---\n").is_err());
    }
}
