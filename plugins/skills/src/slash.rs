//! `/<skill-name> [args]`: a person invoking a skill by name. What it takes after
//! the name is the skill's `argument-hint`, and nothing when the skill gives none.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use servo_agent_sdk::{Error, FrontendServices, Result, SessionHandle, SlashCommand};

use crate::catalog::Skill;
use crate::skill::one_line;
use crate::{command, load};

/// What kind of command a skill is, which a list of commands marks it with.
const KIND: &str = "Skill";

/// The longest `argument-hint` `/help` shows after the name.
const USAGE_MAX: usize = 30;

/// One skill as a slash command.
///
/// It gives way to any other plugin's command of the same name: the names come
/// from files in a repository, and a file called `help` must not be able to stop
/// the build from starting or take `/help` away.
#[derive(Debug)]
pub(crate) struct SkillSlash {
    skill: Skill,
    summary: String,
    usage: String,
    details: OnceLock<String>,
}

impl SkillSlash {
    pub(crate) fn new(skill: Skill) -> Self {
        let summary = one_line(&skill.description);
        let usage = skill
            .argument_hint
            .as_deref()
            .map(usage_of)
            .unwrap_or_default();
        Self {
            skill,
            summary,
            usage,
            details: OnceLock::new(),
        }
    }
}

/// What `/help <skill>` shows besides the summary it already prints: the skill's
/// metadata and the reference files it carries, so the description is not said
/// twice and the files it can point the model at can be reached from help.
fn help_details(skill: &Skill) -> String {
    let invocation = match (skill.user_invocable, skill.model_invocable) {
        (true, true) => "you and the model",
        (true, false) => "you only; the model cannot invoke it",
        (false, true) => "the model only",
        (false, false) => "neither",
    };
    let hint = skill
        .argument_hint
        .as_deref()
        .map(|hint| format!("`{hint}`"))
        .unwrap_or_else(|| "none".to_owned());
    let mut text = format!(
        "- Scope: {}\n- Path: `{}`\n- Argument hint: {hint}\n- Invocation: {invocation}",
        skill.scope.as_str(),
        skill.dir.display()
    );
    text.push_str("\n\n**Reference files**\n\n");
    let listing = load::reference_files(&skill.dir);
    if listing.files.is_empty() && !listing.stopped {
        text.push_str("None.");
        return text;
    }
    for file in &listing.files {
        text.push_str(&format!("- `./{file}`\n"));
    }
    match (listing.more, listing.stopped) {
        (0, false) => {}
        (0, true) => text.push_str("- ... and more, not counted\n"),
        (more, false) => text.push_str(&format!("- ... and {more} more\n")),
        (more, true) => text.push_str(&format!("- ... and at least {more} more\n")),
    }
    text.truncate(text.trim_end().len());
    text
}

/// An `argument-hint` as `/help` has room for it: whole, or cut with `…` after the
/// last character that fits.
fn usage_of(hint: &str) -> String {
    if hint.chars().count() <= USAGE_MAX {
        return hint.to_owned();
    }
    let kept: String = hint.chars().take(USAGE_MAX - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The turn sent for `/<skill> <args>`: what `skill load` prints inside a
/// `<skill name="...">` tag, then the arguments the person typed.
///
/// The tag is how a surface knows the turn is a skill being loaded, including one
/// it reads back from a stored session, so it can draw a line saying which skill
/// instead of the whole of its text. The model reads it as the skill's own
/// boundary. A skill's name is lowercase letters, digits, and hyphens, so it needs
/// no escaping.
fn turn(name: &str, loaded: &str, args: &str) -> String {
    let args = args.trim();
    let wrapped = format!("<skill name=\"{name}\">\n{}\n</skill>", loaded.trim_end());
    if args.is_empty() {
        wrapped
    } else {
        format!("{wrapped}\n\nARGUMENTS: {args}")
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

    fn kind(&self) -> Option<&str> {
        Some(KIND)
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    fn details(&self) -> &str {
        self.details.get_or_init(|| help_details(&self.skill))
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let loaded = command::render(&self.skill)
            .map_err(|failure| Error::Invalid(format!("{} ({})", failure.problem, failure.hint)))?;
        services.submit(turn(&self.skill.name, &loaded, args))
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
                "<skill name=\"demo\">\nDo the demo.\n\nFull skill path: {}\n</skill>",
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
                "{}\n</skill>\n\nARGUMENTS: fix the tests",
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
        assert_eq!(command.usage(), "");
        assert_eq!(command.summary(), "Reviews code.");
        assert_eq!(command.kind(), Some("Skill"));
        let details = command.details();
        assert!(!details.contains("Reviews code."), "{details}");
        assert!(details.contains("- Scope: project"), "{details}");
        assert!(details.contains("- Path: `/x/review`"), "{details}");
        assert!(details.contains("- Argument hint: none"), "{details}");
        assert!(
            details.contains("- Invocation: you and the model"),
            "{details}"
        );
        assert!(details.contains("**Reference files**"), "{details}");
        assert!(details.contains("None."), "{details}");
        assert!(command.aliases().is_empty());
    }

    #[test]
    fn a_long_description_is_kept_in_full_for_the_surface_to_fit() {
        let long = "word ".repeat(40);
        let command = SkillSlash::new(Skill::new("long", long.clone(), Scope::Global, "/x/long"));
        assert_eq!(command.summary(), long.trim());
        assert!(!command.details().contains(long.trim()));
        assert!(command.details().contains("- Scope: global"));
    }

    #[test]
    fn the_argument_hint_is_all_the_usage_there_is() {
        let hinted = Skill {
            argument_hint: Some("[issue-number]".to_owned()),
            ..Skill::new("fix", "Fixes an issue.", Scope::Project, "/x/fix")
        };
        assert_eq!(SkillSlash::new(hinted).usage(), "[issue-number]");
        let plain = Skill::new("plain", "No hint.", Scope::Project, "/x/plain");
        assert_eq!(
            SkillSlash::new(plain).usage(),
            "",
            "no placeholder is made up"
        );
    }

    #[test]
    fn a_long_hint_is_cut_to_the_width_the_usage_column_has() {
        let hinted = |hint: &str| Skill {
            argument_hint: Some(hint.to_owned()),
            ..Skill::new("fix", "Fixes an issue.", Scope::Project, "/x/fix")
        };
        let long = SkillSlash::new(hinted("[issue-number] [branch-name] [reviewer-handle]"));
        assert_eq!(long.usage(), "[issue-number] [branch-name]…");
        assert!(long.usage().chars().count() <= USAGE_MAX);
        let exact = "x".repeat(USAGE_MAX);
        assert_eq!(
            SkillSlash::new(hinted(&exact)).usage(),
            exact,
            "at the limit is whole"
        );
    }

    #[test]
    fn help_shows_metadata_and_reference_files() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_on_disk(tmp.path(), "Does the demo.");
        let dir = skill.dir.clone();
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("guide.md"), "guide").unwrap();
        fs::write(dir.join("scripts").join("check.sh"), "check").unwrap();
        let skill = Skill {
            argument_hint: Some("[issue-number] [branch-name] [reviewer-handle]".to_owned()),
            model_invocable: false,
            ..skill
        };
        let details = SkillSlash::new(skill).details().to_owned();
        assert!(
            details.contains("- Argument hint: `[issue-number] [branch-name] [reviewer-handle]`"),
            "the whole hint is shown: {details}"
        );
        assert!(
            details.contains("- Invocation: you only; the model cannot invoke it"),
            "{details}"
        );
        assert!(details.contains("- `./guide.md`"), "{details}");
        assert!(details.contains("- `./scripts/check.sh`"), "{details}");
        let guide = details.find("guide.md").unwrap();
        let script = details.find("scripts/check.sh").unwrap();
        assert!(guide < script, "reference files stay sorted: {details}");
        assert!(!details.contains("Does the demo."), "{details}");
    }
}
