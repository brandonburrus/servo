use async_trait::async_trait;
use servo_agent_sdk::{SwitchTo, Switched};
use std::sync::Mutex;

use futures::StreamExt as _;
use servo_agent_sdk::{
    ChildSpec, ConfigAdmin, ConfigApply, ConfigChange, ConfigEntry, EndReason, EventStream,
    HistoryPage, ModelInfo, Moment, SessionSurfaces, Sessions, Spawned, StorageAdmin,
    StorageReport, ThemeAdmin, TrimReport, TrimRequest, TurnOutcome, Warning, WatchFrom, Watched,
};
use servo_agent_sdk::{SessionDriver, SessionOps, SessionRef};
use servo_agent_sdk::{SessionId, SessionMeta, SessionSnapshot, TurnId, TurnReason};

use super::testing::shipped;
use super::*;
use crate::keymap::ALT;
use crate::surface::named;
use servo_agent_sdk::{CreateOpts, ResumeOpts, ResumeTarget};

/// A session that is either mid-turn forever or idle the moment it is asked.
///
/// Busy is "`wait_idle` is pending", which is the question `running` asks and
/// the one a startup hook turn answers the same way: the turn has started as
/// far as the session is concerned, whether or not `turn.started` is logged.
#[derive(Debug, Default)]
struct Fake {
    busy: bool,
    /// Whether a turn has finished, which is what there is to come back to.
    finished: bool,
    /// The directory the session says it works in.
    cwd: Option<std::path::PathBuf>,
}

impl Fake {
    fn ready() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// An idle session with a turn behind it, so there is something to come back to.
    fn worked() -> Arc<Self> {
        Arc::new(Self {
            finished: true,
            ..Self::default()
        })
    }

    fn mid_turn() -> Arc<Self> {
        Arc::new(Self {
            busy: true,
            ..Self::default()
        })
    }

    /// A session that works in `dir`.
    fn working_in(dir: &str) -> Arc<Self> {
        Arc::new(Self {
            cwd: Some(dir.into()),
            ..Self::default()
        })
    }
}

#[async_trait]
impl SessionRef for Fake {
    fn id(&self) -> SessionId {
        SessionId::new("fake")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn cwd(&self) -> Option<std::path::PathBuf> {
        self.cwd.clone()
    }
}

#[async_trait]
impl SessionOps for Fake {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }
}

#[async_trait]
impl SessionDriver for Fake {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, _input: servo_agent_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Ok(futures::stream::empty().boxed())
    }

    async fn watch(&self, _from: WatchFrom) -> Result<Watched> {
        let page = HistoryPage::new(Vec::new(), self.finished);
        let moment = Moment::new(page, u64::from(self.finished));
        Ok(Watched::new(moment, futures::stream::empty().boxed()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(Error::Other("nothing here reads all of a session".into()))
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        if self.busy {
            return std::future::pending().await;
        }
        Ok(TurnOutcome::new(
            TurnId::new("turn"),
            TurnReason::Completed,
            "",
        ))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Other("this session takes no model".into()))
    }
}

/// A manager nothing here reaches.
struct NoManager;

#[async_trait]
impl Sessions for NoManager {
    async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
        Ok(servo_agent_sdk::Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for NoManager {}

/// A manager that hands back what a test told it to, and remembers what it
/// was asked for: which directory a session was started in, and which one was
/// asked to come back.
struct Manager {
    opened: Mutex<Option<Answer>>,
    listing: Mutex<servo_agent_sdk::Listing>,
    created: Mutex<Vec<CreateOpts>>,
    resumed: Mutex<Vec<ResumeTarget>>,
}

/// What a manager's next call hands back.
enum Answer {
    Opens(Arc<dyn SessionHandle>, Vec<Warning>),
    Fails(Error),
}

impl Manager {
    /// A manager that opens the session `Fake` stands for, saying `warnings`
    /// about it on the way.
    fn opening(warnings: &[&str]) -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Opens(
                Fake::ready(),
                warnings
                    .iter()
                    .map(|said| Warning::new(*said, "resolve the reported condition and try again"))
                    .collect(),
            ))),
            ..Self::empty()
        }
    }

    /// A manager whose every call fails the same way.
    fn failing(error: Error) -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Fails(error))),
            ..Self::empty()
        }
    }

    /// A manager that has `entries` stored in this directory.
    fn listing(entries: Vec<SessionMeta>, warnings: &[&str]) -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Opens(Fake::ready(), Vec::new()))),
            listing: Mutex::new(
                servo_agent_sdk::Listing::default()
                    .with_entries(entries)
                    .with_warnings(
                        warnings
                            .iter()
                            .map(|said| {
                                Warning::new(*said, "resolve the reported condition and try again")
                            })
                            .collect(),
                    ),
            ),
            ..Self::empty()
        }
    }

    /// A manager with nothing stored, nothing to offer, and no session it
    /// will open.
    fn empty() -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Fails(Error::Other(
                "this manager opens nothing".into(),
            )))),
            listing: Mutex::new(servo_agent_sdk::Listing::default()),
            created: Mutex::new(Vec::new()),
            resumed: Mutex::new(Vec::new()),
        }
    }

    fn created(&self) -> Vec<CreateOpts> {
        self.created
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn resumed(&self) -> Vec<ResumeTarget> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    /// Take the answer this manager was built with, which is spent by the
    /// first call that asks for it.
    fn answer(&self) -> Result<servo_agent_sdk::Opened> {
        match self
            .opened
            .lock()
            .expect("the record is not poisoned")
            .take()
        {
            Some(Answer::Opens(session, warnings)) => {
                Ok(servo_agent_sdk::Opened::new(session).with_warnings(warnings))
            }
            Some(Answer::Fails(error)) => Err(error),
            None => Err(Error::Other("this manager was asked twice".into())),
        }
    }
}

#[async_trait]
impl Sessions for Manager {
    async fn create(&self, opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
        self.created
            .lock()
            .expect("the record is not poisoned")
            .push(opts);
        self.answer()
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .push(opts.target);
        self.answer()
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
        let listing = self.listing.lock().expect("the record is not poisoned");
        Ok(servo_agent_sdk::Listing::default()
            .with_entries(listing.entries.clone())
            .with_warnings(listing.warnings.clone()))
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
}

impl SessionSurfaces for Manager {}

/// One stored session, as the list sees it.
/// A session of the directory the tests run in, which `/resume` reads as its own.
pub(crate) fn meta(id: &str, title: Option<&str>) -> SessionMeta {
    let cwd = std::env::current_dir().expect("the tests run in a directory");
    SessionMeta::new(
        SessionId::new(id),
        cwd.display().to_string(),
        title.map(ToOwned::to_owned),
        "1970-01-01T00:00:00.000Z".to_owned(),
        "1970-01-01T00:00:00.000Z".to_owned(),
        "a/model".to_owned(),
        "a".to_owned(),
        "test".to_owned(),
        None,
        0,
        None,
        servo_agent_sdk::SessionStatus::Idle,
        "0.1.0".to_owned(),
    )
}

/// A surface that only remembers what it was told.
struct Said {
    manager: Arc<dyn Sessions>,
    pick: Option<usize>,
    said: Mutex<Vec<String>>,
    warned: Mutex<Vec<String>>,
    asked: Mutex<Vec<Vec<PickItem>>>,
    switched: Mutex<Vec<String>>,
    quit: Mutex<bool>,
    storage: Option<Arc<Kept>>,
}

impl Said {
    fn new() -> Self {
        Self::over(Arc::new(NoManager))
    }

    fn over(manager: Arc<dyn Sessions>) -> Self {
        Self {
            manager,
            pick: None,
            said: Mutex::new(Vec::new()),
            warned: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
            switched: Mutex::new(Vec::new()),
            quit: Mutex::new(false),
            storage: None,
        }
    }

    /// The same surface, with the person taking row `at` of whatever it is
    /// asked to choose between.
    fn picking(mut self, at: usize) -> Self {
        self.pick = Some(at);
        self
    }

    fn said(&self) -> Vec<String> {
        self.said
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn warned(&self) -> Vec<String> {
        self.warned
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn asked(&self) -> Vec<Vec<PickItem>> {
        self.asked
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn switched(&self) -> Vec<String> {
        self.switched
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn quit(&self) -> bool {
        *self.quit.lock().expect("the record is not poisoned")
    }
}

#[async_trait]
impl FrontendServices for Said {
    fn print(&self, markdown: &str) {
        self.said
            .lock()
            .expect("the record is not poisoned")
            .push(markdown.to_owned());
    }

    fn warn(&self, warning: &Warning) {
        self.warned
            .lock()
            .expect("the record is not poisoned")
            .push(warning.message.clone());
    }

    async fn ask(&self, _question: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        self.asked
            .lock()
            .expect("the record is not poisoned")
            .push(items);
        Ok(self.pick)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.manager.clone()
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        let opened = match to {
            SwitchTo::Stored(stored) => {
                let opts = ResumeOpts::new(ResumeTarget::Id(stored.id), here()?);
                self.manager.resume(opts).await?
            }
            SwitchTo::New(new) => {
                let mut opts = CreateOpts::none();
                opts.cwd = new.cwd;
                opts.worktree = new.worktree;
                self.manager.create(opts).await?
            }
            _ => return Err(Error::Invalid("not a session to open".to_owned())),
        };
        for warning in &opened.warnings {
            self.warn(warning);
        }
        self.switched
            .lock()
            .expect("the record is not poisoned")
            .push(opened.session.id().to_string());
        Ok(Switched::new(opened.session.id()).with_cwd(opened.session.cwd()))
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.storage
            .clone()
            .map(|storage| storage as Arc<dyn StorageAdmin>)
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        crate::surface::listed(&builtins())
    }

    fn quit(&self) {
        *self.quit.lock().expect("the record is not poisoned") = true;
    }
}

/// Every spelling this surface contributes is listed, so `/help` and the
/// routing are one list read twice — and what can be typed can be asked about.
#[test]
fn what_help_lists_is_what_can_be_asked_for() {
    let docs = crate::surface::listed(&shipped());
    let said = listing(docs.clone(), None);
    for doc in &docs {
        assert!(
            said.contains(&format!("`{}`", cell(&doc.spelled()))),
            "{} is not listed: {said}",
            doc.spelled()
        );
        assert!(
            !explained(&docs, &doc.name).contains("There is no command"),
            "/{} explains itself",
            doc.name
        );
        for alias in &doc.aliases {
            assert!(
                said.contains(&format!("`/{alias}`")),
                "`/{alias}` is not listed: {said}"
            );
            assert_eq!(
                explained(&docs, alias),
                explained(&docs, &doc.name),
                "`/{alias}` is another way to say /{}",
                doc.name
            );
        }
    }
}

/// An alias is a spelling of its command, not a command of its own: it is named
/// once, at the end of that command's description, and never counted as a row.
#[test]
fn an_alias_is_named_at_the_end_of_its_commands_line() {
    let commands = shipped();
    let said = listing(crate::surface::listed(&commands), None);
    let quit = said
        .lines()
        .find(|line| line.contains("`/quit`"))
        .expect("the surface can be left");
    assert!(
        quit.ends_with("| Leave the surface (alias: `/exit`, `/q`) |"),
        "the alias comes last: {quit}"
    );
    assert_eq!(
        said.lines().filter(|line| line.contains("`/exit`")).count(),
        1,
        "one line names `/exit`: {said}"
    );
    assert_eq!(
        said.split_once("\n**Shortcuts**\n\n")
            .expect("a shortcuts section")
            .0
            .lines()
            .filter(|line| line.starts_with("| `"))
            .count(),
        commands.len(),
        "one row per command: {said}"
    );
}

/// `/help` is a table with no headers: two columns, a gap between them, and
/// nothing above the first command. The first column is the command as it is
/// typed, arguments included, so the list says what each one takes.
#[test]
fn help_is_a_table_without_headers() {
    let commands = shipped();
    let said = listing(crate::surface::listed(&commands), None);
    let rows: Vec<&str> = said
        .lines()
        .skip_while(|line| *line != "| | |")
        .take(3)
        .collect();
    assert_eq!(rows[0], "| | |", "the header row is empty: {said}");
    assert_eq!(rows[1], "| - | - |", "the delimiter says it is a table");
    assert!(rows[2].starts_with("| `/new` | "), "{:?}", rows[2]);
    assert!(
        said.starts_with("**Slash Commands**\n\n| | |\n| - | - |\n"),
        "{said}"
    );
    assert!(
        said.lines()
            .any(|line| line.starts_with("| `/sessions [title \\| id \\| keep]` | ")),
        "the row says what the command takes: {said}"
    );
    assert!(
        !said.contains(" — "),
        "a cell is the description, not an em dash: {said}"
    );
    assert!(
        !said.contains("not sent to the model"),
        "the table is the list and nothing after it: {said}"
    );
}

/// The listing teaches the common gestures and default keys between the
/// commands and the skills, as a compact list rather than a table.
#[test]
fn help_lists_common_shortcuts_between_commands_and_skills() {
    let mut docs = crate::surface::listed(&builtins());
    docs.push(skill("review", "", "Reviews a pull request"));
    let said = listing(docs, None);
    let commands = said.find("**Slash Commands**").expect("commands");
    let shortcuts = said.find("**Shortcuts**").expect("shortcuts");
    let skills = said.find("**Skills**").expect("skills");
    assert!(commands < shortcuts && shortcuts < skills, "{said}");
    let section = said
        .split_once("\n**Shortcuts**\n\n")
        .expect("a shortcuts section")
        .1
        .split_once("\n**Skills**")
        .expect("skills follow")
        .0;
    assert!(
        !section.contains('|'),
        "shortcuts are not a table: {section}"
    );
    let lines: Vec<&str> = section.lines().map(|line| line.trim_end()).collect();
    assert_eq!(
        lines,
        vec![
            "`@` for file mentions",
            "`!` for shell commands",
            "`/` for commands and skills",
            "`Ctrl+E` to edit the prompt in your editor",
            "`Ctrl+P` to change the permission mode",
            "`Shift+Enter` to add a line",
            "`Tab` to complete commands and file mentions",
            "`Ctrl+Enter` to queue a message while a turn runs",
            &format!("`{ALT}+Up / {ALT}+Down` to edit a waiting message"),
            "`Ctrl+X` to drop waiting messages",
            "`Ctrl+O` to expand or collapse the newest output",
            "`Ctrl+C` to interrupt, clear, or leave",
            "`Esc` to close a list, cancel a turn, or dismiss a question",
            "`Up / Down` to recall prompts or move between lines",
            "`Ctrl+End` to follow the newest output",
        ],
        "{section}"
    );
}

/// On a terminal the shortcuts flow into columns, and an item too wide for
/// its column wraps there without turning the section into a table.
#[test]
fn help_shortcuts_flow_into_columns_and_wrap_inside_them() {
    let docs = crate::surface::listed(&builtins());
    let wide = listing(docs.clone(), Some(120));
    let wide_section = wide
        .split_once("\n**Shortcuts**\n\n")
        .expect("a shortcuts section")
        .1;
    assert!(!wide_section.contains('|'), "{wide_section}");
    let rows = rendered_rows(&wide, 120 - MARK);
    assert!(
        rows.iter().any(|row| {
            row.contains("for file mentions") && row.contains("to queue a message while")
        }),
        "wide terminals put shortcuts in columns: {rows:#?}"
    );
    let palette = servo_agent_sdk::palette::Palette::new(
        servo_agent_sdk::palette::Theme::dark(),
        true,
        false,
    );
    let chrome = crate::markdown::Chrome::new(&palette);
    let lines = crate::markdown::render(&wide, 120 - MARK, chrome);
    let row = lines
        .iter()
        .find(|line| {
            let text: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            text.contains("for file mentions")
        })
        .expect("the shortcuts row");
    let key = row
        .spans
        .iter()
        .find(|span| span.content.contains('@'))
        .expect("the @ key");
    let mention = row
        .spans
        .iter()
        .find(|span| span.content == "for")
        .unwrap_or_else(|| panic!("no action span: {row:#?}"));
    assert_eq!(
        key.style.fg, chrome.steer.fg,
        "a mention key is the send control blue, not cyan: {row:?}"
    );
    assert_ne!(
        mention.style.fg, chrome.steer.fg,
        "the action stays plain: {row:?}"
    );
    let narrow = listing(docs, Some(40));
    let narrow_section = narrow
        .split_once("\n**Shortcuts**\n\n")
        .expect("a shortcuts section")
        .1;
    assert!(!narrow_section.contains('|'), "{narrow_section}");
    let rows = rendered_rows(&narrow, 40 - MARK);
    assert!(
        rows.iter().any(|row| row.contains("question")),
        "a long shortcut wraps inside its column: {rows:#?}"
    );
    assert!(
        rows.iter().all(|row| list::cells(row) < 40),
        "every shortcut stays inside the terminal: {rows:#?}"
    );
}

fn doc(name: &str, usage: &str, summary: &str) -> CommandDoc {
    CommandDoc::new(name, summary).with_usage(usage)
}

fn skill(name: &str, usage: &str, summary: &str) -> CommandDoc {
    doc(name, usage, summary).with_kind(Some("Skill".to_owned()))
}

fn rendered_rows(said: &str, width: usize) -> Vec<String> {
    let palette = servo_agent_sdk::palette::Palette::new(
        servo_agent_sdk::palette::Theme::dark(),
        true,
        false,
    );
    crate::markdown::render(said, width, crate::markdown::Chrome::new(&palette))
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

/// A `|` in a command's usage is part of the first cell, not the border
/// between cells: a command can spell its choices with them.
#[test]
fn help_keeps_a_pipe_in_usage_inside_its_cell() {
    let said = listing(vec![doc("mode", "[fast | slow]", "Pick how it runs")], None);
    let rows = rendered_rows(&said, 160);
    let row = rows
        .iter()
        .find(|row| row.contains("/mode"))
        .expect("a /mode row");
    assert!(
        row.contains("/mode [fast | slow]"),
        "the usage stays whole in one cell: {rows:#?}"
    );
    assert!(
        row.contains("Pick how it runs"),
        "the summary stays in the other: {rows:#?}"
    );
}

/// `/plugin` says it takes a command, and `/help plugin` says which.
#[test]
fn help_says_plugin_takes_a_command_and_explains_which() {
    let commands = shipped();
    let docs = crate::surface::listed(&commands);
    let said = listing(docs.clone(), None);
    assert!(
        said.lines()
            .any(|line| line.starts_with("| `/plugin [command]` | ")),
        "{said}"
    );
    assert!(!said.contains("enable <name>"), "{said}");
    let explained = explained(&docs, "plugin");
    assert!(
        explained.starts_with("**`/plugin [command]`**"),
        "{explained}"
    );
    for sub in ["enable", "disable"] {
        assert!(
            explained.contains(&format!("`/plugin {sub} <name>`")),
            "{explained}"
        );
    }
}

/// Every command is one line of the table at any width a description can be
/// cut to, so a long description gives up its end instead of a second row.
#[test]
fn a_long_description_is_cut_to_keep_its_row_on_one_line() {
    let long = "This skill should be used when analyzing, aggregating, summarizing, or plotting data in any format at all";
    let mut docs = crate::surface::listed(&shipped());
    docs.push(skill("analyze-data", "[file]", long));
    docs.push(skill("audit-architecture", "", long));
    for width in [200, 120, 100, 80, 60] {
        let said = listing(docs.clone(), Some(width));
        let rows = rendered_rows(&said, width - MARK);
        // Every row of every command table is one line: a command wrapping
        // onto a second line would be a second row drawn between the same
        // borders. The shortcuts are a list and may wrap.
        let drawn = rows.iter().filter(|row| row.contains('│')).count();
        assert_eq!(drawn, docs.len(), "at {width} cells: {rows:#?}");
        assert!(
            rows.iter().all(|row| list::cells(row) < width),
            "at {width} cells: {rows:#?}"
        );
        let cut = rows
            .iter()
            .find(|row| row.contains("/audit-architecture"))
            .expect("a row for it");
        assert!(cut.contains("This skill"), "at {width}: {cut}");
        assert!(
            !cut.contains("[Skill]"),
            "the table says what they are: {cut}"
        );
    }
    let narrow = listing(docs.clone(), Some(100));
    assert!(
        narrow.contains("…"),
        "a description that does not fit is cut: {narrow}"
    );
    let wide = listing(docs, Some(400));
    assert!(
        wide.contains("in any format at all"),
        "one that fits is whole: {wide}"
    );
}

/// Commands of a kind are not mixed in with the ones a build ships: skills follow
/// every other command in a table of their own at the very bottom under the kind's
/// name, and the table does not repeat the kind in every description.
#[test]
fn commands_of_a_kind_are_listed_in_a_table_of_their_own() {
    let mut docs = crate::surface::listed(&shipped());
    docs.push(skill("review", "[pr]", "Reviews a pull request"));
    docs.push(skill("deploy", "", "Ships it"));
    let said = listing(docs, None);
    let (shipped, rest) = said
        .split_once("\n**Shortcuts**\n\n")
        .unwrap_or_else(|| panic!("a Shortcuts heading splits the tables: {said}"));
    let (shortcuts, skills) = rest
        .split_once("\n**Skills**\n\n")
        .unwrap_or_else(|| panic!("a Skills heading splits the tables: {said}"));
    assert!(shipped.starts_with("**Slash Commands**\n\n"), "{said}");
    assert!(shipped.contains("`/effort [level]`"), "{shipped}");
    assert!(
        shipped.contains("`/quit`"),
        "every listed command comes before the shortcuts: {shipped}"
    );
    assert!(
        !shipped.contains("/review") && !shipped.contains("/deploy"),
        "{shipped}"
    );
    assert!(
        shortcuts.contains("`@` for file mentions"),
        "the shortcuts sit between the commands and skills: {shortcuts}"
    );
    assert!(
        skills.starts_with("| | |\n| - | - |\n| `/review [pr]` | Reviews a pull request |\n| `/deploy` | Ships it |\n"),
        "a table with no headers, in the order they were registered: {skills}"
    );
    assert!(!said.contains("[Skill]"), "{said}");
    assert_eq!(said.matches("**Skills**").count(), 1);
    assert_eq!(said.matches("**Shortcuts**").count(), 1);
    assert_eq!(said.matches("**Slash Commands**").count(), 1);
}

/// Each kind gets its own table, in the order the kinds first appear, with
/// skills last after every other table and the shortcuts, and a build with no
/// commands of a kind has no heading for it.
#[test]
fn every_kind_has_its_own_table_and_an_absent_kind_has_none() {
    let mut docs = vec![doc("quit", "", "Leave")];
    let only = listing(docs.clone(), None);
    let commands = only
        .split_once("\n**Shortcuts**\n\n")
        .expect("an ordinary command has no kind heading")
        .0;
    assert!(commands.starts_with("**Slash Commands**\n\n"), "{only}");
    assert!(
        !commands.contains("**Skills**") && !commands.contains("**Macros**"),
        "no kind, no kind heading: {only}"
    );
    let mut macro_doc = skill("record", "", "Records keys");
    macro_doc.kind = Some("Macro".to_owned());
    docs.push(skill("review", "", "Reviews"));
    docs.push(macro_doc);
    docs.push(skill("deploy", "", "Ships it"));
    let said = listing(docs, None);
    let skills = said.find("**Skills**").expect("a Skills table");
    let macros = said.find("**Macros**").expect("a Macros table");
    let shortcuts = said.find("**Shortcuts**").expect("a Shortcuts table");
    assert!(macros < shortcuts && shortcuts < skills, "{said}");
    let between = &said[macros..skills];
    assert!(
        between.contains("/record"),
        "the macro sits in the table before skills: {said}"
    );
    assert!(
        between.contains("`Ctrl+E` to edit the prompt in your editor"),
        "the shortcuts sit before skills: {said}"
    );
    assert!(
        said[skills..].contains("/review") && said[skills..].contains("/deploy"),
        "{said}"
    );
    assert!(!between.contains("/review"), "{said}");
}

/// A usage hint too long for the listing is reduced to `[cmd]`, while
/// `/help <name>` still spells the command's full usage.
#[test]
fn a_long_usage_hint_is_reduced_to_cmd_in_the_listing() {
    let fits = format!("[{}]", "x".repeat(28));
    let wide = format!("[{}]", "x".repeat(29));
    let jobs = doc(
        "jobs",
        "[list | logs <id> [--tail N | --from BYTE] | kill <id>]",
        "List jobs",
    );
    let said = listing(
        vec![
            doc("fits", &fits, "Fits"),
            doc("wide", &wide, "Too long"),
            jobs.clone(),
        ],
        None,
    );
    assert!(
        said.contains(&format!("| `/fits {fits}` | Fits |")),
        "{said}"
    );
    assert!(said.contains("| `/wide [cmd]` | Too long |"), "{said}");
    assert!(said.contains("| `/jobs [cmd]` | List jobs |"), "{said}");
    let full = explained(&[jobs], "jobs");
    assert!(
        full.starts_with("**`/jobs [list | logs <id> [--tail N | --from BYTE] | kill <id>]`**"),
        "{full}"
    );
}

/// Each table is cut to the room its own first column leaves: a long name in
/// one does not take room from the other's descriptions.
#[test]
fn each_table_is_measured_on_its_own() {
    let said = listing(
        vec![
            doc(
                "quit",
                "",
                "Leave the surface and all of the things in it for good",
            ),
            skill(
                "a-skill-with-a-very-long-name-indeed",
                "",
                "Leave the surface and all of the things in it for good",
            ),
        ],
        Some(75),
    );
    let row = |name: &str| {
        said.lines()
            .find(|line| line.contains(name))
            .expect("a row")
            .to_owned()
    };
    assert!(
        row("/quit").contains("for good"),
        "the short table has room: {said}"
    );
    assert!(
        row("a-skill-with").contains('…'),
        "the long one is cut: {said}"
    );
}

/// A command's alias note is kept whole while the description can be cut to
/// make room for it, and given up before the row wraps when it cannot.
#[test]
fn a_cut_keeps_the_alias_note_until_it_would_leave_nothing_to_read() {
    let mut quit = doc(
        "quit",
        "",
        "Leave the surface and all of the things in it for good",
    );
    quit.aliases = vec!["exit".to_owned(), "q".to_owned()];
    let kept = listing(vec![quit.clone()], Some(60));
    assert!(
        kept.lines()
            .any(|line| line.contains("…") && line.ends_with("(alias: `/exit`, `/q`) |")),
        "{kept}"
    );
    let dropped = listing(vec![quit.clone()], Some(40));
    let row = dropped
        .lines()
        .find(|line| line.contains("`/quit`"))
        .expect("a /quit row");
    assert!(row.contains('…') && !row.contains("alias"), "{dropped}");
    let command_table = dropped
        .split_once("\n**Shortcuts**\n\n")
        .expect("the shortcuts follow the commands")
        .0
        .split_once("\n\n")
        .expect("the command table follows its heading")
        .1;
    assert_eq!(
        rendered_rows(command_table, 40 - MARK).len(),
        3,
        "{dropped}"
    );
    let whole = listing(vec![doc("q", "", "Leave")], Some(60));
    assert!(whole.contains("| Leave |"), "{whole}");
}

/// With the commands taking nearly the whole width there is nothing to cut a
/// description to, and the table is left to wrap it.
#[test]
fn a_terminal_with_no_room_to_cut_to_cuts_nothing() {
    let docs = vec![doc(
        "quit",
        "",
        "Leave the surface and all of the things in it",
    )];
    let said = listing(docs, Some(18));
    assert!(
        said.contains("Leave the surface and all of the things in it"),
        "{said}"
    );
    let unknown = listing(
        vec![doc(
            "quit",
            "",
            "Leave the surface and all of the things in it",
        )],
        None,
    );
    assert!(!unknown.contains('…'), "{unknown}");
}

/// `/help <name>` answers for the name it is given, an alias or a spelling with
/// the slash still on it, and says so plainly when the name is not one this
/// build has.
#[test]
fn help_of_a_command_is_that_commands_own_answer() {
    let docs = crate::surface::listed(&builtins());
    let said = explained(&docs, "resume");
    assert!(
        said.starts_with("**`/sessions [title | id | keep]`**"),
        "{said}"
    );
    assert!(
        said.contains("then the saved ones of this project"),
        "the detail says what the list is: {said}"
    );
    assert_eq!(
        explained(&docs, "/resume"),
        said,
        "the slash is the prompt's, not the name's"
    );
    let quit = explained(&docs, "q");
    assert!(
        quit.starts_with("**`/quit`**"),
        "the heading is the name the command is typed by: {quit}"
    );
    assert!(quit.contains("Other spellings: `/exit`, `/q`"), "{quit}");
    assert_eq!(
        explained(&docs, "nope"),
        "There is no command named /nope; /help lists the ones this build has"
    );
}

/// A command with subcommands lists them by their full spellings in its own
/// help, and a path reaches one directly with or without its slashes.
#[test]
fn help_of_a_command_lists_its_subcommands_and_explains_one_by_path() {
    let docs = vec![
        doc(
            "jobs",
            "[list | logs <id> [--tail N | --from BYTE] | kill <id>]",
            "Manage background jobs",
        )
        .with_details("Run jobs in the background.")
        .with_subcommands(vec![
            doc("list", "", "List this session's background jobs"),
            doc(
                "logs",
                "<id> [--tail N | --from BYTE]",
                "Read a background job's log",
            )
            .with_details("Reads the job's log."),
            doc("kill", "<id>", "Stop a background job"),
            doc(
                "watch",
                "<id> [--follow | --no-follow] [--interval N]",
                "Watch a background job",
            ),
        ]),
        doc("mcp", "[command]", "Configure MCP servers").with_subcommands(vec![
            doc("ls", "", "List configured MCP servers").with_aliases(vec!["list".to_owned()]),
            doc("rm", "<name>", "Remove an MCP server")
                .with_aliases(vec!["remove".to_owned(), "delete".to_owned()]),
        ]),
    ];
    let jobs = explained(&docs, "jobs");
    assert!(
        jobs.starts_with("**`/jobs [list | logs <id> [--tail N | --from BYTE] | kill <id>]`**"),
        "{jobs}"
    );
    assert!(jobs.contains("**Subcommands**"), "{jobs}");
    assert!(
        jobs.contains("| `/jobs list` | List this session's background jobs |"),
        "{jobs}"
    );
    assert!(
        jobs.contains(
            "| `/jobs logs <id> [--tail N \\| --from BYTE]` | Read a background job's log |"
        ),
        "{jobs}"
    );
    assert!(
        jobs.contains("| `/jobs kill <id>` | Stop a background job |"),
        "{jobs}"
    );
    assert!(
        jobs.contains("| `/jobs watch [cmd]` | Watch a background job |"),
        "a hint too long for the column is reduced to [cmd]: {jobs}"
    );

    let logs = explained(&docs, "jobs logs");
    assert!(
        logs.starts_with("**`/jobs logs <id> [--tail N | --from BYTE]`**"),
        "{logs}"
    );
    assert!(logs.contains("Reads the job's log."), "{logs}");
    assert_eq!(
        explained(&docs, "/jobs list"),
        explained(&docs, "jobs list")
    );
    assert_eq!(
        explained(&docs, "/jobs logs"),
        logs,
        "the detail spelling reaches the same subcommand"
    );
    assert_eq!(
        explained(&docs, "\"/jobs logs\""),
        logs,
        "a quoted path reaches it too"
    );
    assert_eq!(
        explained(&docs, "jobs nope"),
        "There is no subcommand named /jobs nope; /help /jobs lists the ones it has"
    );
}

/// A subcommand's aliases are named under their parent, both in its own help
/// and in its row of the parent's table, and resolve to the canonical name.
#[test]
fn help_resolves_subcommand_aliases_under_their_parent() {
    let docs = vec![
        doc("mcp", "[command]", "Configure MCP servers").with_subcommands(vec![
            doc("ls", "", "List configured MCP servers").with_aliases(vec!["list".to_owned()]),
            doc("rm", "<name>", "Remove an MCP server")
                .with_aliases(vec!["remove".to_owned(), "delete".to_owned()]),
        ]),
    ];
    let mcp = explained(&docs, "mcp");
    assert!(
        mcp.contains("| `/mcp ls` | List configured MCP servers (alias: `/mcp list`) |"),
        "{mcp}"
    );
    assert!(
        mcp.contains(
            "| `/mcp rm <name>` | Remove an MCP server (alias: `/mcp remove`, `/mcp delete`) |"
        ),
        "{mcp}"
    );
    let list = explained(&docs, "mcp list");
    assert!(list.starts_with("**`/mcp ls`**"), "{list}");
    assert!(
        list.contains("Other spellings: `/mcp list`"),
        "the alias carries its parent: {list}"
    );
    assert_eq!(explained(&docs, "mcp ls"), list);
    assert_eq!(explained(&docs, "/mcp list"), list);
    let rm = explained(&docs, "mcp delete");
    assert!(rm.starts_with("**`/mcp rm <name>`**"), "{rm}");
    assert!(
        rm.contains("Other spellings: `/mcp remove`, `/mcp delete`"),
        "{rm}"
    );
    assert_eq!(
        explained(&docs, "mcp nope"),
        "There is no subcommand named /mcp nope; /help /mcp lists the ones it has"
    );
}

/// Every subcommand a built-in documents can be asked about, and `/help` says
/// which nested commands it accepts.
#[test]
fn every_builtin_subcommand_can_be_asked_about() {
    let docs = crate::surface::listed(&shipped());
    let help = explained(&docs, "help");
    assert!(
        help.contains("`/help <command> <subcommand>`")
            && help.contains("`/help /<command> <subcommand>`"),
        "{help}"
    );
    for doc in &docs {
        for sub in &doc.subcommands {
            let path = format!("{} {}", doc.name, sub.name);
            let said = explained(&docs, &path);
            assert!(
                !said.contains("There is no subcommand"),
                "{path} is explained: {said}"
            );
            assert!(
                said.starts_with(&format!("**`/{path}")),
                "the heading names the full path: {said}"
            );
            for alias in &sub.aliases {
                assert_eq!(
                    explained(&docs, &format!("{} {}", doc.name, alias)),
                    said,
                    "{alias} is another way to say {path}"
                );
            }
        }
    }
    let plugin = explained(&docs, "plugin");
    assert!(plugin.contains("| `/plugin ls` | "), "{plugin}");
    assert!(plugin.contains("(alias: `/plugin list`)"), "{plugin}");
    let list = explained(&docs, "plugin list");
    assert!(list.starts_with("**`/plugin ls`**"), "{list}");
    assert!(list.contains("Other spellings: `/plugin list`"), "{list}");
    let set = explained(&docs, "config set");
    assert!(set.starts_with("**`/config set <key> <value>`**"), "{set}");
}

/// `/help <name>` is a question about one command, not a listing: the answer
/// starts with the way that command is typed and does not repeat the table.
#[tokio::test]
async fn help_takes_a_command_name_and_answers_for_it() {
    let surface = Said::new();
    let commands = builtins();
    let command = named(&commands, "help").expect("`/help` is a command");
    command
        .run("resume", &surface, Fake::ready())
        .await
        .expect("asking about a command is not an error");

    let said = surface.said();
    assert_eq!(said.len(), 1, "one answer: {said:?}");
    assert!(
        said[0].starts_with("**`/sessions [title | id | keep]`**"),
        "{:?}",
        said[0]
    );
    assert!(
        !said[0].contains("| `/new"),
        "the answer is not the table: {:?}",
        said[0]
    );
}

/// The rows a reader's eye walks in the order a session is used: starting
/// one, coming back to one, the model it asks, this list, and leaving. A
/// command no built-in owns keeps its registered place after them.
#[test]
fn help_lists_the_commands_in_the_order_a_session_uses_them() {
    let commands = shipped();
    let said = listing(crate::surface::listed(&commands), None);
    let commands_part = said
        .split_once("\n**Shortcuts**\n\n")
        .expect("shortcuts follow the commands")
        .0;
    let named: Vec<&str> = commands_part
        .lines()
        .skip(4)
        .filter_map(|row| row.split('`').nth(1))
        .map(|spelled| spelled.split_whitespace().next().unwrap_or(spelled))
        .collect();
    assert_eq!(
        named,
        vec![
            "/new",
            "/sessions",
            "/fork",
            "/rename",
            "/copy",
            "/model",
            "/effort",
            "/diff",
            "/plugin",
            "/permissions",
            "/sandbox",
            "/system-prompt",
            "/inspect",
            "/storage",
            "/theme",
            "/keybinds",
            "/config",
            "/changelog",
            "/reload",
            "/help",
            "/detach",
            "/quit"
        ]
    );
}

/// The embedded notes are what a reader gets, under the version line the
/// host reported, so a binary can say what changed without network access.
#[tokio::test]
async fn changelog_prints_the_embedded_notes_for_the_running_version() {
    let surface = Said::new();
    let info = BuildInfo::new()
        .with_version_line("0.9.0 (aarch64-apple-darwin)")
        .with_changelog("## [0.9.0] - 2026-12-20\n\n### Added\n\n- Something new\n");
    let commands = builtins_with(Some(info));
    let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

    changelog
        .run("", &surface, Fake::ready())
        .await
        .expect("the embedded changelog is shown");

    assert_eq!(surface.warned(), Vec::<String>::new());
    let said = surface.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("# Changelog for Servo 0.9.0 (aarch64-apple-darwin)"),
        "{}",
        said[0]
    );
    assert!(said[0].contains("## [0.9.0] - 2026-12-20"), "{}", said[0]);
    assert!(said[0].contains("- Something new"), "{}", said[0]);
}

/// A build with no snapshot says it has none instead of printing an empty
/// view, and names the running version so the gap is actionable.
#[tokio::test]
async fn changelog_without_an_embedded_snapshot_warns_explicitly() {
    let surface = Said::new();
    let info = BuildInfo::new().with_version_line("0.9.0 (aarch64-apple-darwin)");
    let commands = builtins_with(Some(info));
    let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

    changelog
        .run("", &surface, Fake::ready())
        .await
        .expect("a missing snapshot is reported, not an error");

    assert!(surface.said().is_empty(), "{:?}", surface.said());
    let warned = surface.warned();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0].contains("No changelog is installed for Servo 0.9.0 (aarch64-apple-darwin)"),
        "{}",
        warned[0]
    );
}

/// A host that supplied no build facts is named as the reason, not guessed
/// at from whatever version this crate happens to be compiled as.
#[tokio::test]
async fn changelog_without_build_information_warns_explicitly() {
    let surface = Said::new();
    let commands = builtins();
    let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

    changelog
        .run("", &surface, Fake::ready())
        .await
        .expect("missing build information is reported, not an error");

    assert!(surface.said().is_empty(), "{:?}", surface.said());
    let warned = surface.warned();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0].contains("did not provide build information"),
        "{}",
        warned[0]
    );
}

/// `/changelog` reads the installed notes and takes nothing else.
#[tokio::test]
async fn changelog_refuses_arguments() {
    let surface = Said::new();
    let commands = builtins();
    let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

    let error = changelog
        .run("extra", &surface, Fake::ready())
        .await
        .expect_err("arguments are refused");

    assert!(error.to_string().contains("takes no arguments"), "{error}");
    assert!(surface.said().is_empty(), "{:?}", surface.said());
    assert!(surface.warned().is_empty(), "{:?}", surface.warned());
}

/// An alias is a second way to reach the same command, not a second command:
/// `/quit` leaves from either name.
#[test]
fn an_alias_reaches_the_command_it_aliases() {
    let commands = builtins();
    let quit = named(&commands, "quit").expect("the surface can be left");
    let exit = named(&commands, "exit").expect("`/exit` is the same command");
    let q = named(&commands, "q").expect("`/q` is the same command");
    assert_eq!(quit.name(), exit.name());
    assert_eq!(quit.name(), q.name());
    assert!(named(&commands, "nothing").is_none());
}

#[test]
fn a_stamp_is_an_instant_that_another_can_be_taken_from() {
    assert_eq!(millis_of("1970-01-01T00:00:01.500Z"), Some(1_500));
    let across = millis_of("2027-01-01T00:00:00.000Z").unwrap()
        - millis_of("2026-12-31T23:59:59.750Z").unwrap();
    assert_eq!(across, 250);
    for bad in ["", "2026-12-23", "2026-12-23T12:00:00Z", "a-b-cTd:e:f.gZ"] {
        assert_eq!(millis_of(bad), None, "{bad}");
    }
}

/// A session's last change reads as a time on the day it happened, a day within
/// the year, and a dated day once the year is the thing that tells it apart.
#[test]
fn a_session_is_dated_by_how_long_ago_it_moved() {
    let today = days(2026, 3, 4);
    assert_eq!(days(1970, 1, 1), 0, "the day count is from the epoch");
    assert_eq!(when_at("2026-03-04T14:02:33.123Z", today), "14:02");
    assert_eq!(when_at("2026-02-26T09:00:00.000Z", today), "Feb 26");
    assert_eq!(when_at("2024-02-26T09:00:00.000Z", today), "Feb 26 2024");
    assert_eq!(when_at("not a stamp", today), "not a stamp");
    // Last year is last year however few days ago it was, and the same month a
    // year ago is still this year's day.
    assert_eq!(when_at("2025-12-31T23:00:00.000Z", today), "Dec 31 2025");
    let later = days(2026, 1, 2);
    assert_eq!(when_at("2025-12-31T23:00:00.000Z", later), "Dec 31 2025");
    assert_eq!(when_at("2026-01-01T08:00:00.000Z", later), "Jan 1");
}

/// A stamp the store did not write in the one form it writes is shown as it
/// was written rather than guessed at, so a row never says a date it made up.
#[test]
fn a_stamp_that_is_not_a_date_is_shown_as_it_was_written() {
    let today = days(2026, 3, 4);
    assert_eq!(
        when_at("2026-03T14:02:00.000Z", today),
        "2026-03T14:02:00.000Z",
        "a day with no date in it"
    );
    assert_eq!(
        when_at("abcd-03-04T14:02:00.000Z", today),
        "abcd-03-04T14:02:00.000Z",
        "a year that is not a number"
    );
    assert_eq!(
        when_at("2026-13-04T14:02:00.000Z", today),
        "2026-13-04T14:02:00.000Z",
        "a month that is not a month"
    );
    assert_eq!(
        when_at("2026-00-04T14:02:00.000Z", today),
        "2026-00-04T14:02:00.000Z",
        "a month before the first one"
    );
}

/// A row is read against this machine's clock, which is the only clock the
/// surface has: a session from before it is older than the year it is shown
/// in, and the id beside it is the one `--resume` takes.
#[test]
fn a_row_is_read_against_this_machines_clock() {
    assert_eq!(when("1970-01-01T00:00:00.000Z"), "Jan 1 1970");
    assert_eq!(when("not a stamp"), "not a stamp");
    assert!(today() > 0, "the clock was not read");
}

/// `/new` starts a session in the directory the surface is in, says what went
/// wrong starting it, and shows it in place of the one on screen.
#[tokio::test]
async fn a_new_session_starts_here_and_is_shown() {
    let manager = Arc::new(Manager::opening(&["no startup hook was run"]));
    let surface = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "new").expect("`/new` is a command");

    command
        .run("", &surface, Fake::ready())
        .await
        .expect("a new session is not an error");

    let created = manager.created();
    assert_eq!(created.len(), 1, "one session was asked for");
    assert_eq!(
        created[0].cwd.as_deref(),
        Some(here().expect("a working directory").as_path()),
        "the session works where the surface was started"
    );
    assert_eq!(created[0].model, None, "it starts on the usual model");
    assert_eq!(
        surface.switched(),
        vec!["fake".to_owned()],
        "the surface shows the session it started"
    );
    assert_eq!(
        surface.warned(),
        vec!["no startup hook was run".to_owned()],
        "what went wrong starting it is warned of before it is shown"
    );
    assert!(
        surface.said().is_empty(),
        "a warning is not printed as the Markdown of a command's output: {:?}",
        surface.said()
    );
}

/// A session moved into a worktree, or resumed from another project, is not
/// where the surface was started, and `/new` follows the session.
#[tokio::test]
async fn a_new_session_starts_where_the_session_works() {
    let manager = Arc::new(Manager::opening(&[]));
    let surface = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "new").expect("`/new` is a command");

    command
        .run("", &surface, Fake::working_in("/elsewhere/worktree"))
        .await
        .expect("a new session is not an error");

    assert_eq!(
        manager.created()[0].cwd.as_deref(),
        Some(std::path::Path::new("/elsewhere/worktree"))
    );
}

/// `/clear` is `/new` under the name a person reaches for to start over: the
/// session that held the conversation is kept and named, so clearing the screen
/// never costs one. A session that never ran a turn has nothing to come back to.
#[tokio::test]
async fn clearing_starts_a_new_session_and_names_the_one_it_leaves() {
    let commands = builtins();
    let clear = named(&commands, "clear").expect("`/clear` is a command");
    assert_eq!(clear.name(), "new", "the same command under another name");

    let manager = Arc::new(Manager::opening(&[]));
    let surface = Said::over(manager.clone());
    clear
        .run("", &surface, Fake::worked())
        .await
        .expect("a clear is not an error");
    assert_eq!(surface.switched(), vec!["fake".to_owned()]);
    assert_eq!(
        surface.said(),
        vec!["The previous session is fake; /resume fake opens it again.".to_owned()]
    );

    let manager = Arc::new(Manager::opening(&[]));
    let surface = Said::over(manager.clone());
    clear
        .run("", &surface, Fake::ready())
        .await
        .expect("a clear is not an error");
    assert_eq!(surface.switched(), vec!["fake".to_owned()]);
    assert!(
        surface.said().is_empty(),
        "a session that ran nothing is not worth naming: {:?}",
        surface.said()
    );
}

/// `/copy` takes the number of a reply and nothing else, and says what is wrong
/// with anything it will not copy rather than copying nothing.
#[tokio::test]
async fn copying_with_nothing_to_copy_or_a_bad_number_says_so() {
    let commands = builtins();
    let copy = named(&commands, "copy").expect("`/copy` is a command");
    let surface = Said::new();
    for bad in ["0", "-1", "two", "1 2", "1.5"] {
        let error = copy
            .run(bad, &surface, Fake::ready())
            .await
            .expect_err("a number that names no reply");
        assert!(
            format!("{error}").contains("counting back from the newest"),
            "`{bad}`: {error}"
        );
    }
    let error = copy
        .run("", &surface, Fake::ready())
        .await
        .expect_err("a session with nothing said");
    assert!(
        format!("{error}").contains("there is no reply to copy yet"),
        "{error}"
    );
    assert!(surface.said().is_empty(), "{:?}", surface.said());
}

/// A long title is cut apart from the mark, so a fork of a session with a long
/// title still says it is one in the room an 80-column picker gives a label.
#[test]
fn a_long_title_is_cut_before_the_fork_mark_and_not_through_it() {
    let long = "write the whole parser again from the grammar up, lazily, in one pass";
    let mut fork = meta("01ARZ3NDEKTSV4RRFFQ69G5FAW", Some(long));
    fork.forked_from = Some(servo_agent_sdk::ForkedFrom::new(
        SessionId::new("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        1,
        10,
    ));

    let label = pick_label(&fork);

    assert!(label.ends_with(" (forked)"), "{label}");
    assert!(
        label.contains('…'),
        "the title gave up its own end: {label}"
    );
    assert!(crate::list::cells(&label) <= 48, "{label}");

    let source = pick_label(&meta("01ARZ3NDEKTSV4RRFFQ69G5FAV", Some(long)));
    assert_eq!(
        source, long,
        "a session that is not a fork keeps its whole title"
    );
    assert_eq!(
        pick_label(&meta("a", None)),
        "Untitled session",
        "and one with no title is still named"
    );
}

/// A short title is not cut, and the mark follows it.
#[test]
fn a_short_title_keeps_all_of_itself_before_the_fork_mark() {
    let mut fork = meta("a", Some("a title"));
    fork.forked_from = Some(servo_agent_sdk::ForkedFrom::new(SessionId::new("b"), 1, 1));
    assert_eq!(pick_label(&fork), "a title (forked)");
}

#[test]
fn a_fork_is_listed_as_forked() {
    let mut fork = meta("01ARZ3NDEKTSV4RRFFQ69G5FAW", Some("a title"));
    fork.forked_from = Some(servo_agent_sdk::ForkedFrom::new(
        SessionId::new("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        4,
        30,
    ));
    assert_eq!(lineage(&fork).as_deref(), Some("(forked)"));
    assert_eq!(lineage(&meta("a", None)), None);
}

/// A session that could not be started is the person's to hear: nothing is
/// switched to, and the failure is the command's.
#[tokio::test]
async fn a_new_session_that_could_not_start_says_so() {
    let manager = Arc::new(Manager::failing(Error::Other("the disk is full".into())));
    let surface = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "new").expect("`/new` is a command");

    let error = command
        .run("", &surface, Fake::ready())
        .await
        .expect_err("a session that did not start is an error");
    assert!(format!("{error}").contains("the disk is full"), "{error}");
    assert!(
        surface.switched().is_empty(),
        "the surface stayed on the session it had: {:?}",
        surface.switched()
    );
}

/// Resuming in a repository that never ran a session says there is nothing to
/// resume rather than opening an empty list.
#[tokio::test]
async fn resuming_a_directory_with_no_session_says_so() {
    let surface = Said::new();
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");

    command
        .run("", &surface, Fake::ready())
        .await
        .expect("nothing to resume is not an error");

    assert_eq!(
        surface.said(),
        vec!["There is no session in this repository to open".to_owned()]
    );
    assert!(
        surface.asked().is_empty(),
        "nobody was asked to choose between nothing: {:?}",
        surface.asked()
    );
}

/// The list is what the person chooses between: every session in this
/// directory, named by its title or by what it is, with the time it last moved
/// and the id the row stands for beside it.
#[tokio::test]
async fn a_resumed_session_is_the_row_that_was_picked() {
    let manager = Arc::new(Manager::listing(
        vec![
            meta("a1b2c3d4", Some("a session with a title")),
            meta("e5f6a7b8", None),
        ],
        &["one session could not be read"],
    ));
    let surface = Said::over(manager.clone()).picking(1);
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");

    command
        .run("", &surface, Fake::ready())
        .await
        .expect("a session this directory ran");

    assert_eq!(
        surface.warned(),
        vec!["one session could not be read".to_owned()],
        "a session the walk had to leave out is named before the list"
    );
    let asked = surface.asked();
    assert_eq!(asked.len(), 1, "one list was shown");
    assert_eq!(
        asked[0]
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        ["a session with a title", "Untitled session",],
        "a session that was never titled is named by what it is"
    );
    assert_eq!(
        asked[0][0].trailing.as_deref(),
        Some("a1b2c3d4"),
        "the id the row stands for is on it"
    );
    let detail = asked[0][0].detail.clone().expect("a second line");
    assert!(
        detail.ends_with(" · a/model"),
        "the time it last moved and its model: {detail}"
    );
    assert_eq!(
        manager.resumed(),
        vec![ResumeTarget::Id("e5f6a7b8".to_owned())],
        "the row that was picked is the one that comes back"
    );
    assert_eq!(surface.switched(), vec!["fake".to_owned()]);
}

/// Words from a title stand in for the id: one answer opens, several are put to
/// the person, and none says so before offering everything.
#[tokio::test]
async fn resume_takes_words_from_a_title() {
    let sessions = || {
        vec![
            meta("a1b2c3d4", Some("fix the sandbox")),
            meta("e5f6a7b8", Some("fix the schema")),
        ]
    };
    for (line, said, rows, opened) in [
        ("schema", None, 0, "e5f6a7b8"),
        ("fix the", None, 2, "a1b2c3d4"),
        (
            "kubernetes",
            Some("No session's title matches `kubernetes`"),
            2,
            "a1b2c3d4",
        ),
    ] {
        let manager = Arc::new(Manager::listing(sessions(), &[]));
        let surface = Said::over(manager.clone()).picking(0);
        let commands = builtins();
        let command = named(&commands, "resume").expect("`/resume` is a command");

        command
            .run(line, &surface, Fake::ready())
            .await
            .expect("words are not an error");

        assert_eq!(surface.said().first().map(String::as_str), said, "{line}");
        assert_eq!(
            surface.asked().first().map_or(0, Vec::len),
            rows,
            "{line}: the rows offered"
        );
        assert_eq!(
            manager.resumed(),
            vec![ResumeTarget::Id(opened.to_owned())],
            "{line}"
        );
    }
}

/// The session on screen is neither offered nor found by its title: there is
/// nothing to switch to.
#[tokio::test]
async fn resume_leaves_out_the_session_on_screen() {
    let manager = Arc::new(Manager::listing(
        vec![meta("fake", Some("fix the sandbox"))],
        &[],
    ));
    let surface = Said::over(manager.clone()).picking(0);
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");

    command
        .run("sandbox", &surface, Fake::ready())
        .await
        .expect("nothing else to resume is not an error");

    assert_eq!(
        surface.said(),
        [
            "No session's title matches `sandbox`",
            "There is no session in this repository to open",
        ]
    );
    assert!(surface.asked().is_empty() && manager.resumed().is_empty());
}

#[tokio::test]
async fn resume_completes_a_title_to_its_sessions_id() {
    let manager = Arc::new(Manager::listing(
        vec![
            meta("a1b2c3d4", Some("fix the sandbox")),
            meta("e5f6a7b8", Some("fix the schema")),
        ],
        &["one session could not be read"],
    ));
    let surface = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");

    let offered = command.completions("schema", &surface, Fake::ready()).await;

    let [only] = &offered[..] else {
        panic!("one row: {offered:?}");
    };
    assert_eq!(only.value, "e5f6a7b8");
    assert_eq!(only.label.as_deref(), Some("fix the schema"));
    assert!(only.detail.ends_with(" · a/model"), "{}", only.detail);
    assert!(surface.said().is_empty() && surface.warned().is_empty());
    assert!(manager.resumed().is_empty());
}

#[test]
fn help_completes_commands_and_subcommands_in_the_order_they_are_listed() {
    let docs = vec![
        doc("resume", "", "Open a session"),
        doc("reload", "", "Reload"),
        doc("jobs", "[command]", "Background jobs").with_subcommands(vec![
            doc("list", "", "List them"),
            doc("logs", "<id>", "Read a log"),
        ]),
    ];
    let values = |typed: &str| -> Vec<String> {
        help_completions(&docs, typed)
            .into_iter()
            .map(|offered| offered.value)
            .collect()
    };

    assert_eq!(values("re"), ["resume", "reload"]);
    assert_eq!(values("/rel"), ["reload"]);
    assert_eq!(values("jobs l"), ["jobs list", "jobs logs"]);
    assert_eq!(values("jobs lo"), ["jobs logs"]);
    assert_eq!(values("nope l"), Vec::<String>::new());
    assert_eq!(values("x"), Vec::<String>::new());
}

/// Two plugins bring the commands of the session and of the surface, and what `/help`
/// offers reads as one list: neither set follows the other, and the commands of the
/// plugins around them keep the places they registered in.
#[test]
fn help_completes_the_commands_of_both_plugins_as_one_list() {
    let mut docs = vec![doc("compact", "", "Summarize")];
    docs.extend(crate::surface::listed(&shipped()));
    docs.push(doc("mcp", "", "Servers"));
    let values = |docs: &[CommandDoc], typed: &str| -> Vec<String> {
        help_completions(docs, typed)
            .into_iter()
            .map(|offered| offered.value)
            .collect()
    };

    assert_eq!(
        values(&docs, ""),
        [
            "compact",
            "new",
            "sessions",
            "fork",
            "rename",
            "copy",
            "diff",
            "model",
            "system-prompt",
            "inspect",
            "effort",
            "plugin",
            "permissions",
            "sandbox",
            "storage",
            "theme",
            "keybinds",
            "config",
            "changelog",
            "reload",
            "help",
            "detach",
            "quit",
            "mcp",
        ]
    );
    assert_eq!(
        values(&docs, "c"),
        ["compact", "new", "copy", "config", "changelog"]
    );
    assert_eq!(
        values(&docs, "e"),
        ["effort", "quit"],
        "an alias starts with it"
    );

    docs.retain(|doc| doc.name != "model" && doc.name != "effort");
    assert_eq!(values(&docs, "mo"), Vec::<String>::new());
    assert_eq!(
        values(&docs, "e"),
        ["quit"],
        "a build without one has no gap"
    );
}

/// Backing out of the list resumes nothing, and a pick that is no longer a row
/// is the same nothing rather than an error.
#[tokio::test]
async fn a_list_that_was_backed_out_of_resumes_nothing() {
    let manager = Arc::new(Manager::listing(
        vec![meta("a1b2c3d4", Some("a session"))],
        &[],
    ));
    let backed_out = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");
    command
        .run("", &backed_out, Fake::ready())
        .await
        .expect("backing out is not an error");
    assert!(manager.resumed().is_empty(), "no session came back");
    assert!(backed_out.switched().is_empty());

    let stale = Said::over(manager.clone()).picking(9);
    command
        .run("", &stale, Fake::ready())
        .await
        .expect("a row that is gone is not an error");
    assert!(manager.resumed().is_empty(), "the pick named no session");
    assert!(stale.switched().is_empty());
}

/// A session another process is writing is not opened, and the person is told
/// which process to go back to instead of the surface leaving over it.
#[tokio::test]
async fn a_session_another_process_holds_is_said_rather_than_left_over() {
    let manager = Arc::new(Manager::failing(Error::Locked(
        "held by servo (4242) in another terminal".into(),
    )));
    let surface = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");

    command
        .run("a1b2c3d4", &surface, Fake::ready())
        .await
        .expect("a locked session is said, not raised");

    assert_eq!(
        manager.resumed(),
        vec![ResumeTarget::Id("a1b2c3d4".to_owned())],
        "the id on the line is the one asked for"
    );
    let said = surface.said();
    assert_eq!(said.len(), 1, "one line was said: {said:?}");
    assert!(said[0].contains("4242"), "it names the process: {said:?}");
    assert!(surface.switched().is_empty());
}

/// Any other reason a session cannot be opened is the command's failure, which
/// is what the loop turns into a failure row.
#[tokio::test]
async fn a_session_that_could_not_be_opened_is_an_error() {
    let manager = Arc::new(Manager::failing(Error::Other("the log is corrupt".into())));
    let surface = Said::over(manager.clone());
    let commands = builtins();
    let command = named(&commands, "resume").expect("`/resume` is a command");

    let error = command
        .run("a1b2c3d4", &surface, Fake::ready())
        .await
        .expect_err("a session that did not open is an error");
    assert!(format!("{error}").contains("the log is corrupt"), "{error}");
    assert!(surface.switched().is_empty());
}

/// Leaving is the surface's own command: the session is closed by the loop, so
/// all `/quit` does is ask the surface to go.
#[tokio::test]
async fn quitting_leaves_the_surface() {
    let surface = Said::new();
    let commands = builtins();
    let command = named(&commands, "quit").expect("`/quit` is a command");
    command
        .run("", &surface, Fake::ready())
        .await
        .expect("leaving is not an error");
    assert!(surface.quit(), "the surface was not asked to leave");
}

/// A probe of no duration is how a command tells a running turn from an idle
/// session without waiting for either.
#[tokio::test]
async fn a_running_turn_is_told_apart_from_an_idle_session() {
    assert!(running(&*Fake::mid_turn()).await, "a turn is in flight");
    assert!(!running(&*Fake::ready()).await, "nothing is in flight");
}

/// A write that changed the user config at its usual path.
fn written(apply: ConfigApply) -> ConfigChange {
    ConfigChange::new("", apply)
        .with_config_path(Some("/home/me/.servo/config.json".to_owned()))
        .with_changed(true)
}

/// A manager over the themes a test lists: it loads a built-in by name, loads a
/// user theme that has no error as the dark theme with a recognisable accent,
/// and remembers every config write it is asked to make.
pub(crate) struct ThemeManager {
    list: ThemeList,
    refusal: Option<String>,
    writes: Mutex<Vec<(String, String)>>,
}

impl ThemeManager {
    pub(crate) fn new() -> Self {
        Self {
            list: ThemeList::default().with_entries(
                Theme::BUILTIN
                    .iter()
                    .map(|name| servo_agent_sdk::ThemeEntry::new((*name).to_owned()))
                    .collect(),
            ),
            refusal: None,
            writes: Mutex::new(Vec::new()),
        }
    }

    fn with_user(mut self, name: &str, error: Option<&str>) -> Self {
        self.list.entries.push(
            servo_agent_sdk::ThemeEntry::new(name.to_owned())
                .with_path(Some(std::path::PathBuf::from(format!(
                    "/themes/{name}.json"
                ))))
                .with_error(error.map(str::to_owned)),
        );
        self
    }

    fn writes(&self) -> Vec<(String, String)> {
        self.writes
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

#[async_trait]
impl Sessions for ThemeManager {
    async fn create(&self, _: CreateOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(&self, _: ListFilter) -> Result<servo_agent_sdk::Listing> {
        Ok(servo_agent_sdk::Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for ThemeManager {}

#[async_trait]
impl ConfigAdmin for ThemeManager {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Err(Error::Invalid("this manager cannot read config".into()))
    }

    async fn config_get(&self, _: &str) -> Result<Option<serde_json::Value>> {
        Err(Error::Invalid("this manager cannot read config".into()))
    }

    async fn config_set(&self, _: &str, _: &str) -> Result<ConfigChange> {
        Err(Error::Invalid("this manager cannot change config".into()))
    }

    async fn config_unset(&self, _: &str) -> Result<ConfigChange> {
        Err(Error::Invalid("this manager cannot change config".into()))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        _: &str,
    ) -> Result<ConfigChange> {
        Err(Error::Invalid("this manager cannot change config".into()))
    }

    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.writes
            .lock()
            .expect("the record is not poisoned")
            .push((key.to_owned(), value.to_owned()));
        match &self.refusal {
            Some(refusal) => Err(Error::Other(refusal.clone())),
            None => Ok(written(ConfigApply::Restart)),
        }
    }
}

#[async_trait]
impl ThemeAdmin for ThemeManager {
    async fn themes(&self) -> Result<ThemeList> {
        Ok(self.list.clone())
    }

    async fn theme(&self, name: &str) -> Result<Theme> {
        match Theme::builtin(name) {
            Some(theme) => Ok(theme),
            None if self.list.entries.iter().any(|entry| entry.name == name) => Ok(Theme::dark()
                .named(name)
                .with_role(servo_agent_sdk::palette::Role::Accent, (1, 2, 3))),
            None => Err(Error::Invalid(format!("no theme is named `{name}`"))),
        }
    }
}

/// A surface that draws in a theme: it remembers the name of every theme it
/// was handed, in order, and when asked to choose it moves the cursor over the
/// rows in `walk`, previewing each, before taking `then`.
struct Themed {
    manager: Arc<ThemeManager>,
    theme: Mutex<Theme>,
    shown: Mutex<Vec<String>>,
    said: Mutex<Vec<String>>,
    walk: Vec<usize>,
    then: Option<usize>,
    refuse_theme: bool,
    offered: Mutex<Option<(Vec<PickItem>, usize)>>,
}

impl Themed {
    fn over(manager: ThemeManager) -> Self {
        Self {
            manager: Arc::new(manager),
            theme: Mutex::new(Theme::dark()),
            shown: Mutex::new(Vec::new()),
            said: Mutex::new(Vec::new()),
            walk: Vec::new(),
            then: None,
            refuse_theme: false,
            offered: Mutex::new(None),
        }
    }

    fn choosing(mut self, walk: &[usize], then: Option<usize>) -> Self {
        self.walk = walk.to_vec();
        self.then = then;
        self
    }

    fn shown(&self) -> Vec<String> {
        self.shown
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn said(&self) -> Vec<String> {
        self.said
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn now(&self) -> String {
        self.theme
            .lock()
            .expect("the record is not poisoned")
            .name()
            .to_owned()
    }
}

#[async_trait]
impl FrontendServices for Themed {
    fn print(&self, markdown: &str) {
        self.said
            .lock()
            .expect("the record is not poisoned")
            .push(markdown.to_owned());
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    async fn pick_previewing(
        &self,
        _: &str,
        items: Vec<PickItem>,
        start: usize,
        preview: &(dyn Fn(usize) + Send + Sync),
    ) -> Result<Option<usize>> {
        *self.offered.lock().expect("the record is not poisoned") = Some((items, start));
        for row in &self.walk {
            preview(*row);
        }
        Ok(self.then)
    }

    fn theme(&self) -> Theme {
        self.theme
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn set_theme(&self, theme: Theme) -> Result<()> {
        if self.refuse_theme {
            return Err(Error::Other("the screen is gone".to_owned()));
        }
        self.shown
            .lock()
            .expect("the record is not poisoned")
            .push(theme.name().to_owned());
        *self.theme.lock().expect("the record is not poisoned") = theme;
        Ok(())
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.manager.clone()
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        Some(self.manager.clone())
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

async fn theme_command(surface: &Themed, args: &str) {
    let commands = builtins();
    named(&commands, "theme")
        .expect("`/theme` is a command")
        .run(args, surface, Fake::ready())
        .await
        .expect("`/theme` answers rather than failing");
}

/// A name is saved to the user config as a JSON string and drawn at once; the
/// words say which theme it is now.
#[tokio::test]
async fn theme_with_a_name_saves_it_and_draws_in_it() {
    let surface = Themed::over(ThemeManager::new());
    theme_command(&surface, "light-high-contrast").await;
    assert_eq!(
        surface.manager.writes(),
        vec![("theme".to_owned(), "\"light-high-contrast\"".to_owned())]
    );
    assert_eq!(surface.shown(), ["light-high-contrast"]);
    assert_eq!(surface.said(), ["The theme is now light-high-contrast"]);
}

/// A theme named only by digits would be written as a number if it were
/// handed over as bare text, and the config would then refuse it.
#[tokio::test]
async fn theme_writes_a_name_of_digits_as_a_string() {
    let surface = Themed::over(ThemeManager::new().with_user("2024", None));
    theme_command(&surface, "2024").await;
    assert_eq!(
        surface.manager.writes(),
        vec![("theme".to_owned(), "\"2024\"".to_owned())]
    );
    assert_eq!(surface.now(), "2024");
}

/// Anything that is not a theme is refused with the names that are, and
/// nothing is written or drawn.
#[tokio::test]
async fn theme_with_an_unknown_name_changes_nothing_and_lists_the_themes() {
    let surface = Themed::over(ThemeManager::new().with_user("dusk", None));
    for name in ["solarized", "Dark", "../dark"] {
        theme_command(&surface, name).await;
    }
    assert!(surface.manager.writes().is_empty());
    assert!(surface.shown().is_empty());
    assert_eq!(surface.now(), "dark");
    for said in surface.said() {
        assert!(said.starts_with("No theme is named "), "{said}");
        assert!(
            said.ends_with(
                "The themes are dark, light, dark-high-contrast, \
                     light-high-contrast, ansi, dusk"
            ),
            "{said}"
        );
    }
}

/// A user theme whose file does not load is listed, but it cannot be chosen.
#[tokio::test]
async fn theme_refuses_a_file_that_does_not_load() {
    let surface = Themed::over(
        ThemeManager::new().with_user("broken", Some("sets accent to `red`, not #rrggbb")),
    );
    theme_command(&surface, "broken").await;
    assert!(surface.manager.writes().is_empty());
    assert!(surface.shown().is_empty());
    assert_eq!(
        surface.said(),
        ["The theme broken cannot be used: sets accent to `red`, not #rrggbb"]
    );
}

/// The save comes first: a config that cannot be written leaves the screen as
/// it was, so the colours never say something the file does not.
#[tokio::test]
async fn theme_that_cannot_be_saved_is_not_drawn() {
    let mut manager = ThemeManager::new();
    manager.refusal = Some("the file is read-only".to_owned());
    let surface = Themed::over(manager);
    theme_command(&surface, "light").await;
    assert!(surface.shown().is_empty());
    assert_eq!(surface.now(), "dark");
    assert_eq!(
        surface.said(),
        ["The theme could not be saved: the file is read-only"]
    );
}

/// A surface with nothing to redraw says so rather than claiming the theme
/// applied.
#[tokio::test]
async fn theme_a_surface_cannot_draw_is_reported() {
    let mut surface = Themed::over(ThemeManager::new());
    surface.refuse_theme = true;
    theme_command(&surface, "light").await;
    assert_eq!(
        surface.said(),
        ["The theme could not be applied: the screen is gone"]
    );
}

/// A theme the environment or `-c` selects outranks the saved one at the next
/// start, which a person who just saved it would otherwise not expect.
#[tokio::test]
async fn theme_says_when_something_outranks_the_saved_theme() {
    let mut manager = ThemeManager::new();
    manager.list.overridden_by = Some("SERVO_THEME".to_owned());
    let surface = Themed::over(manager);
    theme_command(&surface, "light").await;
    let said = surface.said();
    assert!(
        said[0].starts_with("The theme is now light\n\n"),
        "{said:?}"
    );
    assert!(
        said[0].contains("SERVO_THEME outranks the saved theme"),
        "{said:?}"
    );
    assert_eq!(surface.manager.writes().len(), 1, "it is still saved");
}

/// With no name the list opens on the theme in use, marks it and a person's
/// own files, and shows each theme as the cursor reaches it. Enter on a row
/// saves it and leaves it on the screen.
#[tokio::test]
async fn theme_with_no_name_previews_each_row_and_keeps_the_one_taken() {
    let surface =
        Themed::over(ThemeManager::new().with_user("dusk", None)).choosing(&[1, 2, 5], Some(5));
    theme_command(&surface, "").await;
    let (items, start) = surface
        .offered
        .lock()
        .expect("the record is not poisoned")
        .clone()
        .expect("the list was offered");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "dark",
            "light",
            "dark-high-contrast",
            "light-high-contrast",
            "ansi",
            "dusk"
        ]
    );
    assert_eq!(start, 0, "it opens on the theme in use");
    assert_eq!(items[0].trailing.as_deref(), Some("in use"));
    assert_eq!(items[5].trailing.as_deref(), Some("yours"));
    assert_eq!(items[1].trailing, None);
    assert_eq!(
        surface.shown(),
        ["light", "dark-high-contrast", "dusk", "dusk"],
        "each row the cursor reached, then the one taken"
    );
    assert_eq!(
        surface.manager.writes(),
        vec![("theme".to_owned(), "\"dusk\"".to_owned())]
    );
    assert_eq!(surface.now(), "dusk");
    assert_eq!(surface.said(), ["The theme is now dusk"]);
}

/// The list opens on the theme that is in use now, which a `/theme` earlier in
/// the session may have changed from the one config names.
#[tokio::test]
async fn theme_list_opens_on_the_theme_in_use() {
    let surface = Themed::over(ThemeManager::new());
    *surface.theme.lock().expect("the record is not poisoned") =
        Theme::builtin("ansi").expect("a built-in");
    theme_command(&surface, "").await;
    let (items, start) = surface
        .offered
        .lock()
        .expect("the record is not poisoned")
        .clone()
        .expect("the list was offered");
    assert_eq!(start, 4);
    assert_eq!(items[4].trailing.as_deref(), Some("in use"));
}

/// Esc puts back the theme the list was opened on and saves nothing, however
/// far the cursor went.
#[tokio::test]
async fn theme_list_backed_out_of_restores_the_original_and_writes_nothing() {
    let surface = Themed::over(ThemeManager::new()).choosing(&[1, 2], None);
    theme_command(&surface, "").await;
    assert_eq!(surface.shown(), ["light", "dark-high-contrast", "dark"]);
    assert_eq!(surface.now(), "dark");
    assert!(surface.manager.writes().is_empty());
    assert!(surface.said().is_empty(), "backing out says nothing");
}

/// A file shadowed by a built-in of the same name is listed, but it is not the
/// theme in use and the list does not open on it.
#[tokio::test]
async fn theme_list_marks_the_built_in_in_use_and_not_the_file_it_shadows() {
    let surface = Themed::over(ThemeManager::new().with_user(
        "dark",
        Some("shadowed by the built-in theme of the same name"),
    ));
    theme_command(&surface, "").await;
    let (items, start) = surface
        .offered
        .lock()
        .expect("the record is not poisoned")
        .clone()
        .expect("the list was offered");
    assert_eq!(start, 0);
    assert_eq!(items[0].trailing.as_deref(), Some("in use"));
    assert_eq!(items[5].label, "dark");
    assert_eq!(items[5].trailing.as_deref(), Some("yours"));
    assert!(
        items[5].detail.is_some(),
        "the row says why it cannot be used"
    );
}

/// Taking the shadowed file's row is refused, although its name is a built-in's:
/// Enter on a row that says it cannot be used changes and writes nothing.
#[tokio::test]
async fn theme_list_taking_a_shadowed_row_refuses_it_and_writes_nothing() {
    let surface = Themed::over(ThemeManager::new().with_user(
        "dark",
        Some("shadowed by the built-in theme of the same name"),
    ))
    .choosing(&[], Some(5));
    *surface.theme.lock().expect("the record is not poisoned") =
        Theme::builtin("light").expect("a built-in");
    theme_command(&surface, "").await;
    assert_eq!(surface.now(), "light", "the theme in use stays");
    assert!(surface.manager.writes().is_empty());
    assert_eq!(
        surface.said(),
        ["The theme dark cannot be used: shadowed by the built-in theme of the same name"]
    );
}

/// A row that cannot be used shows the theme in use while the cursor is on
/// it, not whichever theme the cursor passed over before it.
#[tokio::test]
async fn theme_list_row_with_an_error_previews_the_original() {
    let surface = Themed::over(ThemeManager::new().with_user("broken", Some("no extends")))
        .choosing(&[1, 5], None);
    theme_command(&surface, "").await;
    assert_eq!(surface.shown(), ["light", "dark", "dark"]);
    let (items, _) = surface
        .offered
        .lock()
        .expect("the record is not poisoned")
        .clone()
        .expect("the list was offered");
    assert_eq!(
        items[5].detail.as_deref(),
        Some("Cannot be used: no extends")
    );
}

/// Taking a row that cannot be used puts the original back and says why.
#[tokio::test]
async fn theme_list_taking_a_broken_row_restores_the_original() {
    let surface = Themed::over(ThemeManager::new().with_user("broken", Some("no extends")))
        .choosing(&[1], Some(5));
    theme_command(&surface, "").await;
    assert_eq!(surface.now(), "dark");
    assert!(surface.manager.writes().is_empty());
    assert_eq!(
        surface.said(),
        ["The theme broken cannot be used: no extends"]
    );
}

/// A save that fails after the person took a row puts the original back: the
/// preview was never a promise.
#[tokio::test]
async fn theme_list_that_cannot_save_restores_the_original() {
    let mut manager = ThemeManager::new();
    manager.refusal = Some("the file is read-only".to_owned());
    let surface = Themed::over(manager).choosing(&[1], Some(1));
    theme_command(&surface, "").await;
    assert_eq!(surface.now(), "dark");
    assert_eq!(
        surface.said(),
        ["The theme could not be saved: the file is read-only"]
    );
}

/// `--help` after a command or any of its forms explains it and changes nothing.
#[test]
fn the_help_flag_explains_each_form() {
    let docs = crate::surface::listed(&shipped());
    for (args, path) in [
        ("--help", "permissions"),
        ("manual -h", "permissions manual"),
        ("rm --help", "permissions forget"),
        ("list --help", "permissions ls"),
    ] {
        let asked = help_path(&docs, "permissions", args);
        assert_eq!(asked.as_deref(), Some(path), "{args}");
        let page = help_page(&docs, path);
        assert!(page.contains(&format!("/{path}")), "{args}: {page}");
    }
    assert_eq!(
        help_path(&docs, "permissions", "forget git --help"),
        None,
        "a glob can hold the flag"
    );
}

/// The flag asks for help only where a subcommand name could stand.
#[test]
fn a_help_flag_right_after_the_command_names_its_help() {
    let docs = vec![
        doc("new", "", "Start again").with_aliases(vec!["clear".to_owned()]),
        doc("jobs", "[list | kill]", "Jobs").with_subcommands(vec![
            doc("kill", "<id>", "Stop one").with_aliases(vec!["stop".to_owned()]),
        ]),
    ];
    let asked = |name: &str, args: &str| help_path(&docs, name, args);

    assert_eq!(asked("new", "--help").as_deref(), Some("new"));
    assert_eq!(asked("new", "-h").as_deref(), Some("new"));
    assert_eq!(asked("clear", "-h").as_deref(), Some("new"));
    assert_eq!(asked("jobs", "kill --help").as_deref(), Some("jobs kill"));
    assert_eq!(asked("jobs", "stop -h 12").as_deref(), Some("jobs kill"));
}

/// A flag further along the line is part of the text the command was given.
#[test]
fn a_help_flag_inside_the_arguments_is_left_to_the_command() {
    let docs = vec![
        doc("btw", "<question>", "Ask aside"),
        doc("jobs", "[kill]", "Jobs").with_subcommands(vec![doc("kill", "<id>", "Stop one")]),
    ];

    assert_eq!(help_path(&docs, "btw", "what does --help do"), None);
    assert_eq!(help_path(&docs, "jobs", "kill 3 --help"), None);
    assert_eq!(help_path(&docs, "btw", "--helpful"), None);
    assert_eq!(help_path(&docs, "btw", ""), None);
    assert_eq!(help_path(&docs, "nonesuch", "--help"), None);
}

/// A home where a session can be kept, and which one was.
#[derive(Default)]
struct Kept {
    asked: Mutex<Vec<(String, bool)>>,
    refuses: bool,
}

#[async_trait]
impl StorageAdmin for Kept {
    async fn storage(&self) -> Result<StorageReport> {
        Ok(StorageReport::default())
    }

    async fn trim(&self, _: TrimRequest) -> Result<TrimReport> {
        Ok(TrimReport::new(0))
    }

    async fn keep(&self, session: &SessionId, kept: bool) -> Result<bool> {
        if self.refuses {
            return Err(Error::Invalid("the disk is full".to_owned()));
        }
        let mut asked = self.asked.lock().expect("the record is not poisoned");
        let before = asked.last().is_some_and(|(_, kept)| *kept);
        asked.push((session.to_string(), kept));
        Ok(before != kept)
    }
}

/// It is an action before it is a title, by either name of the command.
#[tokio::test]
async fn sessions_keep_acts_on_the_session_on_screen() {
    let storage = Arc::new(Kept::default());
    let mut surface = Said::new();
    surface.storage = Some(Arc::clone(&storage));
    let commands = builtins();
    let command = named(&commands, "sessions").expect("it is a command");
    for line in ["keep", " keep ", "keep off", "keep  off"] {
        let session = Fake::ready();
        command.run(line, &surface, session).await.expect("done");
    }
    let kept: Vec<bool> = {
        let asked = storage.asked.lock().expect("the record is not poisoned");
        asked.iter().map(|(_, kept)| *kept).collect()
    };
    assert_eq!(kept, [true, true, false, false]);
    let said = surface.said();
    for (said, starts) in said.iter().zip([
        "Kept:",
        "This session is kept already",
        "No longer kept",
        "This session was not kept",
    ]) {
        assert!(said.starts_with(starts), "{said}");
    }
    assert_eq!(said.len(), 4);

    let offered = command.completions("ke", &surface, Fake::ready()).await;
    assert_eq!(offered[0].value, "keep");
    let offered = command.completions("keep ", &surface, Fake::ready()).await;
    assert_eq!(offered[0].value, "keep off");
}

#[tokio::test]
async fn a_session_that_cannot_be_kept_says_why() {
    let mut surface = Said::new();
    let commands = builtins();
    let command = named(&commands, "sessions").expect("it is a command");
    let run = command.run("keep", &surface, Fake::ready()).await;
    assert!(run.is_err(), "nothing here has a disk");
    surface.storage = Some(Arc::new(Kept {
        refuses: true,
        ..Kept::default()
    }));
    let run = command.run("keep", &surface, Fake::ready()).await;
    run.expect("it is said");
    let warned = surface.warned.lock().expect("the record is not poisoned");
    assert!(warned[0].contains("the disk is full"), "{warned:?}");
}
