//! `/<skill-name> [args]`: a person invoking a skill by name.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{Error, FrontendServices, Result, SessionHandle, SlashCommand};

use crate::catalog::Skill;
use crate::command;
use crate::skill::one_line;

/// The longest summary `/help` gets before it is cut.
const SUMMARY_MAX: usize = 80;

/// What `/help` shows after the name when the skill gives no `argument-hint`.
const DEFAULT_USAGE: &str = "[args]";

/// One skill as a slash command.
///
/// It gives way to any other plugin's command of the same name: the names come
/// from files in a repository, and a file called `help` must not be able to stop
/// the build from starting or take `/help` away.
#[derive(Debug)]
pub(crate) struct SkillSlash {
    skill: Skill,
    usage: String,
    summary: String,
    details: String,
}

impl SkillSlash {
    pub(crate) fn new(skill: Skill) -> Self {
        let details = one_line(&skill.description);
        let summary = if details.chars().count() > SUMMARY_MAX {
            let cut: String = details.chars().take(SUMMARY_MAX - 3).collect();
            format!("{}...", cut.trim_end())
        } else {
            details.clone()
        };
        let usage = skill
            .argument_hint
            .clone()
            .unwrap_or_else(|| DEFAULT_USAGE.to_owned());
        Self {
            skill,
            usage,
            summary,
            details,
        }
    }
}

/// The turn sent for `/<skill> <args>`: what `skill load` prints, then the
/// arguments the person typed.
fn turn(loaded: &str, args: &str) -> String {
    let args = args.trim();
    let loaded = loaded.trim_end();
    if args.is_empty() {
        loaded.to_owned()
    } else {
        format!("{loaded}\n\nARGUMENTS: {args}")
    }
}

#[async_trait]
impl SlashCommand for SkillSlash {
    fn name(&self) -> &str {
        &self.skill.name
    }

    fn yields(&self) -> bool {
        true
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    fn details(&self) -> &str {
        &self.details
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let loaded = command::render(&self.skill)
            .map_err(|failure| Error::Invalid(format!("{} ({})", failure.problem, failure.hint)))?;
        services.submit(turn(&loaded, args))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Mutex;

    use futures::stream::BoxStream;
    use servo_agent_sdk::{
        ChildSpec, CommandDoc, EventStream, ModelInfo, PickItem, SessionManager, SessionSnapshot,
        Spawned, TurnId, TurnOutcome,
    };

    use super::*;
    use crate::catalog::Scope;

    /// A surface that only remembers the turns it was asked to send.
    #[derive(Default)]
    struct Surface {
        submitted: Mutex<Vec<String>>,
        refuse: bool,
    }

    #[async_trait]
    impl FrontendServices for Surface {
        fn print(&self, _: &str) {}

        fn submit(&self, text: String) -> Result<()> {
            if self.refuse {
                return Err(Error::Invalid("this surface sends nothing".to_owned()));
            }
            self.submitted.lock().unwrap().push(text);
            Ok(())
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            unreachable!("a skill never asks for the manager")
        }

        async fn switch_to(&self, _: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }

        fn quit(&self) {}
    }

    /// A session no skill ever touches.
    struct Session;

    #[async_trait]
    impl SessionHandle for Session {
        fn id(&self) -> servo_agent_sdk::SessionId {
            servo_agent_sdk::SessionId::new("test")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("no children".to_owned()))
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Err(Error::Other("no asking".to_owned()))
        }

        async fn send(&self, _: &str) -> Result<TurnId> {
            Err(Error::Other("a skill sends through the surface".to_owned()))
        }

        async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
            let stream: BoxStream<'static, _> = Box::pin(futures::stream::empty());
            Ok(stream)
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Other("never idle".to_owned()))
        }

        async fn set_model(&self, _: &str) -> Result<ModelInfo> {
            Err(Error::Other("no model".to_owned()))
        }
    }

    fn skill_on_disk(root: &std::path::Path, description: &str) -> Skill {
        let dir = root.join("demo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: demo\ndescription: d\n---\nDo the demo.\n",
        )
        .unwrap();
        Skill::new("demo", description, Scope::Global, dir)
    }

    #[tokio::test]
    async fn the_skill_is_sent_as_the_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_on_disk(tmp.path(), "d");
        let surface = Surface::default();
        SkillSlash::new(skill.clone())
            .run("", &surface, Arc::new(Session))
            .await
            .unwrap();
        assert_eq!(
            *surface.submitted.lock().unwrap(),
            [format!(
                "Do the demo.\n\nFull skill path: {}",
                skill.dir.display()
            )]
        );
    }

    #[tokio::test]
    async fn what_was_typed_after_the_name_follows_as_arguments() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_on_disk(tmp.path(), "d");
        let surface = Surface::default();
        SkillSlash::new(skill.clone())
            .run("  fix the tests  ", &surface, Arc::new(Session))
            .await
            .unwrap();
        let sent = surface.submitted.lock().unwrap()[0].clone();
        assert!(
            sent.ends_with(&format!(
                "{}\n\nARGUMENTS: fix the tests",
                skill.dir.display()
            )),
            "{sent}"
        );
    }

    #[tokio::test]
    async fn a_skill_that_cannot_be_loaded_sends_nothing_and_says_why() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_on_disk(tmp.path(), "d");
        fs::remove_dir_all(&skill.dir).unwrap();
        let surface = Surface::default();
        let error = SkillSlash::new(skill)
            .run("", &surface, Arc::new(Session))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("the skill `demo` could not be loaded"),
            "{error}"
        );
        assert!(surface.submitted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_surface_that_cannot_send_a_turn_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let surface = Surface {
            refuse: true,
            ..Surface::default()
        };
        let error = SkillSlash::new(skill_on_disk(tmp.path(), "d"))
            .run("", &surface, Arc::new(Session))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("sends nothing"), "{error}");
    }

    #[test]
    fn it_is_named_for_the_skill_and_yields_to_every_other_command() {
        let command = SkillSlash::new(Skill::new(
            "review",
            "Reviews\n  code.",
            Scope::Project,
            "/x/review",
        ));
        assert_eq!(command.name(), "review");
        assert!(command.yields());
        assert_eq!(command.usage(), "[args]");
        assert_eq!(command.summary(), "Reviews code.");
        assert_eq!(command.details(), "Reviews code.");
        assert!(command.aliases().is_empty());
    }

    #[test]
    fn a_long_description_is_cut_for_the_listing_but_kept_in_full_for_help() {
        let long = "word ".repeat(40);
        let command = SkillSlash::new(Skill::new("long", long.clone(), Scope::Global, "/x/long"));
        assert!(command.summary().chars().count() <= SUMMARY_MAX);
        assert!(command.summary().ends_with("..."));
        assert_eq!(command.details(), long.trim());
    }

    #[test]
    fn a_summary_exactly_at_the_limit_is_not_cut() {
        let text = "x".repeat(SUMMARY_MAX);
        let command = SkillSlash::new(Skill::new("edge", text.clone(), Scope::Global, "/x/edge"));
        assert_eq!(command.summary(), text);
    }

    #[test]
    fn the_argument_hint_is_the_usage_and_args_is_the_default() {
        let hinted = Skill {
            argument_hint: Some("[issue-number]".to_owned()),
            ..Skill::new("fix", "Fixes an issue.", Scope::Project, "/x/fix")
        };
        assert_eq!(SkillSlash::new(hinted).usage(), "[issue-number]");
        let plain = Skill::new("plain", "No hint.", Scope::Project, "/x/plain");
        assert_eq!(SkillSlash::new(plain).usage(), "[args]");
    }
}
