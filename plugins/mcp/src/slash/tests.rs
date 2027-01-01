use async_trait::async_trait;
use servo_agent_plugin_sdk::host::SecretsSlot;
use servo_agent_plugin_sdk::{OpenPage, Page, Registering, SecretsHandle, SwitchTo, Switched};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::config::{Resolved, Transport};
use servo_agent_plugin_sdk::{SessionDriver, SessionOps, SessionRef};

fn words(line: &str) -> Vec<String> {
    split_words(line).expect("the line splits")
}

#[test]
fn words_are_split_on_runs_of_whitespace() {
    assert_eq!(
        words("add  github\t-- gh-mcp   stdio"),
        ["add", "github", "--", "gh-mcp", "stdio"]
    );
}

#[test]
fn quotes_keep_the_spaces_inside_them_in_one_word() {
    assert_eq!(
        words(r#"add x --description "two words" -- sh -c 'echo hi there'"#),
        [
            "add",
            "x",
            "--description",
            "two words",
            "--",
            "sh",
            "-c",
            "echo hi there"
        ]
    );
}

#[test]
fn an_empty_quoted_string_is_an_empty_word() {
    assert_eq!(words(r#"a "" b"#), ["a", "", "b"]);
}

#[test]
fn quoted_and_bare_text_that_touch_are_one_word() {
    assert_eq!(words(r#"--env=K="a b"c"#), ["--env=K=a bc"]);
}

#[test]
fn a_backslash_escapes_a_quote_inside_double_quotes_and_a_space_outside() {
    assert_eq!(words(r#""say \"hi\"" a\ b"#), [r#"say "hi""#, "a b"]);
}

#[test]
fn single_quotes_keep_a_backslash_literally() {
    assert_eq!(words(r"'a\b'"), [r"a\b"]);
}

#[test]
fn a_blank_line_has_no_words() {
    assert!(words("   ").is_empty());
}

#[test]
fn an_unclosed_quote_is_a_usage_error_naming_the_quote() {
    let error = split_words("add x --description 'oops").expect_err("the quote never closes");
    assert_eq!(error.kind(), crate::Kind::Usage);
    assert!(error.problem().contains("quote"), "{}", error.problem());
}

#[test]
fn a_bare_insecure_flag_does_not_swallow_the_next_flag() {
    let words = words("local --insecure --url http://127.0.0.1:9000/mcp");
    let (def, _) = parse_add(&words).expect("parses").build().expect("builds");
    let Transport::Http { insecure, .. } = def.transport else {
        panic!("an http server");
    };
    assert!(insecure);
}

use std::path::PathBuf;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    ChildSpec, CommandDoc, CreateOpts, EndReason, EventStream, ListFilter, Listing, ModelInfo,
    Opened, PickItem, PluginAdmin, ResumeOpts, SessionId, SessionSnapshot, SessionSurfaces,
    Sessions, SettingChange, SettingEdit, SettingEditReport, Spawned, TurnId, TurnOutcome,
};

use crate::screen::tests::Person;
use crate::surface::forget_removed_login;
use crate::testing::{self, Fake, Step};

/// A manager that writes nothing and remembers the edits it was asked for.
#[derive(Default)]
pub(crate) struct Edits {
    pub(crate) recorded: Mutex<Vec<SettingEdit>>,
    /// The servers it was asked to approve, with the digest of each.
    pub(crate) approved: Mutex<Vec<(String, String)>>,
    /// What every edit is refused with, as an untrusted project is.
    pub(crate) refusal: Option<&'static str>,
}

impl Edits {
    pub(crate) fn recorded(&self) -> Vec<SettingEdit> {
        self.recorded.lock().expect("not poisoned").clone()
    }
}

#[async_trait]
impl Sessions for Edits {
    async fn create(&self, _: CreateOpts) -> Result<Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        Ok(Listing::default())
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for Edits {}

#[async_trait]
impl PluginAdmin for Edits {
    async fn plugins(&self) -> Result<Vec<servo_agent_plugin_sdk::PluginListing>> {
        Err(Error::Other("this manager lists no plugins".into()))
    }

    async fn set_plugin_enabled(
        &self,
        _: &str,
        _: bool,
    ) -> Result<servo_agent_plugin_sdk::PluginToggle> {
        Err(Error::Other("this manager toggles no plugins".into()))
    }

    async fn set_plugin_enabled_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        _: &str,
        _: bool,
    ) -> Result<servo_agent_plugin_sdk::PluginToggle> {
        Err(Error::Other("this manager toggles no plugins".into()))
    }

    async fn edit_plugin_setting(&self, edit: &SettingEdit) -> Result<SettingEditReport> {
        if let Some(refusal) = self.refusal {
            return Err(Error::Invalid(refusal.to_owned()));
        }
        self.recorded
            .lock()
            .expect("not poisoned")
            .push(edit.clone());
        let file = match edit.scope {
            ConfigScope::User => "/home/me/.servo/config.json",
            ConfigScope::Project => "/repo/.servo.json",
            _ => "/unknown/.servo/config.json",
        };
        Ok(SettingEditReport::new(PathBuf::from(file)).with_changed(true))
    }

    async fn approve_entry(
        &self,
        plugin: &str,
        name: &str,
        definition: &servo_agent_plugin_sdk::Sha256Hex,
    ) -> Result<()> {
        assert_eq!(plugin, "mcp");
        self.approved
            .lock()
            .expect("not poisoned")
            .push((name.to_owned(), definition.as_str().to_owned()));
        Ok(())
    }
}

/// The surface a command prints into, with the manager it reaches.
pub(crate) struct Said {
    /// The turns a command asked to send.
    pub(crate) submitted: Mutex<Vec<String>>,
    /// What a command left in the prompt, for a surface that has one.
    pub(crate) filled: Option<Mutex<String>>,
    printed: Mutex<Vec<String>>,
    /// Whether the command said that it did its work.
    done: AtomicBool,
    pub(crate) manager: Arc<Edits>,
    /// The person at the pages it shows, for a surface that shows pages.
    pub(crate) person: Option<Arc<Person>>,
}

impl Said {
    pub(crate) fn new() -> Self {
        Self::with(Edits::default())
    }

    pub(crate) fn with(manager: Edits) -> Self {
        Self {
            printed: Mutex::new(Vec::new()),
            submitted: Mutex::default(),
            filled: Some(Mutex::default()),
            done: AtomicBool::new(false),
            manager: Arc::new(manager),
            person: None,
        }
    }

    pub(crate) fn printed(&self) -> String {
        self.printed.lock().expect("not poisoned").join("\n---\n")
    }
}

#[async_trait]
impl FrontendServices for Said {
    fn print(&self, markdown: &str) {
        self.printed
            .lock()
            .expect("not poisoned")
            .push(markdown.to_owned());
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    fn submit(&self, text: String) -> Result<()> {
        self.submitted.lock().expect("not poisoned").push(text);
        Ok(())
    }

    fn fill_prompt(&self, text: &str) -> Result<()> {
        let Some(filled) = &self.filled else {
            return Err(Error::Invalid("this surface has no prompt".to_owned()));
        };
        text.clone_into(&mut filled.lock().expect("not poisoned"));
        Ok(())
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.manager.clone()
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        Some(self.manager.clone())
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        match &self.person {
            Some(person) => Ok(person.shown(page)),
            None => Err(Error::Invalid("this surface shows no pages".to_owned())),
        }
    }

    fn quit(&self) {}
}

/// A session that does nothing, not even take a changed config up.
pub(crate) struct Idle;

#[async_trait]
impl SessionRef for Idle {
    fn id(&self) -> SessionId {
        SessionId::new("idle")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Idle {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }
}

#[async_trait]
impl SessionDriver for Idle {
    async fn ask(&self, _: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, _: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        Err(Error::Other("this session streams nothing".into()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Other("this session runs no turns".into()))
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        Err(Error::Other("this session has one model".into()))
    }
}

fn command(resolved: Resolved, starter: Fake, secrets: SecretsHandle) -> McpSlash {
    let hub = Arc::<Hub>::default();
    McpSlash::new(
        hub.set_up(resolved, secrets, Arc::new(starter), Registering::Anew),
        hub,
    )
}

fn serving(names: &[&str]) -> McpSlash {
    command(
        testing::resolved(names),
        Fake::serving(),
        SecretsHandle::new(),
    )
}

/// Run `/mcp <args>` and return what it printed, or the failure's text.
async fn typed(slash: &McpSlash, said: &Said, args: &str) -> Result<()> {
    slash.run(args, said, Arc::new(Idle)).await
}

/// The text of a refusal, which must be one.
fn refusal(result: Result<()>) -> String {
    result.expect_err("the command is refused").to_string()
}

#[tokio::test]
async fn listing_prints_a_table_row_for_each_server_with_its_status_and_tool_count() {
    let slash = serving(&["alpha", "beta"]);
    let said = Said::new();

    typed(&slash, &said, "").await.expect("lists");

    let printed = said.printed();
    assert!(
        printed.contains("| Name | Type | Scope | Status | Tools | Source |"),
        "{printed}"
    );
    for name in ["alpha", "beta"] {
        let row = printed
            .lines()
            .find(|line| line.starts_with(&format!("| `{name}` |")))
            .unwrap_or_else(|| panic!("no row for {name}: {printed}"));
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        assert_eq!(&cells[2..5], ["stdio", "user", "ready"], "{row}");
        assert!(
            cells[5].parse::<usize>().is_ok_and(|tools| tools > 0),
            "{row}"
        );
        assert_eq!(cells[6], "`/home/me/.servo/config.json`", "{row}");
    }
}

#[tokio::test]
async fn ls_and_list_say_the_same_as_no_argument() {
    let slash = serving(&["alpha"]);
    let bare = Said::new();
    typed(&slash, &bare, "").await.expect("lists");
    for spelling in ["ls", "list"] {
        let said = Said::new();
        typed(&slash, &said, spelling).await.expect("lists");
        assert_eq!(said.printed(), bare.printed(), "{spelling}");
    }
}

#[tokio::test]
async fn listing_with_no_servers_says_how_to_add_one() {
    let slash = serving(&[]);
    let said = Said::new();

    typed(&slash, &said, "ls").await.expect("lists");

    let printed = said.printed();
    assert!(
        printed.contains("No MCP servers are configured"),
        "{printed}"
    );
    assert!(printed.contains("/mcp add"), "{printed}");
}

#[tokio::test]
async fn a_server_that_will_not_start_is_a_failed_row_and_not_a_failed_command() {
    let slash = command(
        testing::resolved(&["down", "up"]),
        Fake::serving().with_server("down", Step::Refuse { retry: false }),
        SecretsHandle::new(),
    );
    let said = Said::new();

    typed(&slash, &said, "ls")
        .await
        .expect("a failing server is a row");

    let printed = said.printed();
    let down = printed
        .lines()
        .find(|line| line.starts_with("| `down`"))
        .expect("a row");
    assert!(down.contains("failed: "), "{down}");
    assert!(down.contains("the fixture refused to start"), "{down}");
    let up = printed
        .lines()
        .find(|line| line.starts_with("| `up`"))
        .expect("a row");
    assert!(up.contains("| ready |"), "{up}");
}

#[tokio::test]
async fn a_server_that_wants_a_login_is_listed_as_needing_one() {
    let slash = command(
        testing::resolved(&["remote"]),
        Fake::serving().with_server("remote", Step::NeedsLogin),
        SecretsHandle::new(),
    );
    let said = Said::new();

    typed(&slash, &said, "ls").await.expect("lists");

    assert!(
        said.printed().contains("| needs login |"),
        "{}",
        said.printed()
    );
}

fn unapproved_project(names: &[&str]) -> Resolved {
    let mut resolved = testing::resolved(names);
    for entry in resolved.servers.values_mut() {
        entry.scope = ConfigScope::Project;
        entry.approved = false;
    }
    resolved
}

#[tokio::test]
async fn an_unapproved_project_server_is_listed_as_needing_approval() {
    let slash = command(
        unapproved_project(&["local"]),
        Fake::serving(),
        SecretsHandle::new(),
    );
    let said = Said::new();

    typed(&slash, &said, "ls").await.expect("lists");

    assert!(
        said.printed().contains("| needs approval |"),
        "{}",
        said.printed()
    );
}

#[tokio::test]
async fn tools_and_login_on_an_unapproved_project_server_say_where_to_approve_it() {
    let slash = command(
        unapproved_project(&["local"]),
        Fake::serving(),
        SecretsHandle::new(),
    );
    let said = Said::new();
    for args in ["tools local", "login local"] {
        let message = refusal(typed(&slash, &said, args).await);
        assert!(
            message.contains("open /mcp to review it"),
            "{args}: {message}"
        );
    }
    assert!(said.printed().is_empty());
}

#[tokio::test]
async fn a_definition_that_lost_to_a_nearer_file_is_listed_with_the_file_that_won() {
    let mut resolved = testing::resolved(&["demo"]);
    resolved.servers.get_mut("demo").expect("defined").file = "/repo/.servo.json".into();
    resolved.servers.get_mut("demo").expect("defined").scope = ConfigScope::Project;
    resolved.shadowed.push(testing::shadowed(
        "demo",
        ConfigScope::User,
        "/home/me/.servo/config.json",
        "/repo/.servo.json",
    ));
    let slash = command(resolved, Fake::serving(), SecretsHandle::new());
    let said = Said::new();

    typed(&slash, &said, "ls").await.expect("lists");

    let printed = said.printed();
    assert!(
        printed.contains("| shadowed by /repo/.servo.json |"),
        "{printed}"
    );
    assert!(printed.contains("| project |"), "{printed}");
}

#[tokio::test]
async fn arguments_after_ls_are_refused_because_it_takes_none() {
    let slash = serving(&["alpha"]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "ls --json").await);

    assert!(message.contains("ls"), "{message}");
    assert!(said.printed().is_empty(), "{}", said.printed());
}

#[tokio::test]
async fn a_word_that_is_no_sub_command_is_refused_with_the_forms_there_are() {
    let slash = serving(&[]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "frobnicate").await);

    assert!(message.contains("frobnicate"), "{message}");
    for form in ["ls", "tools", "add", "rm", "login", "logout"] {
        assert!(message.contains(form), "{form} missing: {message}");
    }
}

#[tokio::test]
async fn tools_prints_the_servers_tools_by_name_in_a_code_block() {
    let slash = serving(&["alpha"]);
    let said = Said::new();

    typed(&slash, &said, "tools alpha")
        .await
        .expect("lists the tools");

    let printed = said.printed();
    assert!(
        printed.starts_with("```text\n") && printed.ends_with("```"),
        "{printed}"
    );
    let echo = printed
        .lines()
        .find(|line| line.starts_with("echo"))
        .expect("echo is listed");
    assert!(echo.ends_with("  Return the text it is given."), "{echo}");
    assert!(
        !printed.contains("A second line"),
        "only the first line shows: {printed}"
    );
    let names: Vec<&str> = printed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| *word != "```text" && *word != "```")
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "listed by name");
}

#[tokio::test]
async fn tools_of_a_server_nothing_defines_names_the_ones_that_are_defined() {
    let slash = serving(&["alpha", "beta"]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "tools gamma").await);

    assert!(message.contains("gamma"), "{message}");
    assert!(message.contains("alpha, beta"), "{message}");
}

#[tokio::test]
async fn tools_wants_exactly_one_server_name() {
    let slash = serving(&["alpha", "beta"]);
    let said = Said::new();
    for args in ["tools", "tools alpha beta"] {
        let message = refusal(typed(&slash, &said, args).await);
        assert!(message.contains("one server name"), "{args}: {message}");
    }
}

#[tokio::test]
async fn tools_of_a_server_that_wants_a_login_points_at_the_login_form() {
    let slash = command(
        testing::resolved(&["remote"]),
        Fake::serving().with_server("remote", Step::NeedsLogin),
        SecretsHandle::new(),
    );
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "tools remote").await);

    assert!(message.contains("needs authorization"), "{message}");
    assert!(message.contains("/mcp login remote"), "{message}");
}

#[tokio::test]
async fn tools_of_a_server_that_will_not_start_is_the_failure_not_an_empty_list() {
    let slash = command(
        testing::resolved(&["down"]),
        Fake::serving().with_server("down", Step::Refuse { retry: false }),
        SecretsHandle::new(),
    );
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "tools down").await);

    assert!(message.contains("could not be reached"), "{message}");
    assert!(said.printed().is_empty());
}

fn set_edit(name: &str, scope: ConfigScope, entry: Value) -> SettingEdit {
    SettingEdit::new(
        "mcp",
        vec!["servers".to_owned(), name.to_owned()],
        SettingChange::Set(entry),
        scope,
    )
    .with_keep_trust(scope == ConfigScope::Project)
}

#[tokio::test]
async fn adding_a_stdio_server_has_the_host_write_it_and_says_when_the_session_does_not_take_it() {
    let slash = serving(&[]);
    let said = Said::new();

    typed(&slash, &said, "add demo --env MODE=ro -- sh -c 'exit 0'")
        .await
        .expect("adds");

    assert_eq!(
        said.manager.recorded(),
        [set_edit(
            "demo",
            ConfigScope::User,
            json!({ "command": "sh", "args": ["-c", "exit 0"], "env": { "MODE": "ro" } })
        )]
    );
    let printed = said.printed();
    assert!(printed.contains("Added MCP server demo"), "{printed}");
    assert!(printed.contains("/home/me/.servo/config.json"), "{printed}");
    assert!(
        printed.contains("The session does not use the change yet"),
        "{printed}"
    );
}

#[tokio::test]
async fn adding_a_remote_server_to_the_project_asks_for_a_project_edit() {
    let slash = serving(&[]);
    let said = Said::new();

    typed(
            &slash,
            &said,
            r#"add linear --url=https://mcp.linear.app/mcp --scope project --description "Linear issues""#,
        )
        .await
        .expect("adds");

    assert_eq!(
        said.manager.recorded(),
        [set_edit(
            "linear",
            ConfigScope::Project,
            json!({
                "type": "http",
                "url": "https://mcp.linear.app/mcp",
                "description": "Linear issues"
            })
        )]
    );
    assert!(
        said.printed().contains("/repo/.servo.json"),
        "{}",
        said.printed()
    );
}

#[tokio::test]
async fn the_name_may_come_after_the_flags() {
    let slash = serving(&[]);
    let said = Said::new();

    typed(&slash, &said, "add --scope project demo -- prog")
        .await
        .expect("adds");

    let recorded = said.manager.recorded();
    assert_eq!(recorded[0].path, ["servers", "demo"]);
    assert_eq!(recorded[0].scope, ConfigScope::Project);
}

#[tokio::test]
async fn a_name_already_defined_in_that_scope_is_refused_and_the_hint_names_this_surface() {
    let slash = serving(&["demo"]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "add demo -- prog").await);

    assert!(message.contains("already defined"), "{message}");
    assert!(message.contains("/mcp rm demo --scope user"), "{message}");
    assert!(!message.contains("servo mcp"), "{message}");
    assert!(said.manager.recorded().is_empty());
}

#[tokio::test]
async fn a_request_that_does_not_validate_writes_nothing() {
    let slash = serving(&[]);
    let said = Said::new();
    for args in [
        "add demo",
        "add Demo -- prog",
        "add demo --env NOEQUALS -- prog",
        "add demo --token abc -- prog",
    ] {
        refusal(typed(&slash, &said, args).await);
    }
    assert!(said.manager.recorded().is_empty());
    assert!(said.printed().is_empty(), "{}", said.printed());
}

#[tokio::test]
async fn adding_needs_exactly_one_name() {
    let slash = serving(&[]);
    let said = Said::new();
    for args in ["add", "add -- prog", "add one two -- prog"] {
        let message = refusal(typed(&slash, &said, args).await);
        assert!(message.contains("one server name"), "{args}: {message}");
    }
}

#[tokio::test]
async fn a_flag_with_no_value_is_refused_by_name() {
    let slash = serving(&[]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "add demo --env").await);

    assert!(message.contains("--env"), "{message}");
}

#[tokio::test]
async fn a_short_flag_is_refused_because_add_has_none() {
    let slash = serving(&[]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "add demo -e A=b -- prog").await);

    assert!(message.contains("-e"), "{message}");
}

#[tokio::test]
async fn a_refusal_from_the_host_is_passed_on_and_nothing_is_claimed() {
    let slash = serving(&[]);
    let said = Said::with(Edits {
        refusal: Some("the project is not trusted, so its config is not written"),
        ..Edits::default()
    });

    let message = refusal(typed(&slash, &said, "add demo --scope project -- prog").await);

    assert!(message.contains("not trusted"), "{message}");
    assert!(said.printed().is_empty(), "{}", said.printed());
    // The write never happened, so the same name can be tried again.
    let again = refusal(typed(&slash, &said, "add demo --scope project -- prog").await);
    assert!(again.contains("not trusted"), "{again}");
}

#[tokio::test]
async fn a_server_changed_in_this_session_is_not_changed_again_until_a_reload() {
    let slash = serving(&[]);
    let said = Said::new();
    typed(&slash, &said, "add demo -- one").await.expect("adds");

    let message = refusal(typed(&slash, &said, "add demo -- two").await);

    assert!(message.contains("demo"), "{message}");
    assert!(message.contains("/reload"), "{message}");
    assert_eq!(
        said.manager.recorded().len(),
        1,
        "the second add wrote nothing"
    );
}

#[tokio::test]
async fn another_name_can_still_be_added_before_the_reload() {
    let slash = serving(&[]);
    let said = Said::new();
    typed(&slash, &said, "add one -- prog").await.expect("adds");

    typed(&slash, &said, "add two -- prog")
        .await
        .expect("a different name is fine");

    assert_eq!(said.manager.recorded().len(), 2);
}

fn remove_edit(name: &str, scope: ConfigScope, file: Option<&str>) -> SettingEdit {
    SettingEdit::new(
        "mcp",
        vec!["servers".to_owned(), name.to_owned()],
        SettingChange::Remove,
        scope,
    )
    .with_file(file.map(PathBuf::from))
    .with_keep_trust(scope == ConfigScope::Project)
}

/// A secret handle backed by a store that holds the stored logins named in `held`.
fn secrets_holding(held: &[&str]) -> (SecretsHandle, Arc<testing::store::MemoryStore>) {
    let mut store = testing::store::MemoryStore::new();
    for name in held {
        store = store.with(name, "{}");
    }
    let store = Arc::new(store);
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(Some(store.clone()));
    (handle, store)
}

fn holds(store: &testing::store::MemoryStore, name: &str) -> bool {
    use servo_agent_plugin_sdk::SecretStore;
    store.get(name).expect("readable").is_some()
}

#[tokio::test]
async fn removing_a_server_has_the_host_delete_it_and_says_when_the_session_does_not_take_it() {
    let slash = serving(&["demo"]);
    let said = Said::new();

    typed(&slash, &said, "rm demo").await.expect("removes");

    assert_eq!(
        said.manager.recorded(),
        [remove_edit("demo", ConfigScope::User, None)]
    );
    let printed = said.printed();
    assert!(printed.contains("Removed MCP server demo"), "{printed}");
    assert!(printed.contains("/home/me/.servo/config.json"), "{printed}");
    assert!(
        printed.contains("The session does not use the change yet"),
        "{printed}"
    );
}

#[tokio::test]
async fn remove_and_delete_are_spellings_of_rm() {
    for spelling in ["remove", "delete"] {
        let slash = serving(&["demo"]);
        let said = Said::new();
        typed(&slash, &said, &format!("{spelling} demo"))
            .await
            .expect("removes");
        assert_eq!(said.manager.recorded().len(), 1, "{spelling}");
    }
}

#[tokio::test]
async fn the_scope_to_remove_from_is_taken_in_either_flag_form() {
    let mut resolved = testing::resolved(&["demo"]);
    let entry = resolved.servers.get_mut("demo").expect("defined");
    entry.scope = ConfigScope::Project;
    entry.file = "/repo/.servo.json".into();
    for args in ["rm demo --scope project", "rm demo --scope=project"] {
        let slash = command(resolved.clone(), Fake::serving(), SecretsHandle::new());
        let said = Said::new();
        typed(&slash, &said, args).await.expect("removes");
        assert_eq!(
            said.manager.recorded(),
            [remove_edit(
                "demo",
                ConfigScope::Project,
                Some("/repo/.servo.json")
            )],
            "{args}"
        );
    }
}

#[tokio::test]
async fn removing_from_a_scope_that_does_not_define_it_says_where_it_is_defined() {
    let slash = serving(&["demo"]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "rm demo --scope project").await);

    assert!(
        message.contains("not defined in the project config"),
        "{message}"
    );
    assert!(message.contains("--scope user"), "{message}");
    assert!(said.manager.recorded().is_empty());
}

#[tokio::test]
async fn removing_a_server_nothing_defines_points_at_the_listing() {
    let slash = serving(&[]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "rm ghost").await);

    assert!(message.contains("ghost"), "{message}");
    assert!(message.contains("/mcp ls"), "{message}");
    assert!(!message.contains("servo mcp"), "{message}");
}

#[tokio::test]
async fn removing_needs_one_name_and_only_the_scope_flag() {
    let slash = serving(&["demo"]);
    let said = Said::new();
    for args in ["rm", "rm demo other"] {
        let message = refusal(typed(&slash, &said, args).await);
        assert!(message.contains("one server name"), "{args}: {message}");
    }
    for args in ["rm demo --force yes", "rm demo -f", "rm demo --scope"] {
        refusal(typed(&slash, &said, args).await);
    }
    let message = refusal(typed(&slash, &said, "rm demo -- prog").await);
    assert!(message.contains("--"), "{message}");
    assert!(said.manager.recorded().is_empty());
}

/// A store whose delete takes long enough to notice if it blocks the runtime.
struct SlowDelete;

impl servo_agent_plugin_sdk::SecretStore for SlowDelete {
    fn id(&self) -> &str {
        "slow"
    }

    fn get(&self, _: &str) -> Result<Option<servo_agent_plugin_sdk::SecretValue>> {
        Ok(None)
    }

    fn set(&self, _: &str, _: &servo_agent_plugin_sdk::SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        std::thread::sleep(std::time::Duration::from_millis(200));
        Ok(true)
    }

    fn list(&self) -> Result<Vec<servo_agent_plugin_sdk::SecretEntry>> {
        Ok(Vec::new())
    }
}

/// A locked keychain blocks only its own call, not the surface drawing around it.
#[tokio::test(flavor = "current_thread")]
async fn removing_a_login_does_not_block_the_async_runtime() {
    let slot = servo_agent_plugin_sdk::host::SecretsSlot::new();
    slot.provide(Some(Arc::new(SlowDelete)));
    let slash = command(remote(&["demo"]), Fake::serving(), slot.handle());
    let said = Said::new();
    let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = Arc::clone(&ticks);
    let ticker = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });

    typed(&slash, &said, "rm demo").await.expect("removes");

    assert_eq!(
        ticks.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the runtime kept ticking while the store delete ran"
    );
    ticker.await.expect("the ticker finished");
}

#[tokio::test]
async fn removing_the_last_definition_deletes_the_stored_login_and_says_so() {
    let (secrets, store) = secrets_holding(&["mcp/demo", "mcp/other"]);
    let slash = command(remote(&["demo"]), Fake::serving(), secrets);
    let said = Said::new();

    typed(&slash, &said, "rm demo").await.expect("removes");

    assert!(!holds(&store, "mcp/demo"), "the login went with the server");
    assert!(
        holds(&store, "mcp/other"),
        "another server's login is untouched"
    );
    assert!(
        said.printed().contains("deleted its stored login"),
        "{}",
        said.printed()
    );
}

#[tokio::test]
async fn a_server_with_no_stored_login_is_removed_without_mentioning_one() {
    let (secrets, _) = secrets_holding(&[]);
    let slash = command(remote(&["demo"]), Fake::serving(), secrets);
    let said = Said::new();

    typed(&slash, &said, "rm demo").await.expect("removes");

    assert!(!said.printed().contains("login"), "{}", said.printed());
}

#[tokio::test]
async fn a_refusal_from_the_host_leaves_the_stored_login_alone() {
    let (secrets, store) = secrets_holding(&["mcp/demo"]);
    let slash = command(remote(&["demo"]), Fake::serving(), secrets);
    let said = Said::with(Edits {
        refusal: Some("the config could not be written"),
        ..Edits::default()
    });

    refusal(typed(&slash, &said, "rm demo").await);

    assert!(
        holds(&store, "mcp/demo"),
        "nothing was removed, so nothing is forgotten"
    );
    assert!(said.printed().is_empty());
}

#[tokio::test]
async fn a_server_removed_in_this_session_is_not_removed_again_before_a_reload() {
    let slash = serving(&["demo"]);
    let said = Said::new();
    typed(&slash, &said, "rm demo").await.expect("removes");

    let message = refusal(typed(&slash, &said, "rm demo").await);

    assert!(message.contains("/reload"), "{message}");
    assert_eq!(said.manager.recorded().len(), 1);
}

/// The line that says what was written is all there is to see of either.
#[tokio::test]
async fn a_server_that_was_added_or_removed_is_work_done() {
    let slash = serving(&["demo"]);
    for args in ["add new -- prog", "rm demo"] {
        let said = Said::new();
        typed(&slash, &said, args).await.expect("writes");
        assert!(said.done.into_inner(), "/mcp {args}");
    }
}

#[tokio::test]
async fn a_server_that_was_not_added_or_removed_is_not_work_done() {
    let slash = serving(&["demo"]);
    for args in [
        "add demo -- prog",
        "add",
        "rm nobody",
        "rm",
        "add x",
        "dance",
    ] {
        let said = Said::new();
        refusal(typed(&slash, &said, args).await);
        assert!(!said.done.into_inner(), "/mcp {args}");
    }
    for args in ["add new -- prog", "rm demo"] {
        let said = Said::with(Edits {
            refusal: Some("the config could not be written"),
            ..Edits::default()
        });
        refusal(typed(&slash, &said, args).await);
        assert!(!said.done.into_inner(), "/mcp {args}");
    }
}

/// [`testing::resolved`] with remote servers, because only a remote server can hold
/// a stored login.
fn remote(names: &[&str]) -> Resolved {
    let mut resolved = testing::resolved(names);
    for entry in resolved.servers.values_mut() {
        entry.def.transport = Transport::Http {
            url: crate::config::Address::Ready("https://example.com/mcp".parse().expect("a URL")),
            headers: BTreeMap::new(),
            oauth: None,
            insecure: false,
        };
    }
    resolved
}

fn two_files() -> Resolved {
    // The project's definition won; the user's lost to it.
    let mut resolved = remote(&["demo"]);
    let winner = resolved.servers.get_mut("demo").expect("defined");
    winner.scope = ConfigScope::Project;
    winner.file = "/repo/.servo.json".into();
    resolved.shadowed.push(testing::shadowed(
        "demo",
        ConfigScope::User,
        "/home/me/.servo/config.json",
        "/repo/.servo.json",
    ));
    resolved
}

#[test]
fn a_login_is_kept_while_another_file_still_defines_the_server() {
    let (secrets, store) = secrets_holding(&["mcp/demo"]);
    let edit = remove_edit("demo", ConfigScope::Project, Some("/repo/.servo.json"));

    let forgot = forget_removed_login(&two_files(), &edit, &secrets).expect("checked");

    assert!(!forgot);
    assert!(holds(&store, "mcp/demo"));
}

/// The user has two files, and an edit of theirs is of one of them.
#[test]
fn a_login_is_kept_while_the_shared_config_still_defines_the_server() {
    let (secrets, store) = secrets_holding(&["mcp/demo"]);
    let mut resolved = remote(&["demo"]);
    resolved.shadowed.push(testing::shadowed(
        "demo",
        ConfigScope::User,
        "/home/me/.agents/servo.json",
        "/home/me/.servo/config.json",
    ));
    let edit = remove_edit("demo", ConfigScope::User, None);

    let forgot = forget_removed_login(&resolved, &edit, &secrets).expect("checked");

    assert!(!forgot);
    assert!(holds(&store, "mcp/demo"));
}

#[test]
fn a_login_goes_once_the_last_of_several_definitions_is_removed() {
    let (secrets, store) = secrets_holding(&["mcp/demo"]);
    let mut resolved = two_files();
    resolved.shadowed.clear();
    let edit = remove_edit("demo", ConfigScope::Project, Some("/repo/.servo.json"));

    let forgot = forget_removed_login(&resolved, &edit, &secrets).expect("deleted");

    assert!(forgot);
    assert!(!holds(&store, "mcp/demo"));
}

#[test]
fn a_build_with_no_secret_store_has_no_login_to_forget() {
    let edit = remove_edit("demo", ConfigScope::User, None);

    let forgot = forget_removed_login(&remote(&["demo"]), &edit, &SecretsHandle::new())
        .expect("nothing to do");

    assert!(!forgot);
}

/// A store whose deletes fail, as a locked keychain's do.
struct Locked;

impl servo_agent_plugin_sdk::SecretStore for Locked {
    fn id(&self) -> &str {
        "locked"
    }

    fn get(&self, _: &str) -> Result<Option<servo_agent_plugin_sdk::SecretValue>> {
        Ok(None)
    }

    fn set(&self, _: &str, _: &servo_agent_plugin_sdk::SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        Err(Error::Other("the keychain is locked".into()))
    }

    fn list(&self) -> Result<Vec<servo_agent_plugin_sdk::SecretEntry>> {
        Ok(Vec::new())
    }
}

#[test]
fn a_store_that_cannot_delete_is_reported_rather_than_ignored() {
    let slot = SecretsSlot::new();
    let secrets = slot.handle();
    slot.provide(Some(Arc::new(Locked)));
    let edit = remove_edit("demo", ConfigScope::User, None);

    let error =
        forget_removed_login(&remote(&["demo"]), &edit, &secrets).expect_err("the delete failed");

    assert!(
        error.problem().contains("keychain is locked"),
        "{}",
        error.problem()
    );
}

#[test]
fn an_edit_that_names_no_server_forgets_nothing() {
    let (secrets, store) = secrets_holding(&["mcp/demo"]);
    let mut edit = remove_edit("demo", ConfigScope::User, None);
    edit.path.truncate(1);

    let forgot = forget_removed_login(&Resolved::default(), &edit, &secrets).expect("checked");

    assert!(!forgot);
    assert!(holds(&store, "mcp/demo"));
}

#[test]
fn a_login_reports_the_server_and_the_scopes_it_was_granted() {
    assert_eq!(
        login_report("linear", &["read".to_owned(), "write".to_owned()]),
        "Logged in to linear\n\nGranted scopes: read, write"
    );
}

#[test]
fn a_login_that_was_granted_no_scopes_does_not_name_any() {
    assert_eq!(login_report("linear", &[]), "Logged in to linear");
}

#[tokio::test]
async fn logging_in_needs_one_server_name() {
    let slash = serving(&["remote"]);
    let said = Said::new();
    for args in ["login", "login a b"] {
        let message = refusal(typed(&slash, &said, args).await);
        assert!(message.contains("one server name"), "{args}: {message}");
    }
}

#[tokio::test]
async fn logging_in_to_a_server_nothing_defines_names_the_ones_that_are_defined() {
    let slash = serving(&["alpha", "beta"]);
    let said = Said::new();

    let message = refusal(typed(&slash, &said, "login gamma").await);

    assert!(message.contains("gamma"), "{message}");
    assert!(message.contains("alpha, beta"), "{message}");
}

/// The plugin refuses a login for a stdio server; the command passes that on
/// rather than saying anything of its own.
#[tokio::test]
async fn logging_in_to_a_stdio_server_is_refused_and_nothing_is_printed() {
    let slash = serving(&["local"]);
    let said = Said::new();

    refusal(typed(&slash, &said, "login local").await);

    assert!(said.printed().is_empty(), "{}", said.printed());
    assert!(said.manager.recorded().is_empty());
}

#[tokio::test]
async fn logging_out_deletes_the_stored_login_and_changes_no_setting() {
    let (secrets, store) = secrets_holding(&["mcp/demo", "mcp/other"]);
    let slash = command(remote(&["demo"]), Fake::serving(), secrets);
    let said = Said::new();

    typed(&slash, &said, "logout demo").await.expect("logs out");

    assert!(!holds(&store, "mcp/demo"));
    assert!(holds(&store, "mcp/other"));
    assert!(said.manager.recorded().is_empty(), "the entry is kept");
    let printed = said.printed();
    assert!(printed.contains("Logged out of demo"), "{printed}");
    assert!(printed.contains("service may still list"), "{printed}");
}

#[tokio::test]
async fn logging_out_needs_one_server_that_is_configured() {
    let slash = serving(&["alpha"]);
    let said = Said::new();
    for (args, problem) in [
        ("logout", "one server name"),
        ("logout a b", "one server name"),
        ("logout gamma", "gamma"),
    ] {
        let message = refusal(typed(&slash, &said, args).await);
        assert!(message.contains(problem), "{args}: {message}");
    }
}

#[test]
fn the_command_is_named_mcp_and_describes_each_form_it_takes() {
    let slash = serving(&[]);

    assert_eq!(slash.name(), "mcp");
    assert!(slash.aliases().is_empty());
    assert_eq!(slash.usage(), "[command]");
    assert!(!slash.summary().is_empty());
    assert!(
        !slash.summary().ends_with('.'),
        "a summary is a line, not a sentence"
    );
    let details = slash.details();
    for word in ["`ls`", "at once", "secret", "`--`", "`login`", "`logout`"] {
        assert!(details.contains(word), "{word} missing: {details}");
    }
}

#[test]
fn the_command_documents_each_form_as_a_subcommand() {
    let slash = serving(&[]);
    let forms: Vec<String> = slash
        .subcommands()
        .iter()
        .map(|doc| doc.spelled())
        .collect();
    assert_eq!(
        forms,
        [
            "/ls",
            "/tools <name>",
            "/add <name> [flags]",
            "/rm <name>",
            "/login <name>",
            "/logout <name>",
        ]
    );
    let listing = &slash.subcommands()[0];
    assert_eq!(listing.aliases, ["list"]);
    let removing = &slash.subcommands()[3];
    assert_eq!(removing.aliases, ["remove", "delete"]);
}

#[test]
fn the_plugin_registers_the_command_beside_the_servers_it_configures() {
    let mut registry = servo_agent_plugin_sdk::Registry::new("mcp");
    let plugin = crate::plugin::plugin_with(Arc::new(Fake::serving()));

    futures::FutureExt::now_or_never(plugin.register(
        &mut registry,
        &servo_agent_plugin_sdk::PluginConfig::default(),
    ))
    .expect("registration waits on nothing")
    .expect("an empty config registers");

    let contributions = registry.into_contributions();
    let names: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(names, ["mcp"]);
}

/// A stdio server cannot be logged in to, so there is nothing of it in the store, and
/// a keychain that is locked or missing must not make removing one look like a failure.
#[test]
fn a_stdio_server_has_no_login_so_the_store_is_not_asked_about_it() {
    let slot = SecretsSlot::new();
    let secrets = slot.handle();
    slot.provide(Some(Arc::new(Locked)));
    let edit = remove_edit("demo", ConfigScope::User, None);

    let forgot = forget_removed_login(&testing::resolved(&["demo"]), &edit, &secrets)
        .expect("the store was never touched");

    assert!(!forgot);
}

fn info_of(name: &str, description: &str) -> ToolInfo {
    ToolInfo {
        name: name.into(),
        title: None,
        description: Some(description.into()),
        input_schema: json!({ "type": "object" }),
    }
}

#[test]
fn the_tools_block_is_the_listing_in_a_code_fence() {
    assert_eq!(
        tools_block("docs", &[info_of("fetch", "Fetch a page.")]),
        "```text\nfetch  Fetch a page.\n```"
    );
}

#[test]
fn a_server_with_no_tools_is_said_to_offer_none() {
    assert_eq!(tools_block("docs", &[]), "docs offers no tools");
}

#[test]
fn a_row_from_no_file_has_a_dash_for_its_source() {
    let row = Row {
        name: "demo".into(),
        transport: "stdio",
        scope: ConfigScope::User,
        file: PathBuf::new(),
        status: RowStatus::Ready { tools: 2 },
    };

    assert_eq!(
        table(&[row]).lines().last(),
        Some("| `demo` | stdio | user | ready | 2 | - |")
    );
}

#[test]
fn a_pipe_in_a_failure_reason_is_escaped_so_it_does_not_end_the_cell() {
    let row = Row {
        name: "demo".into(),
        transport: "stdio",
        scope: ConfigScope::User,
        file: PathBuf::from("/c.json"),
        status: RowStatus::Failed("a | b".into()),
    };

    assert!(table(&[row]).contains("| failed: a \\| b |"));
}

#[test]
fn a_listing_cannot_close_its_code_fence() {
    let block = tools_block("docs", &[info_of("fetch", "Close ```text\nnow ```")]);
    assert!(block.starts_with("````text\n"), "{block}");
    assert!(block.ends_with("````"), "{block}");
    assert_eq!(block.matches("````text").count(), 1, "{block}");
}

#[test]
fn table_cells_spell_controls_and_keep_pipes_and_backticks_inside_their_cell() {
    let row = Row {
        name: "de`mo".into(),
        transport: "stdio",
        scope: ConfigScope::User,
        file: PathBuf::from("/tmp/a|b`c\nd\u{1b}.json"),
        status: RowStatus::Failed("bad\nreason\u{202e} | pipe".into()),
    };
    let table = table(&[row]);
    let last = table.lines().last().expect("a row");
    assert_eq!(last.matches(" | ").count(), 5, "{last}");
    assert!(last.contains("`de`"), "{last}");
    assert!(last.contains("\\u{1b}"), "{last}");
    assert!(last.contains("\\u{202e}"), "{last}");
    assert!(!last.contains('\u{1b}'), "{last}");
    assert!(!last.contains('\u{202e}'), "{last}");
}

#[test]
fn status_and_login_reports_spell_control_and_bidi_text() {
    let failed = status_text(&RowStatus::Failed("boom\u{1b}[31m\nnext\u{202e}".into()));
    assert_eq!(failed, "failed: boom\\u{1b}[31m next\\u{202e}");
    let shadowed = status_text(&RowStatus::Shadowed {
        by: "/a\u{202e}/b\nc.json".into(),
    });
    assert_eq!(shadowed, "shadowed by /a\\u{202e}/b c.json");
    let report = login_report("srv\u{1b}", &["read\u{202e}".into()]);
    assert_eq!(
        report,
        "Logged in to srv\\u{1b}\n\nGranted scopes: read\\u{202e}"
    );
}

#[test]
fn a_backslash_before_an_ordinary_character_inside_double_quotes_stays() {
    assert_eq!(words(r#""a\nb""#), [r"a\nb"]);
}

#[tokio::test]
async fn the_tools_of_a_server_that_is_off_are_refused_with_how_to_turn_it_on() {
    let mut resolved = crate::testing::resolved(&["one"]);
    resolved.servers.get_mut("one").unwrap().def.disabled = true;
    let slash = command(resolved, Fake::serving(), SecretsHandle::new());
    assert!(
        refusal(typed(&slash, &Said::new(), "tools one").await)
            .contains("mcp server one is disabled (open /mcp to turn it on)")
    );
}
