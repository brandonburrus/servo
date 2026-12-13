//! The slash commands the terminal surface contributes.
//!
//! They are written against [`FrontendServices`] rather than against this
//! crate, so the same `/model` runs in a surface that draws its transcript with
//! another toolkit. Registration is the plugin's job; this is only the list.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_plugin_api::{
    CommandDoc, CreateOpts, Error, FrontendServices, ListFilter, PickItem, Result, ResumeOpts,
    ResumeTarget, SessionHandle, SlashCommand,
};

use crate::frontend::here;

/// The commands this surface contributes, in the order `/help` lists them.
pub(crate) fn builtins() -> Vec<Arc<dyn SlashCommand>> {
    vec![
        Arc::new(Help),
        Arc::new(New),
        Arc::new(Resume),
        Arc::new(Model),
        Arc::new(Quit),
    ]
}

/// `/help`: what this build can be asked to do, command by command.
struct Help;

#[async_trait]
impl SlashCommand for Help {
    fn name(&self) -> &str {
        "help"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "Show this help message, or view the help of a specific command"
    }

    fn details(&self) -> &str {
        "With no argument it lists every command this build has, with the arguments \
         each one takes. With a name it says what that command does, and a command's \
         other spellings reach it too, so `/help q` answers for `/help quit`."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let docs = services.slash_docs();
        match args.trim() {
            // Asked for nothing it answers with the whole list, and asked for a
            // name it answers for that name alone: one list read two ways, so a
            // command that can be typed can be explained.
            "" => services.print(&listing(docs)),
            name => services.print(&explained(&docs, name)),
        }
        Ok(())
    }
}

/// The order `/help` lists commands in: what a session is started with, then what
/// reads or changes it, then the way out. A command a plugin registers is none of
/// these, so it keeps its registered place after them rather than being sorted
/// among them by a name this file does not own.
const LISTED: [&str; 5] = ["new", "resume", "model", "help", "quit"];

/// What `/help` says, from the commands the build registered.
///
/// It is written from the same list the loop routes against, so a command cannot
/// be added without appearing here or removed without leaving. One row per
/// command, two columns and no headers: the command a reader can type, with the
/// arguments it takes, and what asking for it does. An alias is a spelling of that
/// command rather than a command of its own, so it is named once, at the end of
/// the description, where a reader who has already read what the command does
/// learns the shorter way to say it.
fn listing(mut docs: Vec<CommandDoc>) -> String {
    docs.sort_by_key(|doc| {
        LISTED
            .iter()
            .position(|listed| *listed == doc.name)
            .unwrap_or(LISTED.len())
    });
    // An empty header row is how a Markdown table says it has no headers: the
    // surface draws the rows and nothing above them.
    let mut text = String::from("| | |\n| - | - |\n");
    for doc in docs {
        let summary = match doc.aliases.is_empty() {
            true => doc.summary.clone(),
            false => format!("{} (alias: {})", doc.summary, spellings(&doc.aliases)),
        };
        let _ = writeln!(text, "| `{}` | {summary} |", doc.spelled());
    }
    text
}

/// What `/help <name>` says about one command.
///
/// The name is resolved the way the prompt resolves it, aliases included, so what
/// can be typed can be asked about. A spelling nothing answers to is reported as a
/// name nobody has rather than as a failure, because the person is looking for
/// something they saw somewhere: the list that has it is a keystroke away.
fn explained(docs: &[CommandDoc], name: &str) -> String {
    let wanted = name.trim().trim_start_matches('/').to_lowercase();
    let Some(doc) = docs
        .iter()
        .find(|doc| doc.name == wanted || doc.aliases.contains(&wanted))
    else {
        return format!(
            "There is no command named `/{wanted}`; `/help` lists the ones this build has"
        );
    };
    let mut text = format!("**`{}`**\n\n{}", doc.spelled(), doc.summary);
    if !doc.details.is_empty() {
        let _ = write!(text, "\n\n{}", doc.details);
    }
    if !doc.aliases.is_empty() {
        let _ = write!(text, "\n\nOther spellings: {}", spellings(&doc.aliases));
    }
    text
}

/// How a list of aliases reads inside a sentence: `` `/exit`, `/q` ``.
fn spellings(aliases: &[String]) -> String {
    aliases
        .iter()
        .map(|alias| format!("`/{alias}`"))
        .collect::<Vec<String>>()
        .join(", ")
}

/// `/new`: a session of its own, with nothing carried over but this surface.
struct New;

#[async_trait]
impl SlashCommand for New {
    fn name(&self) -> &str {
        "new"
    }

    fn summary(&self) -> &str {
        "Start a fresh session in this directory and switch to it"
    }

    fn details(&self) -> &str {
        "The session starts in this directory with a log of its own. Nothing is \
         carried over but the surface: the transcript this one showed stays out of \
         the new session, and the session it replaces is closed when the switch \
         finishes."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let opened = services
            .manager()
            .create(CreateOpts::none().with_cwd(here()?))
            .await?;
        say_warnings(services, &opened.warnings);
        services.switch_to(opened.session).await
    }
}

/// `/resume`: a session this directory already ran.
struct Resume;

#[async_trait]
impl SlashCommand for Resume {
    fn name(&self) -> &str {
        "resume"
    }

    fn summary(&self) -> &str {
        "Open a session this directory already ran"
    }

    fn usage(&self) -> &str {
        "[session-id]"
    }

    fn details(&self) -> &str {
        "With no argument it lists the sessions this directory has run, newest first, \
         and opens the one picked. With an id it opens that session directly and \
         shows no list; a prefix of the id is enough while only one session answers \
         to it. A session another process is writing is reported rather than opened."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let here = here()?;
        let target = match args.trim() {
            "" => match choose(services, &here).await? {
                Some(target) => target,
                None => return Ok(()),
            },
            id => ResumeTarget::from_arg(Some(id)),
        };
        let opts = ResumeOpts::new(target, here);
        match services.manager().resume(opts).await {
            Ok(opened) => {
                say_warnings(services, &opened.warnings);
                services.switch_to(opened.session).await
            }
            // Another process is writing this session, so this one cannot be
            // shown instead: the person is told which process to go back to.
            Err(error @ Error::Locked(_)) => {
                services.print(&format!("{error}"));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

/// The session `name` names, or the one picked out of a list.
async fn choose(
    services: &dyn FrontendServices,
    here: &std::path::Path,
) -> Result<Option<ResumeTarget>> {
    let listed = services.manager().list(ListFilter::in_dir(here)).await?;
    // A session the walk had to leave out is named before the list is shown: the
    // one the person is looking for may be the one that could not be read.
    say_warnings(services, &listed.warnings);
    if listed.entries.is_empty() {
        services.print("There is no session in this directory to resume");
        return Ok(None);
    }
    let items = listed
        .entries
        .iter()
        .map(|meta| {
            // The title says which session this is and the id says which one it
            // is to `--resume`; a session that was never titled is still named by
            // what it is rather than by the id twice.
            let label = meta
                .title
                .clone()
                .unwrap_or_else(|| "Untitled session".to_owned());
            PickItem::new(label)
                .with_detail(format!("{} · {}", when(&meta.updated_at), meta.model))
                .with_trailing(meta.id.to_string())
        })
        .collect();
    let Some(at) = services.pick("Resume which session?", items).await? else {
        return Ok(None);
    };
    Ok(listed
        .entries
        .get(at)
        .map(|meta| ResumeTarget::Id(meta.id.to_string())))
}

/// The months a row can say, in the order a calendar has them.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// How a session's last change reads beside its name.
///
/// A row is a choice between sessions, and two sessions of the same afternoon are
/// told apart by the time and not by the date; two from different weeks are told
/// apart by the date. So a session touched today shows the time it was touched,
/// one from this year shows its day, and one older than that carries its year too.
/// The stamp is the store's, and the store keeps UTC.
fn when(stamp: &str) -> String {
    when_at(stamp, today())
}

/// [`when`] against a clock the caller supplies, in days since the epoch.
fn when_at(stamp: &str, today: i64) -> String {
    let Some((day, clock)) = stamp.split_once('T') else {
        return stamp.to_owned();
    };
    let mut parts = day.split('-');
    let (Some(year), Some(month), Some(date)) = (parts.next(), parts.next(), parts.next()) else {
        return stamp.to_owned();
    };
    let (Ok(year), Ok(month), Ok(date)) = (
        year.parse::<i64>(),
        month.parse::<usize>(),
        date.parse::<i64>(),
    ) else {
        return stamp.to_owned();
    };
    if !(1..=12).contains(&month) {
        return stamp.to_owned();
    }
    let ago = today - days(year, month as i64, date);
    if ago == 0 {
        return clock.get(..5).unwrap_or(clock).to_owned();
    }
    let month = MONTHS[month - 1];
    // The calendar year, not the last twelve months: a session from January says
    // its day in December and its year in January, which is the year the reader is
    // counting in, not a window counting back from today.
    match year == year_of(today) {
        true => format!("{month} {date}"),
        false => format!("{month} {date} {year}"),
    }
}

/// The day a clock says it is, in days since the epoch, which is the unit [`when`]
/// compares in. A stamp the clock cannot be read for is treated as today, so a
/// machine with no clock at all still lists its sessions.
fn today() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| (since.as_secs() / 86_400) as i64)
}

/// The calendar year a day count falls in.
fn year_of(today: i64) -> i64 {
    let mut year = 1970 + today.div_euclid(365);
    while days(year + 1, 1, 1) <= today {
        year += 1;
    }
    while days(year, 1, 1) > today {
        year -= 1;
    }
    year
}

/// Days from the civil calendar, counted from the epoch.
///
/// The store stamps a session with a wall-clock date, and the list compares one
/// date to another; this is that comparison in a day count, which is the one form
/// a date can be subtracted in. It is a dozen lines rather than a dependency for a
/// row that says `14:02`.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// `/model`: which model this session asks.
struct Model;

#[async_trait]
impl SlashCommand for Model {
    fn name(&self) -> &str {
        "model"
    }

    fn summary(&self) -> &str {
        "Show or change the model this session runs"
    }

    fn usage(&self) -> &str {
        "[provider/model]"
    }

    fn details(&self) -> &str {
        "With no argument it reports the model this session will ask: the configured \
         default until the session has run a turn, and the session's own choice after \
         that. With a name it switches the provider and model the session asks; a \
         name that does not resolve leaves the session on the model it had. A switch \
         is applied between turns, so a turn already running has to be interrupted \
         first."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // A model change is applied between turns, so asking for one mid-turn would
        // wait for that turn with the screen frozen and the keys unrouted. The
        // command says so instead of hanging: the turn can be interrupted with Esc,
        // and the change then goes through.
        if running(&*session).await {
            services.print(
                "This session is running a turn; interrupt it with Esc, then change the model",
            );
            return Ok(());
        }
        let wanted = match args.trim() {
            // Asked for nothing, the command answers rather than prompting: the
            // model in use is a fact about the session, and the one place to read
            // it should not be a menu that changes it. It is the session's answer
            // and not the log's, so a session that has not sent a turn yet — the
            // state every surface opens in — still reports the model it would ask.
            "" => {
                let model = session.model();
                services.print(&match model.is_empty() {
                    true => "No model is known for this session".to_owned(),
                    false => format!("Model is currently set to `{model}`"),
                });
                return Ok(());
            }
            name => name.to_owned(),
        };
        // A model that does not resolve leaves the session on the one it had: the
        // session is the one that decides, so the command asks and reports. The
        // switch can also fail for a reason that has nothing to do with the name,
        // such as the log refusing `model.changed`, so the error is quoted rather
        // than read as a verdict on what was typed.
        match session.set_model(&wanted).await {
            Ok(info) => services.print(&format!("The model is now `{}`", info.model)),
            Err(error) => {
                services.print(&format!(
                    "The model could not be switched to `{wanted}`: {error}"
                ));
            }
        }
        Ok(())
    }
}

/// Whether a turn is in flight, asked of the session and not of the screen.
///
/// The log only gains a turn's reason once it is over, and a turn whose hooks are
/// still running has not committed `turn.started` yet: neither is the question a
/// command is asking. `wait_idle` is: it hands back the turn that ended and stays
/// pending while one runs, so a probe of no duration tells them apart without
/// waiting for the turn to finish.
pub(crate) async fn running(session: &dyn SessionHandle) -> bool {
    tokio::time::timeout(std::time::Duration::ZERO, session.wait_idle())
        .await
        .is_err()
}

/// `/quit`: leave, closing the session the way a finished turn does.
struct Quit;

#[async_trait]
impl SlashCommand for Quit {
    fn name(&self) -> &str {
        "quit"
    }

    fn aliases(&self) -> &[&str] {
        &["exit", "q"]
    }

    fn summary(&self) -> &str {
        "Leave the surface"
    }

    fn details(&self) -> &str {
        "The session is closed the way a finished turn closes it, so resuming it later \
         picks up where this surface left off."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.quit();
        Ok(())
    }
}

/// What a resumed session wanted said before it is shown.
fn say_warnings(services: &dyn FrontendServices, warnings: &[String]) {
    for warning in warnings {
        services.print(warning);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use servo_plugin_api::{
        ChildSpec, EndReason, EventStream, ModelInfo, SessionManager, Spawned, TurnOutcome,
    };
    use servo_protocol::{SessionId, SessionSnapshot, TurnId, TurnReason};

    use super::*;
    use crate::surface::named;

    /// A session that is either mid-turn forever or idle the moment it is asked,
    /// and that records the model each switch asked for.
    ///
    /// Busy is "`wait_idle` is pending", which is the question `running` asks and
    /// the one a startup hook turn answers the same way: the turn has started as
    /// far as the session is concerned, whether or not `turn.started` is logged.
    struct Fake {
        busy: bool,
        current: Option<(String, String)>,
        switches: Mutex<Vec<String>>,
    }

    impl Fake {
        fn ready() -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: None,
                switches: Mutex::new(Vec::new()),
            })
        }

        /// An idle session that would ask a model and has sent no turn yet,
        /// which is what `/model` with nothing after it reports.
        fn showing(provider: &str, model: &str) -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: Some((provider.to_owned(), model.to_owned())),
                switches: Mutex::new(Vec::new()),
            })
        }

        fn mid_turn() -> Arc<Self> {
            Arc::new(Self {
                busy: true,
                current: None,
                switches: Mutex::new(Vec::new()),
            })
        }

        fn switches(&self) -> Vec<String> {
            self.switches
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }
    }

    #[async_trait]
    impl SessionHandle for Fake {
        fn id(&self) -> SessionId {
            SessionId::new("fake")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("this session starts no children".into()))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Other("this session takes no tasks".into()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Other("this session takes no input".into()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Other("this session streams nothing".into()))
        }

        fn model(&self) -> String {
            self.current
                .as_ref()
                .map_or_else(String::new, |(provider, model)| {
                    format!("{provider}/{model}")
                })
        }

        // A session that has been opened and has not sent a turn, which is the
        // state every surface opens in: it has committed no `session.created`
        // yet, so the log names no model. What it would ask is still a fact.
        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            if self.busy {
                return std::future::pending().await;
            }
            Ok(TurnOutcome {
                turn_id: TurnId::new("turn"),
                reason: TurnReason::Completed,
                text: String::new(),
            })
        }

        async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
            self.switches
                .lock()
                .expect("the record is not poisoned")
                .push(spec.to_owned());
            Ok(ModelInfo {
                provider: "fake".into(),
                model: spec.to_owned(),
                api: "fake".into(),
            })
        }
    }

    /// A manager nothing here reaches: `/model` with a name asks the session.
    struct NoManager;

    #[async_trait]
    impl SessionManager for NoManager {
        async fn create(&self, _opts: CreateOpts) -> Result<servo_plugin_api::Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(&self, _opts: ResumeOpts) -> Result<servo_plugin_api::Opened> {
            Err(Error::Other("this manager resumes nothing".into()))
        }

        async fn list(&self, _filter: ListFilter) -> Result<servo_plugin_api::Listing> {
            Ok(servo_plugin_api::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            Ok(())
        }
    }

    /// A surface that only remembers what it was told.
    struct Said {
        manager: Arc<NoManager>,
        said: Mutex<Vec<String>>,
    }

    impl Said {
        fn new() -> Self {
            Self {
                manager: Arc::new(NoManager),
                said: Mutex::new(Vec::new()),
            }
        }

        fn said(&self) -> Vec<String> {
            self.said
                .lock()
                .expect("the record is not poisoned")
                .clone()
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

        async fn ask(&self, _question: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _title: &str, _items: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            self.manager.clone()
        }

        async fn switch_to(&self, _session: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            crate::surface::listed(&builtins())
        }

        fn quit(&self) {}
    }

    /// Every spelling this surface contributes is listed, so `/help` and the
    /// routing are one list read twice — and what can be typed can be asked about.
    #[test]
    fn what_help_lists_is_what_can_be_asked_for() {
        let docs = crate::surface::listed(&builtins());
        let said = listing(docs.clone());
        for doc in &docs {
            assert!(
                said.contains(&format!("`{}`", doc.spelled())),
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
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands));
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
            said.lines().filter(|line| line.starts_with("| `")).count(),
            commands.len(),
            "one row per command: {said}"
        );
    }

    /// `/help` is a table with no headers: two columns, a gap between them, and
    /// nothing above the first command. The first column is the command as it is
    /// typed, arguments included, so the list says what each one takes.
    #[test]
    fn help_is_a_table_without_headers() {
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands));
        let rows: Vec<&str> = said.lines().take(3).collect();
        assert_eq!(rows[0], "| | |", "the header row is empty: {said}");
        assert_eq!(rows[1], "| - | - |", "the delimiter says it is a table");
        assert!(rows[2].starts_with("| `/new` | "), "{:?}", rows[2]);
        assert!(
            said.lines()
                .any(|line| line.starts_with("| `/resume [session-id]` | ")),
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

    /// `/help <name>` answers for the name it is given, an alias or a spelling with
    /// the slash still on it, and says so plainly when the name is not one this
    /// build has.
    #[test]
    fn help_of_a_command_is_that_commands_own_answer() {
        let docs = crate::surface::listed(&builtins());
        let said = explained(&docs, "resume");
        assert!(said.starts_with("**`/resume [session-id]`**"), "{said}");
        assert!(
            said.contains("newest first"),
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
            "There is no command named `/nope`; `/help` lists the ones this build has"
        );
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
            said[0].starts_with("**`/resume [session-id]`**"),
            "{:?}",
            said[0]
        );
        assert!(
            !said[0].contains("| `"),
            "the answer is not the table: {:?}",
            said[0]
        );
    }

    /// The rows a reader's eye walks in the order a session is used: starting
    /// one, coming back to one, the model it asks, this list, and leaving. A
    /// command no built-in owns keeps its registered place after them.
    #[test]
    fn help_lists_the_commands_in_the_order_a_session_uses_them() {
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands));
        let named: Vec<&str> = said
            .lines()
            .skip(2)
            .filter_map(|row| row.split('`').nth(1))
            .map(|spelled| spelled.split_whitespace().next().unwrap_or(spelled))
            .collect();
        assert_eq!(named, vec!["/new", "/resume", "/model", "/help", "/quit"]);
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

    /// Switching the model is asked of the session, and asked of it only when it
    /// has nothing in flight: `set_model` between turns is the one that does not
    /// wait for the turn, so a command running mid-turn says why instead of
    /// freezing the screen until the reply is done.
    #[tokio::test]
    async fn asking_for_a_model_waits_for_the_turn_to_end() {
        let busy = Fake::mid_turn();
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("gpt-5", &surface, busy.clone())
            .await
            .expect("a busy session is not an error");

        assert!(
            busy.switches().is_empty(),
            "the session was asked mid-turn: {:?}",
            busy.switches()
        );
        assert!(
            surface
                .said()
                .iter()
                .any(|said| said.contains("running a turn")),
            "the surface did not say why: {:?}",
            surface.said()
        );
    }

    /// Asked for nothing, `/model` answers instead of prompting: which model a
    /// session runs is a fact about it, and the place to read that fact is not a
    /// menu that changes it. It is the session's fact and not the log's, so a
    /// session that has sent no turn yet still names the model it would ask.
    #[tokio::test]
    async fn a_bare_model_command_says_which_model_is_set() {
        let idle = Fake::showing("anthropic", "claude-sonnet-5");
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("", &surface, idle.clone())
            .await
            .expect("reading the model is not an error");

        assert_eq!(
            idle.switches(),
            Vec::<String>::new(),
            "reading does not switch"
        );
        assert_eq!(
            surface.said(),
            vec!["Model is currently set to `anthropic/claude-sonnet-5`".to_owned()]
        );
    }

    /// A session that cannot say which model it would ask says that, rather than
    /// naming an empty one.
    #[tokio::test]
    async fn a_bare_model_command_with_nothing_to_name_says_so() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("", &surface, Fake::ready())
            .await
            .expect("a fresh session is not an error");

        assert_eq!(
            surface.said(),
            vec!["No model is known for this session".to_owned()]
        );
    }

    /// An idle session is asked for the model the command was given, and the
    /// surface says which one it ended up on.
    #[tokio::test]
    async fn an_idle_session_is_switched_to_the_model_it_was_told() {
        let idle = Fake::ready();
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("gpt-5", &surface, idle.clone())
            .await
            .expect("switching an idle session is not an error");

        assert_eq!(idle.switches(), vec!["gpt-5".to_owned()]);
        assert!(
            surface.said().iter().any(|said| said.contains("`gpt-5`")),
            "the surface did not say what it switched to: {:?}",
            surface.said()
        );
    }

    /// A probe of no duration is how a command tells a running turn from an idle
    /// session without waiting for either.
    #[tokio::test]
    async fn a_running_turn_is_told_apart_from_an_idle_session() {
        assert!(running(&*Fake::mid_turn()).await, "a turn is in flight");
        assert!(!running(&*Fake::ready()).await, "nothing is in flight");
    }
}
