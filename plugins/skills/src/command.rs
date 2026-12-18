//! The `skill` command: what the model runs, and what `servo skill` runs.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_sdk::{Command, CommandIo, CommandSpec, Error, Invocation, Result};
use tokio::io::AsyncWriteExt;

use crate::catalog::{Catalog, Skill};
use crate::load;
use crate::skill::one_line;

/// The name the model and the person both run.
pub(crate) const NAME: &str = "skill";

const SUMMARY: &str =
    "Load a skill's instructions; run `skill load <name>` before a task a listed skill covers.";

const HELP: &str = "\
usage: skill [ls] [--json]
       skill load <name>

ls      List the skills this session can load, with where each came from and what
        was left out. This is the default. --json prints one versioned object.
load    Print a skill's instructions, the path to its directory, and the other
        files it carries. Read those files as the instructions call for them.

A skill is a directory holding a SKILL.md. The prompt lists each one by name and
description; `load` is how its instructions reach you.";

/// The `skill` command over one session's catalog.
#[derive(Debug)]
pub(crate) struct SkillCommand {
    catalog: Arc<Catalog>,
}

impl SkillCommand {
    pub(crate) fn new(catalog: Arc<Catalog>) -> Self {
        Self { catalog }
    }

    fn list(&self, json: bool) -> String {
        if json {
            let mut text = serde_json::to_string(&self.listing()).unwrap_or_default();
            text.push('\n');
            text
        } else {
            self.table()
        }
    }

    fn listing(&self) -> Value {
        let catalog = &self.catalog;
        json!({
            "schema_version": 1,
            "project_trusted": catalog.project_trusted,
            "skills": catalog.skills.iter().map(|skill| json!({
                "name": skill.name,
                "description": one_line(&skill.description),
                "scope": skill.scope.as_str(),
                "path": skill.dir.to_string_lossy(),
            })).collect::<Vec<_>>(),
            "shadowed": catalog.shadowed.iter().map(|shadowed| json!({
                "name": shadowed.name,
                "scope": shadowed.scope.as_str(),
                "path": shadowed.dir.to_string_lossy(),
                "by": shadowed.by.to_string_lossy(),
            })).collect::<Vec<_>>(),
            "skipped": catalog.skipped.iter().map(|skipped| json!({
                "path": skipped.dir.to_string_lossy(),
                "problem": skipped.problem,
            })).collect::<Vec<_>>(),
        })
    }

    fn table(&self) -> String {
        let catalog = &self.catalog;
        let mut out = String::new();
        if catalog.skills.is_empty() {
            out.push_str("no skills found\n");
            if catalog.searched.is_empty() {
                out.push_str("no directories are searched\n");
            } else {
                out.push_str("searched:\n");
                for dir in &catalog.searched {
                    out.push_str(&format!("- {}\n", dir.display()));
                }
            }
        } else {
            let name = column(
                catalog.skills.iter().map(|skill| skill.name.as_str()),
                "NAME",
            );
            let scope = column(
                catalog.skills.iter().map(|skill| skill.scope.as_str()),
                "SCOPE",
            );
            out.push_str(&format!("{:name$}  {:scope$}  PATH\n", "NAME", "SCOPE"));
            for skill in &catalog.skills {
                out.push_str(&format!(
                    "{:name$}  {:scope$}  {}\n",
                    skill.name,
                    skill.scope.as_str(),
                    skill.dir.display()
                ));
            }
        }
        if !catalog.shadowed.is_empty() {
            out.push_str("\nshadowed (an earlier skill has the name):\n");
            for shadowed in &catalog.shadowed {
                out.push_str(&format!(
                    "- {} ({}) {} is shadowed by {}\n",
                    shadowed.name,
                    shadowed.scope.as_str(),
                    shadowed.dir.display(),
                    shadowed.by.display()
                ));
            }
        }
        if !catalog.skipped.is_empty() {
            out.push_str("\nskipped:\n");
            for skipped in &catalog.skipped {
                out.push_str(&format!(
                    "- {}: {}\n",
                    skipped.dir.display(),
                    skipped.problem
                ));
            }
        }
        if let Some(withheld) = &catalog.withheld {
            out.push_str(&format!(
                "\nnot loaded: {} project skill(s) under {}, which is not trusted; run `servo trust grant` there to load them\n",
                withheld.found,
                withheld.root.display()
            ));
        }
        out
    }

    fn load(&self, name: &str) -> std::result::Result<String, Failure> {
        let skill = self.catalog.find(name).ok_or_else(|| Failure {
            code: 1,
            problem: format!("no skill named `{name}`"),
            hint: "`skill ls` lists the skills this session can load".to_owned(),
        })?;
        render(skill)
    }
}

/// The text a load prints for `skill`, as a failure a caller can show.
pub(crate) fn render(skill: &Skill) -> std::result::Result<String, Failure> {
    load::render(skill).map_err(|problem| Failure {
        code: 1,
        problem: format!("the skill `{}` could not be loaded: {problem}", skill.name),
        hint: "check its SKILL.md, or run `skill ls`".to_owned(),
    })
}

/// A column wide enough for its header and every value.
fn column<'a>(values: impl Iterator<Item = &'a str>, header: &str) -> usize {
    values
        .map(str::len)
        .chain([header.len()])
        .max()
        .unwrap_or(0)
}

/// An `error:` and `hint:` pair, and the exit code that goes with it.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) code: i32,
    pub(crate) problem: String,
    pub(crate) hint: String,
}

impl Failure {
    fn usage(problem: impl Into<String>) -> Self {
        Self {
            code: 2,
            problem: problem.into(),
            hint: "run `skill --help`".to_owned(),
        }
    }
}

#[async_trait]
impl Command for SkillCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new(NAME, SUMMARY, HELP)
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let argv: Vec<&str> = invocation.argv.iter().map(String::as_str).collect();
        let outcome = match argv.as_slice() {
            [] | ["ls"] => Ok(self.list(false)),
            ["ls", "--json"] | ["--json"] => Ok(self.list(true)),
            ["load", name] => self.load(name),
            ["load"] => Err(Failure::usage("`skill load` needs the name of a skill")),
            ["load", ..] => Err(Failure::usage("`skill load` takes one skill name")),
            [other, ..] => Err(Failure::usage(format!(
                "`{other}` is not a `skill` command"
            ))),
        };
        match outcome {
            Ok(text) => {
                write(io.stdout(), &text).await?;
                Ok(0)
            }
            Err(failure) => {
                let text = format!("error: {}\nhint: {}\n", failure.problem, failure.hint);
                write(io.stderr(), &text).await?;
                Ok(failure.code)
            }
        }
    }
}

async fn write(sink: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), text: &str) -> Result<()> {
    sink.write_all(text.as_bytes())
        .await
        .map_err(|error| Error::Other(format!("could not write the output: {error}")))
}

#[cfg(test)]
pub(crate) mod testing {
    use std::io;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use tokio::io::AsyncWrite;

    /// A sink a test can read back, since `CommandIo` takes its writers by value.
    #[derive(Clone, Debug, Default)]
    pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        pub(crate) fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl AsyncWrite for Capture {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::testing::Capture;
    use super::*;
    use crate::catalog::{Scope, Shadowed, Skipped, Withheld};

    fn skill_on_disk(root: &Path, name: &str, scope: Scope) -> Skill {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: The {name}\n  skill.\n---\nBody of {name}.\n"),
        )
        .unwrap();
        Skill {
            name: name.to_owned(),
            description: format!("The {name}\nskill."),
            scope,
            dir,
        }
    }

    async fn run(catalog: Catalog, argv: &[&str]) -> (i32, String, String) {
        let out = Capture::default();
        let err = Capture::default();
        let io = CommandIo::new(out.clone(), err.clone());
        let invocation = Invocation::new(
            argv.iter().map(|arg| (*arg).to_owned()).collect(),
            PathBuf::from("/tmp"),
        );
        let code = SkillCommand::new(Arc::new(catalog))
            .invoke(invocation, io)
            .await
            .unwrap();
        (code, out.text(), err.text())
    }

    fn catalog_of(skills: Vec<Skill>) -> Catalog {
        Catalog {
            skills,
            project_trusted: true,
            ..Catalog::default()
        }
    }

    #[test]
    fn the_summary_fits_the_index_and_names_the_load_command() {
        let spec = SkillCommand::new(Arc::default()).spec();
        assert_eq!(spec.name, "skill");
        assert!(spec.summary_words() <= 60, "{}", spec.summary_words());
        assert!(spec.summary.contains("skill load <name>"));
        assert!(spec.help.contains("usage: skill [ls] [--json]"));
    }

    #[tokio::test]
    async fn load_prints_the_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let demo = skill_on_disk(tmp.path(), "demo", Scope::Global);
        let (code, out, err) = run(catalog_of(vec![demo.clone()]), &["load", "demo"]).await;
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(
            out,
            format!("Body of demo.\n\nFull skill path: {}\n", demo.dir.display())
        );
    }

    #[tokio::test]
    async fn loading_an_unknown_skill_fails_and_points_at_ls() {
        let (code, out, err) = run(catalog_of(Vec::new()), &["load", "nope"]).await;
        assert_eq!(code, 1);
        assert_eq!(out, "");
        assert_eq!(
            err,
            "error: no skill named `nope`\nhint: `skill ls` lists the skills this session can load\n"
        );
    }

    #[tokio::test]
    async fn loading_a_skill_that_changed_for_the_worse_fails_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let demo = skill_on_disk(tmp.path(), "demo", Scope::Global);
        fs::write(demo.file(), "broken").unwrap();
        let (code, _, err) = run(catalog_of(vec![demo]), &["load", "demo"]).await;
        assert_eq!(code, 1);
        assert!(
            err.starts_with("error: the skill `demo` could not be loaded:"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_bad_call_is_a_usage_error() {
        for argv in [
            &["load"][..],
            &["load", "a", "b"],
            &["frobnicate"],
            &["ls", "extra"],
        ] {
            let (code, out, err) = run(catalog_of(Vec::new()), argv).await;
            assert_eq!(code, 2, "{argv:?}");
            assert_eq!(out, "");
            assert!(err.starts_with("error: "), "{err}");
            assert!(err.ends_with("hint: run `skill --help`\n"), "{err}");
        }
    }

    #[tokio::test]
    async fn ls_is_the_default_and_aligns_its_columns() {
        let tmp = tempfile::tempdir().unwrap();
        let short = skill_on_disk(tmp.path(), "a", Scope::Project);
        let long = skill_on_disk(tmp.path(), "longer-name", Scope::Global);
        let (code, bare, _) = run(catalog_of(vec![short.clone(), long.clone()]), &[]).await;
        let (_, explicit, _) = run(catalog_of(vec![short.clone(), long.clone()]), &["ls"]).await;
        assert_eq!(code, 0);
        assert_eq!(bare, explicit);
        assert_eq!(
            bare,
            format!(
                "NAME         SCOPE    PATH\na            project  {}\nlonger-name  global   {}\n",
                short.dir.display(),
                long.dir.display()
            )
        );
    }

    #[tokio::test]
    async fn ls_with_nothing_found_says_where_it_looked() {
        let mut catalog = catalog_of(Vec::new());
        catalog.searched = vec![PathBuf::from("/a/skills"), PathBuf::from("/b/skills")];
        let (_, out, _) = run(catalog, &["ls"]).await;
        assert_eq!(
            out,
            "no skills found\nsearched:\n- /a/skills\n- /b/skills\n"
        );
        let (_, out, _) = run(catalog_of(Vec::new()), &["ls"]).await;
        assert_eq!(out, "no skills found\nno directories are searched\n");
    }

    #[tokio::test]
    async fn ls_reports_what_was_left_out_and_why() {
        let tmp = tempfile::tempdir().unwrap();
        let mut catalog = catalog_of(vec![skill_on_disk(tmp.path(), "demo", Scope::Project)]);
        catalog.shadowed = vec![Shadowed {
            name: "demo".to_owned(),
            scope: Scope::Global,
            dir: PathBuf::from("/home/u/.claude/skills/demo"),
            by: tmp.path().join("demo"),
        }];
        catalog.skipped = vec![Skipped {
            dir: PathBuf::from("/home/u/.agents/skills/bad"),
            problem: "`name` is missing or empty".to_owned(),
        }];
        catalog.withheld = Some(Withheld {
            root: PathBuf::from("/repo"),
            found: 3,
        });
        let (_, out, _) = run(catalog, &["ls"]).await;
        assert!(out.contains(&format!(
            "\nshadowed (an earlier skill has the name):\n- demo (global) /home/u/.claude/skills/demo is shadowed by {}\n",
            tmp.path().join("demo").display()
        )), "{out}");
        assert!(
            out.contains("\nskipped:\n- /home/u/.agents/skills/bad: `name` is missing or empty\n"),
            "{out}"
        );
        assert!(out.contains(
            "\nnot loaded: 3 project skill(s) under /repo, which is not trusted; run `servo trust grant` there to load them\n"
        ), "{out}");
    }

    #[tokio::test]
    async fn ls_json_is_one_versioned_object() {
        let tmp = tempfile::tempdir().unwrap();
        let demo = skill_on_disk(tmp.path(), "demo", Scope::Project);
        let mut catalog = catalog_of(vec![demo.clone()]);
        catalog.skipped = vec![Skipped {
            dir: PathBuf::from("/x"),
            problem: "p".to_owned(),
        }];
        let (code, out, _) = run(catalog.clone(), &["ls", "--json"]).await;
        let (_, short, _) = run(catalog, &["--json"]).await;
        assert_eq!(code, 0);
        assert_eq!(out, short);
        assert!(
            out.ends_with('\n') && out.matches('\n').count() == 1,
            "one line"
        );
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            value,
            json!({
                "schema_version": 1,
                "project_trusted": true,
                "skills": [{
                    "name": "demo",
                    "description": "The demo skill.",
                    "scope": "project",
                    "path": demo.dir.to_string_lossy(),
                }],
                "shadowed": [],
                "skipped": [{"path": "/x", "problem": "p"}],
            })
        );
    }
}
