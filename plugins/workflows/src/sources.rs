//! What another plugin may know of the workflows here: see [`WorkflowSources`].

use std::path::Path;

use servo_agent_plugin_sdk::{KnownWorkflow, WorkflowDraft, WorkflowSources};

use crate::check::check;
use crate::command::GUIDE;
use crate::file::{Kind, Step, Workflow, parse};
use crate::folder::{Scope, Shelves, missing, names, read_text};
use crate::start::{limits, outline, told};

pub(crate) struct Sources(pub(crate) Shelves);

impl WorkflowSources for Sources {
    fn guide(&self) -> &str {
        GUIDE
    }

    fn find(&self) -> Vec<KnownWorkflow> {
        let found = self.0.list().found.into_iter();
        let known = found.filter_map(|found| {
            let workflow = found.read.ok()?;
            let is_whole = found.scope == Scope::Project
                && names(&found.at).is_ok_and(|files| files.len() == 1)
                && alone(&workflow).is_ok();
            let text = is_whole.then(|| read_text(&found.at).ok()).flatten();
            Some(KnownWorkflow::new(workflow.name, workflow.description).with_text(text))
        });
        known.collect()
    }

    fn check(&self, text: &str) -> Result<WorkflowDraft, String> {
        let workflow = parse(text).map_err(|problems| told("workflow", &problems))?;
        alone(&workflow)?;
        let mut problems = check(&workflow);
        // It has no folder yet, so whatever it names there is not there.
        problems.extend(missing(&workflow, Path::new("/nonexistent")));
        if !problems.is_empty() {
            return Err(told(&workflow.name, &problems));
        }
        let mut lines = Vec::new();
        outline(&workflow.steps, 0, &mut lines);
        let mut commands = Vec::new();
        each(&workflow.steps, &mut |step| {
            if let Kind::Command { line } = &step.kind {
                commands.push(line.clone());
            }
        });
        Ok(WorkflowDraft::new(&workflow.name, &workflow.description)
            .with_outline(lines)
            .with_limits(limits(&workflow.limits))
            .with_commands(commands)
            .with_plan(crate::app::planned(&workflow)))
    }
}

fn each<'a>(steps: &'a [Step], with: &mut dyn FnMut(&'a Step)) {
    for step in steps {
        with(step);
        each(step.steps(), with);
    }
}

/// Whether `workflow` is complete in its one file, or what it needs besides.
fn alone(workflow: &Workflow) -> Result<(), String> {
    let mut needs = Vec::new();
    if workflow.setup.is_some() {
        needs.push("`setup`");
    }
    if !(workflow.agents.is_empty() && workflow.skills.is_empty() && workflow.workflows.is_empty())
    {
        needs.push("`uses`");
    }
    each(&workflow.steps, &mut |step| match &step.kind {
        Kind::Agent { agent, skills, .. } => {
            needs.extend(agent.is_some().then_some("`agent`"));
            needs.extend((!skills.is_empty()).then_some("`skills`"));
        }
        Kind::Group { next: Some(_), .. } => needs.push("`next`"),
        Kind::Uses { .. } => needs.push("`workflow`"),
        _ => {}
    });
    needs.dedup();
    match needs.is_empty() {
        true => Ok(()),
        false => Err(format!("it cannot have {} here", needs.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const LOOP: &str = "---\nname: until-clean\ndescription: Review and fix\nlimits: { requests: 40 }\n---\n\n# Round\n- repeat: up to 3 times, until Review.clean = yes\n\n## Review\n- read only\n- outputs: clean (yes/no), findings (list)\n\nReview the change.\n\n## Fix\n\nFix {{Review.findings}}\n\n# Test\n- run: npm test\n";

    fn sources(root: &Path) -> Sources {
        Sources(Shelves {
            project: Some(root.to_path_buf()),
            home: Some(root.join("home")),
            untrusted: None,
        })
    }

    #[test]
    fn a_text_is_checked_without_a_folder() {
        let home = tempfile::tempdir().unwrap();
        let sources = sources(home.path());
        assert!(sources.guide().starts_with("# How to write"));
        let draft = sources.check(LOOP).unwrap();
        assert_eq!(draft.name, "until-clean");
        assert_eq!(draft.commands, ["npm test"]);
        assert_eq!(draft.outline.len(), 4, "{:?}", draft.outline);
        assert!(draft.limits.contains("40"), "{}", draft.limits);
        for (from, to, why) in [
            ("limits:", "setup: npm ci\nlimits:", "`setup`"),
            ("limits:", "uses: { skills: [a] }\nlimits:", "`uses`"),
            (
                "- read only",
                "- agent: a\n- skills: b",
                "`agent`, `skills`",
            ),
            ("npm test", "test.py", "scripts/test.py"),
            ("Review.findings", "Nobody.findings", "Nobody"),
            ("# Round", "Round", ""),
        ] {
            let error = sources.check(&LOOP.replacen(from, to, 1)).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn only_one_that_is_complete_in_the_project_has_its_text() {
        let home = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let file = home.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        write(".servo/workflows/until-clean/WORKFLOW.md", LOOP);
        let more = LOOP.replace("until-clean", "more");
        write(".servo/workflows/more/WORKFLOW.md", &more);
        write(".servo/workflows/more/notes.md", "one more file");
        write(
            "home/workflows/mine/WORKFLOW.md",
            &LOOP.replace("until-clean", "mine"),
        );
        write(".servo/workflows/broken/WORKFLOW.md", "no");
        let found = sources(home.path()).find();
        let found: Vec<(&str, bool)> = found
            .iter()
            .map(|one| (&*one.name, one.text.is_some()))
            .collect();
        assert_eq!(
            found,
            [("mine", false), ("more", false), ("until-clean", true)]
        );
    }
}
