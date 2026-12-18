//! The `skill` command: what the model runs, and what `servo skill` runs.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_sdk::{Command, CommandIo, CommandSpec, Error, Invocation, Result};
use tokio::io::AsyncWriteExt;

use crate::catalog::{Catalog, Shadowed, Skill};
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

/// Who is running the command, which decides what a skill that limits who may
/// invoke it looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    /// The model, through its shim. A skill with `disable-model-invocation` is not
    /// listed to it and is refused when it asks for one.
    ///
    /// That is guidance and not a boundary: the model can still read the file with
    /// `cat`, as it can anything else its commands can reach.
    Model,
    /// A person, through `servo skill`. Every skill is listed and loads.
    Person,
}

/// The `skill` command over one session's catalog.
#[derive(Debug)]
pub(crate) struct SkillCommand {
    catalog: Arc<Catalog>,
    audience: Audience,
}

impl SkillCommand {
    pub(crate) fn new(catalog: Arc<Catalog>, audience: Audience) -> Self {
        Self { catalog, audience }
    }

    /// The skills this audience is shown.
    fn visible(&self) -> impl Iterator<Item = &Skill> {
        self.catalog
            .skills
            .iter()
            .filter(|skill| self.audience == Audience::Person || skill.model_invocable)
    }

    /// The passed-over skills this audience is told about. The model is not told of
    /// one it may not load, nor of one held back that took the name from it: either
    /// would name, with its path, a skill it is meant not to know exists.
    fn visible_shadowed(&self) -> impl Iterator<Item = &Shadowed> {
        self.catalog.shadowed.iter().filter(|shadowed| {
            self.audience == Audience::Person
                || (shadowed.model_invocable
                    && self
                        .catalog
                        .find(&shadowed.name)
                        .is_some_and(|winner| winner.model_invocable))
        })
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
            "skills": self.visible().map(|skill| json!({
                "name": skill.name,
                "description": one_line(&skill.description),
                "scope": skill.scope.as_str(),
                "path": skill.dir.to_string_lossy(),
                "argument_hint": skill.argument_hint,
                "model_invocable": skill.model_invocable,
                "user_invocable": skill.user_invocable,
            })).collect::<Vec<_>>(),
            "shadowed": self.visible_shadowed().map(|shadowed| json!({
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
        let skills: Vec<&Skill> = self.visible().collect();
        let mut out = String::new();
        if skills.is_empty() {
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
            let name = column(skills.iter().map(|skill| skill.name.as_str()), "NAME");
            let scope = column(skills.iter().map(|skill| skill.scope.as_str()), "SCOPE");
            out.push_str(&format!("{:name$}  {:scope$}  PATH\n", "NAME", "SCOPE"));
            for skill in skills {
                out.push_str(&format!(
                    "{:name$}  {:scope$}  {}{}\n",
                    skill.name,
                    skill.scope.as_str(),
                    skill.dir.display(),
                    self.limit(skill)
                ));
            }
        }
        if self.visible_shadowed().next().is_some() {
            out.push_str("\nshadowed (an earlier skill has the name):\n");
            for shadowed in self.visible_shadowed() {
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

    /// What a listing says after the path about a skill that limits who may invoke it,
    /// for a person: the model is only shown skills it may load, so it is told nothing.
    fn limit(&self, skill: &Skill) -> &'static str {
        if self.audience == Audience::Model {
            return "";
        }
        match (skill.model_invocable, skill.user_invocable) {
            (true, true) => "",
            (false, true) => "  (user only)",
            (true, false) => "  (model only)",
            (false, false) => "  (neither)",
        }
    }

    fn load(&self, name: &str) -> std::result::Result<String, Failure> {
        let skill = self.catalog.find(name).ok_or_else(|| Failure {
            code: 1,
            problem: format!("no skill named `{name}`"),
            hint: "`skill ls` lists the skills this session can load".to_owned(),
        })?;
        if self.audience == Audience::Model && !skill.model_invocable {
            return Err(if skill.user_invocable {
                Failure {
                    code: 1,
                    problem: format!("the skill `{name}` can only be run by the user"),
                    hint: format!("ask them to type `/{name}`"),
                }
            } else {
                Failure {
                    code: 1,
                    problem: format!("the skill `{name}` is not available to the model"),
                    hint: "`skill ls` lists the skills this session can load".to_owned(),
                }
            });
        }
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
        Skill::new(name, format!("The {name}\nskill."), scope, dir)
    }

    async fn run(catalog: Catalog, argv: &[&str]) -> (i32, String, String) {
        run_as(Audience::Person, catalog, argv).await
    }

    async fn run_as(audience: Audience, catalog: Catalog, argv: &[&str]) -> (i32, String, String) {
        let out = Capture::default();
        let err = Capture::default();
        let io = CommandIo::new(out.clone(), err.clone());
        let invocation = Invocation::new(
            argv.iter().map(|arg| (*arg).to_owned()).collect(),
            PathBuf::from("/tmp"),
        );
        let code = SkillCommand::new(Arc::new(catalog), audience)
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

    /// The model is not told of a skill it may not load by way of the one that
    /// took its name, nor of a held-back one that lost its name to another.
    #[tokio::test]
    async fn the_model_is_not_told_of_a_held_back_skill_through_the_shadowed_list() {
        let tmp = tempfile::tempdir().unwrap();
        let open = skill_on_disk(tmp.path(), "open", Scope::Project);
        let mut held = skill_on_disk(tmp.path(), "held", Scope::Project);
        held.model_invocable = false;
        let shadowed = |name: &str, model_invocable| Shadowed {
            name: name.to_owned(),
            scope: Scope::Global,
            dir: PathBuf::from(format!("/home/u/.claude/skills/{name}")),
            by: tmp.path().join(name),
            model_invocable,
        };
        let mut catalog = catalog_of(vec![open, held]);
        catalog.shadowed = vec![
            shadowed("open", true),
            // The winner is held back from the model, and so is its path.
            shadowed("held", true),
            // The one passed over is the held-back skill.
            shadowed("open", false),
        ];
        let (_, json, _) = run_as(Audience::Model, catalog.clone(), &["ls", "--json"]).await;
        let listing: serde_json::Value = serde_json::from_str(&json).unwrap();
        let said: Vec<(&str, &str)> = listing["shadowed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["name"].as_str().unwrap(),
                    entry["path"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(said, [("open", "/home/u/.claude/skills/open")], "{json}");
        let (_, table, _) = run_as(Audience::Model, catalog.clone(), &["ls"]).await;
        assert!(table.contains("/home/u/.claude/skills/open "), "{table}");
        assert!(!table.contains("skills/held"), "{table}");

        // A person is told everything, as every other part of the listing is.
        let (_, json, _) = run_as(Audience::Person, catalog, &["ls", "--json"]).await;
        let listing: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(listing["shadowed"].as_array().unwrap().len(), 3, "{json}");
    }

    /// A model whose every shadowed entry is held back gets no heading for them.
    #[tokio::test]
    async fn the_model_gets_no_shadowed_heading_when_every_entry_is_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let mut held = skill_on_disk(tmp.path(), "held", Scope::Project);
        held.model_invocable = false;
        let mut catalog = catalog_of(vec![held]);
        catalog.shadowed = vec![Shadowed {
            name: "held".to_owned(),
            scope: Scope::Global,
            dir: PathBuf::from("/home/u/.claude/skills/held"),
            by: tmp.path().join("held"),
            model_invocable: true,
        }];
        let (_, table, _) = run_as(Audience::Model, catalog, &["ls"]).await;
        assert!(!table.contains("shadowed"), "{table}");
    }

    #[test]
    fn the_summary_fits_the_index_and_names_the_load_command() {
        let spec = SkillCommand::new(Arc::default(), Audience::Model).spec();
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
            model_invocable: true,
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
                    "argument_hint": null,
                    "model_invocable": true,
                    "user_invocable": true,
                }],
                "shadowed": [],
                "skipped": [{"path": "/x", "problem": "p"}],
            })
        );
    }
    /// A catalog with one skill of each kind of limit, each on disk.
    fn limited(root: &Path) -> Catalog {
        let both = skill_on_disk(root, "both", Scope::Global);
        let user_only = Skill {
            model_invocable: false,
            ..skill_on_disk(root, "user-only", Scope::Global)
        };
        let model_only = Skill {
            user_invocable: false,
            ..skill_on_disk(root, "model-only", Scope::Global)
        };
        let neither = Skill {
            model_invocable: false,
            user_invocable: false,
            ..skill_on_disk(root, "neither", Scope::Global)
        };
        catalog_of(vec![both, model_only, neither, user_only])
    }

    #[tokio::test]
    async fn a_person_is_listed_every_skill_with_who_may_invoke_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (code, out, _) = run(limited(tmp.path()), &["ls"]).await;
        assert_eq!(code, 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 5, "{out}");
        assert!(
            !lines[1].contains('('),
            "invocable by both says nothing: {out}"
        );
        assert!(lines[2].ends_with("  (model only)"), "{out}");
        assert!(lines[3].ends_with("  (neither)"), "{out}");
        assert!(lines[4].ends_with("  (user only)"), "{out}");
    }

    #[tokio::test]
    async fn the_model_is_listed_only_the_skills_it_may_load_and_is_not_told_why_others_are_not() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, out, _) = run_as(Audience::Model, limited(tmp.path()), &["ls"]).await;
        let names: Vec<&str> = out
            .lines()
            .skip(1)
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        assert_eq!(names, ["both", "model-only"], "{out}");
        assert!(!out.contains('('), "{out}");

        let (_, json, _) = run_as(Audience::Model, limited(tmp.path()), &["ls", "--json"]).await;
        let value: Value = serde_json::from_str(&json).unwrap();
        let listed: Vec<&str> = value["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| skill["name"].as_str().unwrap())
            .collect();
        assert_eq!(listed, ["both", "model-only"]);
        assert_eq!(value["skills"][1]["user_invocable"], false);
    }

    #[tokio::test]
    async fn a_model_with_nothing_it_may_load_finds_no_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let hidden = Skill {
            model_invocable: false,
            ..skill_on_disk(tmp.path(), "hidden", Scope::Global)
        };
        let (_, out, _) = run_as(Audience::Model, catalog_of(vec![hidden]), &["ls"]).await;
        assert!(out.starts_with("no skills found\n"), "{out}");
    }

    #[tokio::test]
    async fn the_model_is_refused_a_skill_only_the_user_may_run_and_told_how_to_ask() {
        let tmp = tempfile::tempdir().unwrap();
        let (code, out, err) =
            run_as(Audience::Model, limited(tmp.path()), &["load", "user-only"]).await;
        assert_eq!(code, 1);
        assert_eq!(out, "", "nothing of the skill is printed");
        assert_eq!(
            err,
            "error: the skill `user-only` can only be run by the user\nhint: ask them to type `/user-only`\n"
        );
    }

    #[tokio::test]
    async fn a_skill_nobody_may_invoke_is_not_available_to_the_model() {
        let tmp = tempfile::tempdir().unwrap();
        let (code, out, err) =
            run_as(Audience::Model, limited(tmp.path()), &["load", "neither"]).await;
        assert_eq!((code, out.as_str()), (1, ""));
        assert!(
            err.starts_with("error: the skill `neither` is not available to the model\n"),
            "{err}"
        );
        assert!(
            !err.contains("/neither"),
            "there is no slash command to point at: {err}"
        );
    }

    #[tokio::test]
    async fn the_model_still_loads_a_skill_only_it_may_invoke() {
        let tmp = tempfile::tempdir().unwrap();
        let (code, out, _) = run_as(
            Audience::Model,
            limited(tmp.path()),
            &["load", "model-only"],
        )
        .await;
        assert_eq!(code, 0);
        assert!(out.starts_with("Body of model-only."), "{out}");
    }

    #[tokio::test]
    async fn a_person_loads_a_skill_the_model_may_not() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["user-only", "neither"] {
            let (code, out, err) = run(limited(tmp.path()), &["load", name]).await;
            assert_eq!((code, err.as_str()), (0, ""), "{name}");
            assert!(
                out.starts_with(&format!("Body of {name}.")),
                "{name}: {out}"
            );
        }
    }

    #[tokio::test]
    async fn the_listing_carries_the_argument_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let hinted = Skill {
            argument_hint: Some("[issue-number]".to_owned()),
            ..skill_on_disk(tmp.path(), "fix", Scope::Project)
        };
        let (_, json, _) = run(catalog_of(vec![hinted]), &["ls", "--json"]).await;
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["skills"][0]["argument_hint"], "[issue-number]");
    }
}
