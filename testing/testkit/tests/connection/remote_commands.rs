//! The slash commands of a session in another process, run by the surface in front of a
//! person as if they were its own.
//!
//! A command is run twice where it can be: at the session itself, and over a connection.
//! The person in front of either is to see the same.

use std::collections::VecDeque;

use futures::future::BoxFuture;
use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::protocol::SessionId;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Diagram, DiagramBox, DiagramEnd, DiagramLink, FilledInputs,
    FormInput, HelpEntry, HelpSection, HelpTopic, InputForm, InputTakes, OpenPage, PageAct,
    PageAnswer, PageChoice, PageContent, PageField, PagePreview, PageQuestion, SessionDriver as _,
    SlashCommandOptions, StoredSession,
};
use tokio::sync::Notify;

use super::remote::{eventually, joined};
use super::scripted::{Scripted, answer, tell};
use super::*;

/// A person at a surface. They do what the test wrote down, one thing after the other,
/// and then nothing more.
#[derive(Default)]
pub(super) struct Person {
    saw: Arc<Mutex<Vec<String>>>,
    does: Arc<Mutex<VecDeque<&'static str>>>,
    asides: Mutex<Vec<BoxFuture<'static, Result<String>>>>,
}

impl Person {
    fn who(does: &[&'static str]) -> Self {
        Self {
            does: Arc::new(Mutex::new(does.iter().copied().collect())),
            ..Self::default()
        }
    }

    fn sees(&self, what: impl Into<String>) {
        self.saw.lock().unwrap().push(what.into());
    }

    fn saw(&self) -> Vec<String> {
        self.saw.lock().unwrap().clone()
    }

    async fn next(&self) -> &'static str {
        let does = self.does.lock().unwrap().pop_front();
        match does {
            Some(does) => does,
            None => std::future::pending().await,
        }
    }

    fn aside(&self) -> BoxFuture<'static, Result<String>> {
        self.asides.lock().unwrap().remove(0)
    }
}

#[async_trait]
impl FrontendServices for Person {
    fn print(&self, markdown: &str) {
        self.sees(markdown);
    }

    fn warn(&self, warning: &Warning) {
        self.sees(format!("warn: {} ({})", warning.message, warning.hint));
    }

    fn notice(&self, kind: NoticeKind, message: &str) {
        self.sees(format!("{}: {message}", kind.as_str()));
    }

    fn progress(&self, kind: NoticeKind, message: &str) {
        self.sees(format!("{} goes on: {message}", kind.as_str()));
    }

    fn done(&self) {
        self.sees("done");
    }

    fn submit(&self, text: String) -> Result<()> {
        self.sees(format!("submit: {text}"));
        Ok(())
    }

    fn submit_as(&self, text: String, line: String) -> Result<()> {
        self.sees(format!("submit: {text}, shown as {line}"));
        Ok(())
    }

    fn fill_prompt(&self, text: &str) -> Result<()> {
        self.sees(format!("fill: {text}"));
        Ok(())
    }

    fn paste_prompt(&self, text: &str) -> Result<()> {
        self.sees(format!("paste: {text}"));
        Ok(())
    }

    async fn aside(&self, title: &str, reply: BoxFuture<'static, Result<String>>) -> Result<()> {
        self.sees(format!("aside: {title}"));
        self.asides.lock().unwrap().push(reply);
        Ok(())
    }

    /// They give the first input what the test says, and leave the form at `leave`.
    async fn fill_in(&self, form: InputForm) -> Result<FilledInputs> {
        let names: Vec<_> = form
            .inputs
            .iter()
            .map(|input| input.name.as_str())
            .collect();
        self.sees(format!("form: {} {}", form.title, names.join(", ")));
        let does = self.next().await;
        let values = [(names[0].to_owned(), vec![does.to_owned()])];
        Ok(FilledInputs::new(does != "leave", values.into()))
    }

    async fn show_agent(&self, agent: &SessionId) -> Result<()> {
        self.sees(format!("agent: {agent}"));
        match self.next().await {
            "gone" => Err(Error::Invalid("that agent is gone".to_owned())),
            _ => Ok(()),
        }
    }

    async fn ask(&self, question: &str) -> Result<String> {
        self.sees(format!("ask: {question}"));
        Ok(self.next().await.to_owned())
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        let rows: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        self.sees(format!("pick: {title} {}", rows.join(", ")));
        Ok(self.next().await.parse().ok())
    }

    async fn page(&self, page: Page) -> Result<()> {
        let rows = match &page.content {
            PageContent::Table { columns, rows } => {
                self.sees(format!("page: {} {}", page.title, columns.join(", ")));
                rows.clone()
            }
            PageContent::Browser { browser, sheets } => {
                self.sees(format!("page: {} {browser:?}", page.title));
                loop {
                    let does = match self.next().await {
                        "close" => return Ok(()),
                        does => does,
                    };
                    let sheets = sheets.clone();
                    let read = tokio::task::spawn_blocking(move || match does.parse() {
                        Ok(row) => format!("{:?}", sheets.read(row, Sheet::Records)),
                        Err(_) => format!("{does} is in {:?}", sheets.find(does)),
                    });
                    self.sees(read.await.unwrap());
                }
            }
            content => {
                self.sees(format!("page: {} {content:?}", page.title));
                Vec::new()
            }
        };
        loop {
            let row = match self.next().await {
                "close" => return Ok(()),
                "refuse" => return Err(Error::Invalid("there is no room".to_owned())),
                row => rows[row.parse::<usize>().unwrap()].clone(),
            };
            let detail = tokio::task::spawn_blocking(move || {
                let detail = row.detail.as_ref().map(|detail| detail.text().into_owned());
                format!("{} opens {detail:?}", row.cells.join(", "))
            });
            self.sees(detail.await.unwrap());
        }
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        self.sees(format!("opens: {}", page.title));
        if page.title == "Too much" {
            return Err(Error::Invalid("there is no room".to_owned()));
        }
        Ok(Box::new(Looking {
            saw: Arc::clone(&self.saw),
            does: Arc::clone(&self.does),
        }))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("a command reaches the sessions of its host")
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        self.sees(format!("switch: {to:?}"));
        match self.next().await {
            "locked" => Err(Error::Locked("in use".to_owned())),
            id => Ok(Switched::new(id.into()).with_cwd(Some(PathBuf::from("/there")))),
        }
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        unreachable!("a command reads the list of its host")
    }

    fn quit(&self) {
        self.sees("quit");
    }
}

/// A page that is up in front of a [`Person`]. What they do is the action and its row, or
/// the answer to what is asked.
struct Looking {
    saw: Arc<Mutex<Vec<String>>>,
    does: Arc<Mutex<VecDeque<&'static str>>>,
}

impl Looking {
    fn sees(&self, what: String) {
        self.saw.lock().unwrap().push(what);
    }

    async fn does(&self) -> &'static str {
        let does = self.does.lock().unwrap().pop_front();
        match does {
            Some(does) => does,
            None => std::future::pending().await,
        }
    }
}

#[async_trait]
impl OpenPage for Looking {
    async fn next(&self) -> Option<PageAct> {
        match self.does().await {
            "close" => None,
            does => {
                let (action, row) = does.split_once(' ').unwrap();
                Some(PageAct::new(action, vec![row.to_owned()]))
            }
        }
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        let choices: Vec<_> = question
            .choices
            .iter()
            .map(|choice| &choice.label)
            .collect();
        self.sees(format!(
            "asks: {} {choices:?} {:?}",
            question.title, question.error
        ));
        let typed = self.does().await;
        if let Some(preview) = question.field.and_then(|field| field.preview) {
            let read = tokio::task::spawn_blocking(move || preview.read(typed));
            self.sees(format!("{:?}", read.await.unwrap()));
            return Some(PageAnswer::Typed(typed.to_owned()));
        }
        typed.parse().ok().map(PageAnswer::Chosen)
    }

    fn show(&self, page: Page) {
        self.sees(format!("shows: {} {:?}", page.title, page.content));
    }

    fn say(&self, text: &str) {
        self.sees(format!("says: {text}"));
    }
}

impl Drop for Looking {
    fn drop(&mut self) {
        self.sees("it is down".to_owned());
    }
}

/// The command `name` as a surface on `session` has it.
fn command(session: &RemoteSession, name: &str) -> Arc<SlashCommandEntry> {
    let commands = session.slash_commands();
    let named = commands.iter().find(|command| command.name() == name);
    Arc::clone(named.unwrap_or_else(|| panic!("there is no /{name}")))
}

/// Run `/do` as a surface on `session` does.
async fn run(session: &Arc<RemoteSession>, person: &Person) -> Result<()> {
    run_named(session, "do", person).await
}

async fn run_named(session: &Arc<RemoteSession>, name: &str, person: &Person) -> Result<()> {
    let command = command(session, name);
    let own = Arc::clone(session) as Arc<dyn SessionHandle>;
    soon("the command ends", command.run("it well", person, own)).await
}

/// Start `/do` for a person the test goes on watching.
fn start(session: &Arc<RemoteSession>, person: &Arc<Person>) -> JoinHandle<Result<()>> {
    let (session, person) = (Arc::clone(session), Arc::clone(person));
    tokio::spawn(async move {
        let command = command(&session, "do");
        command.run("it well", &*person, session).await
    })
}

/// A surface on `host` that has been told of its commands.
async fn at(host: &Host) -> Arc<RemoteSession> {
    let (session, _left) = joined(host).await;
    eventually("the commands are told", || {
        !session.slash_commands().is_empty()
    })
    .await;
    session
}

/// Run `/do` at the session itself and over a connection, for a person who `does` the
/// same at both, and give what they saw and how it ended.
async fn alike(host: &Host, does: &[&'static str]) -> (Vec<String>, Result<()>) {
    let near = Person::who(does);
    let own = Arc::clone(&host.owner.commands.lock().unwrap()[0]);
    let own = own.run("it well", &near, Arc::clone(&host.session)).await;
    let far = Person::who(does);
    let ended = run(&at(host).await, &far).await;
    assert_eq!(ended, own);
    assert_eq!(far.saw(), near.saw());
    (far.saw(), ended)
}

/// A command with something to say for each of the things a surface asks of one.
struct Rich;

#[async_trait]
impl SlashCommand for Rich {
    fn name(&self) -> &str {
        "rich"
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["r", "wealthy"]
    }

    fn summary(&self) -> &str {
        "Has it all"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn usage(&self) -> &str {
        "[amount]"
    }

    fn details(&self) -> &str {
        "In full."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![CommandDoc::new("more", "Has more").with_usage("<than>")]
    }

    fn help_section(&self) -> Option<HelpSection> {
        let entry = HelpEntry::new("one", "The first").with_insert("/rich one ");
        Some(HelpSection::new("Riches", "What there is.").with_entries(vec![entry]))
    }

    fn cancellable(&self) -> bool {
        true
    }

    fn echoed(&self) -> bool {
        false
    }

    async fn run(
        &self,
        _: &str,
        services: &dyn FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.print("rich");
        Ok(())
    }
}

fn plain() -> Arc<SlashCommandEntry> {
    let nothing = Doing::new(|_, _| Box::pin(async { Ok(()) }));
    Arc::new(SlashCommandEntry::ordinary(Arc::new(nothing)))
}

#[tokio::test]
async fn a_surface_has_the_commands_of_the_host_as_the_host_has_them() {
    let rich = SlashCommandOptions::new()
        .with_kind("Skill")
        .topic(HelpTopic::Files);
    let host = Host::with(Contributed {
        commands: vec![
            plain(),
            Arc::new(SlashCommandEntry::new(Arc::new(Rich), rich)),
        ],
        ..Contributed::default()
    });
    let told = at(&host).await.slash_commands();
    let has = |command: &Arc<SlashCommandEntry>| {
        let aliases = command.aliases().into_iter().map(str::to_owned);
        (
            [command.name(), command.summary(), command.usage()].map(str::to_owned),
            command.details().to_owned(),
            aliases.collect::<Vec<_>>(),
            command.kind().map(str::to_owned),
            (command.subcommands(), command.help_section()),
            command.help_topic(),
            (command.cancellable(), command.echoed()),
            command.is_for_surface(),
        )
    };
    let own = host.owner.commands.lock().unwrap().clone();
    assert_eq!(told.len(), 2);
    for (told, own) in told.iter().zip(&own) {
        assert_eq!(has(told), has(own));
    }
}

#[tokio::test]
async fn what_a_command_says_is_said_by_the_surface_it_was_typed_at() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.progress(NoticeKind::Compaction, "under way");
            services.print("**words**");
            services.warn(&Warning::new("careful", "look twice"));
            services.notice(NoticeKind::Compaction, "smaller");
            services.submit("and now this".to_owned())?;
            services.submit_as("a goal".to_owned(), "/goal a goal".to_owned())?;
            services.done();
            Ok(())
        })
    }));
    let (saw, ended) = alike(&host, &[]).await;
    assert_eq!(
        saw,
        [
            "compaction goes on: under way",
            "**words**",
            "warn: careful (look twice)",
            "compaction: smaller",
            "submit: and now this",
            "submit: a goal, shown as /goal a goal",
            "done",
        ]
    );
    ended.expect("it does");
}

#[tokio::test]
async fn a_line_that_a_command_begins_is_in_the_field_it_was_typed_in() {
    let begins = |fails: bool| {
        Doing::new(move |services, _| {
            Box::pin(async move {
                services.fill_prompt("@docs:guide://money ")?;
                match fails {
                    true => Err(Error::Invalid("no such thing".to_owned())),
                    false => Ok(()),
                }
            })
        })
    };
    let (saw, ended) = alike(&Host::doing(begins(false)), &[]).await;
    assert_eq!(saw, ["fill: @docs:guide://money "]);
    ended.expect("it does");

    let pastes = Doing::new(|services, _| Box::pin(async move { services.paste_prompt("!ls") }));
    let (saw, ended) = alike(&Host::doing(pastes), &[]).await;
    assert_eq!(saw, ["paste: !ls"]);
    ended.expect("it does");

    let host = Host::doing(begins(true));
    let person = Person::default();
    invalid(run(&at(&host).await, &person).await, "no such thing");
    assert!(person.saw().is_empty(), "{:?}", person.saw());
}

#[tokio::test]
async fn what_a_command_asks_is_answered_by_the_person_who_typed_it() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let name = services.ask("Name?").await?;
            let rows = vec![PickItem::new("a"), PickItem::new("b")];
            let row = services.pick("Which?", rows.clone()).await?;
            let none = services.pick("Another?", rows).await?;
            services.print(&format!("{name} {row:?} {none:?}"));
            let new = NewSession::default().with_cwd("/there");
            let switched = services.switch_to(SwitchTo::New(new)).await?;
            services.print(&format!("{} {:?}", switched.id, switched.cwd));
            let stored = SwitchTo::Stored(StoredSession::new("sess_2"));
            let refused = services.switch_to(stored).await;
            services.print(&format!("{refused:?}"));
            Ok(())
        })
    }));
    let does = ["Ada", "1", "none of them", "sess_1", "locked"];
    let (saw, ended) = alike(&host, &does).await;
    ended.expect("it does");
    assert_eq!(
        saw[..4],
        [
            "ask: Name?",
            "pick: Which? a, b",
            "pick: Another? a, b",
            "Ada Some(1) None"
        ]
    );
    assert!(
        saw[5].contains("sess_1") && saw[5].contains("/there"),
        "{saw:?}"
    );
    assert!(saw[7].contains("Locked(\"in use\")"), "{saw:?}");
}

/// A form, the view of an agent, and a diagram are the surface's to show, wherever the
/// command runs.
#[tokio::test]
async fn a_form_an_agent_and_a_diagram_are_shown_from_afar() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let takes = InputTakes::Choice {
                choices: vec!["a".to_owned()],
            };
            let inputs = vec![
                FormInput::new("goal", "What to reach", InputTakes::Text),
                FormInput::new("way", "", takes).or(Some("a".to_owned())),
            ];
            let form = InputForm::new("Workflows", "Improve", inputs);
            let filled = services.fill_in(form.clone()).await?;
            services.print(&format!("{filled:?}"));
            let left = services.fill_in(form).await?;
            services.print(&format!("{left:?}"));
            services.show_agent(&SessionId::new("sess_1")).await?;
            let gone = services.show_agent(&SessionId::new("sess_2")).await;
            services.print(&format!("{gone:?}"));
            let boxes = vec![DiagramBox::new("1", "Plan"), DiagramBox::new("2", "Do")];
            let links = vec![DiagramLink::new(DiagramEnd::Box(0), DiagramEnd::Box(1))];
            let diagram = Diagram::new(boxes, Vec::new(), links);
            services.page(Page::diagram("Improve", diagram)).await
        })
    }));
    let does = ["faster", "leave", "closes", "gone", "close"];
    let (saw, ended) = alike(&host, &does).await;
    ended.expect("it does");
    assert_eq!(saw[0], "form: Improve goal, way");
    assert!(
        saw[1].contains("sent: true") && saw[1].contains("faster"),
        "{saw:?}"
    );
    assert!(saw[3].contains("sent: false"), "{saw:?}");
    assert_eq!(saw[4], "agent: sess_1");
    assert!(saw[6].contains("that agent is gone"), "{saw:?}");
    assert!(
        saw[7].contains("Plan") && saw[7].contains("Box(1)"),
        "{saw:?}"
    );
}

#[tokio::test]
async fn a_page_reads_what_is_behind_a_row_when_the_person_opens_it() {
    let read = Arc::new(AtomicU32::new(0));
    let counts = Arc::clone(&read);
    let host = Host::doing(Doing::new(move |services, _| {
        let counts = Arc::clone(&counts);
        Box::pin(async move {
            let rows = vec![
                PageRow::new(["m1", "user"]).with_detail_lazy(move || {
                    counts.fetch_add(1, Ordering::Relaxed);
                    "the record".to_owned()
                }),
                PageRow::new(["m2"]),
            ];
            services
                .page(Page::table("Messages", ["id", "from"], rows))
                .await?;
            services.page(Page::text("Prompt", "words")).await?;
            let part = PagePart::Rule;
            services.page(Page::parts("Prompt", vec![part])).await?;
            // One the surface cannot show is the command's to deal with.
            let refused = services.page(Page::text("Too much", "words")).await;
            services.print(&format!("{refused:?}"));
            services.page(Page::text("Too much", "words")).await
        })
    }));
    let remote = at(&host).await;
    let person = Arc::new(Person::who(&["1"]));
    let ending = start(&remote, &person);
    eventually("the second row is opened", || person.saw().len() == 2).await;
    assert_eq!(person.saw(), ["page: Messages id, from", "m2 opens None"]);
    assert_eq!(read.load(Ordering::Relaxed), 0, "nobody opened the first");
    ending.abort();

    let does = ["0", "1", "close", "close", "close", "refuse", "refuse"];
    let (saw, ended) = alike(&host, &does).await;
    assert_eq!(saw[1], "m1, user opens Some(\"the record\")");
    invalid(ended, "there is no room");
}

/// What is behind the rows of a page to look through is read and searched where the
/// session is, and only when the person does it.
#[tokio::test]
async fn a_page_to_look_through_is_the_same_page_from_afar() {
    let source = Behind::default();
    let read = Arc::clone(&source.0);
    let host = Host::doing(Doing::new(move |services, _| {
        let page = Page::browser("Look", behind(), source.clone());
        Box::pin(async move { services.page(page).await })
    }));
    let (saw, ended) = alike(&host, &["0", "said", "close"]).await;
    assert_eq!(ended, Ok(()));
    assert!(saw[1].contains("Records of 0"), "{saw:?}");
    assert_eq!(saw[2], "said is in [1]");
    assert_eq!(read.load(Ordering::Relaxed), 4, "twice in each process");
}

/// What the person does on a page that stays up reaches the command, and what the command
/// asks, shows and says there reaches them.
#[tokio::test]
async fn a_command_goes_on_while_its_page_is_up() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let page = services
                .open_page(Page::browser("Look", behind(), Behind::default()))
                .await?;
            while let Some(act) = page.next().await {
                let row = act.row().unwrap_or_default().to_owned();
                let choices = vec![PageChoice::new("Yes"), PageChoice::new("No")];
                let sure = PageQuestion::new(format!("{} {row}?", act.action));
                let chosen = page.ask(sure.with_choices(choices)).await;
                page.say(&format!("{chosen:?}"));
                let says = |text: &str| vec![PagePart::note(format!("{text} is new"))];
                let field = PageField::new("").with_preview(Some(PagePreview::new(says)));
                let name = PageQuestion::new("Name?")
                    .with_field(Some(field))
                    .with_error(Some("Say it".to_owned()));
                if let Some(PageAnswer::Typed(name)) = page.ask(name).await {
                    page.show(Page::text(name, "words"));
                }
            }
            Ok(())
        })
    }));
    let does = ["stop one", "1", "Ada", "stop two", "never", "Bob", "close"];
    let (saw, ended) = alike(&host, &does).await;
    assert_eq!(ended, Ok(()));
    assert_eq!(
        saw[..6],
        [
            "opens: Look",
            "asks: stop one? [\"Yes\", \"No\"] None",
            "says: Some(Chosen(1))",
            "asks: Name? [] Some(\"Say it\")",
            "[Note { text: \"Ada is new\" }]",
            "shows: Ada Text(\"words\")",
        ]
    );
    assert_eq!(saw[7], "says: None", "they went back");
    assert_eq!(saw.last().map(String::as_str), Some("it is down"));
}

/// Dropping the page takes it down while the command goes on. A surface that cannot show
/// one says so, and the command hears that nobody looks at it.
#[tokio::test]
async fn a_page_goes_when_the_command_is_done_with_it() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let page = services.open_page(Page::text("One", "words")).await?;
            page.say("bye");
            drop(page);
            services.print("still at it");
            Ok(())
        })
    }));
    let person = Person::default();
    run(&at(&host).await, &person).await.expect("it goes on");
    let saw = person.saw();
    assert_eq!(saw[..2], ["opens: One", "says: bye"]);
    for seen in ["still at it", "it is down"] {
        assert!(saw.iter().any(|saw| saw == seen), "{saw:?}");
    }

    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let page = services.open_page(Page::text("Too much", "words")).await?;
            let act = page.next().await;
            services.print(&format!("{act:?}"));
            Ok(())
        })
    }));
    let person = Person::default();
    run(&at(&host).await, &person).await.expect("it goes on");
    let saw = person.saw();
    assert!(saw[1].contains("there is no room"), "{saw:?}");
    assert_eq!(saw[2], "None");
}

/// A command that waits for the person and for something else at once misses nothing the
/// person does.
#[tokio::test]
async fn an_act_is_not_lost_to_a_wait_that_was_dropped() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let page = services.open_page(Page::text("One", "words")).await?;
            loop {
                tokio::select! {
                    biased;
                    () = tokio::task::yield_now() => {}
                    act = page.next() => match act {
                        Some(act) => services.print(&act.action),
                        None => return Ok(()),
                    },
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
    }));
    let person = Person::who(&["a 1", "b 1", "c 1", "close"]);
    run(&at(&host).await, &person).await.expect("it ends");
    assert_eq!(person.saw(), ["opens: One", "a", "b", "c", "it is down"]);
}

/// The person who runs a command sees whether it did its work as they would have in one
/// process: from what it did, and from its word where nothing else says so.
#[tokio::test]
async fn a_surface_is_told_that_a_command_did_its_work_only_when_it_did() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.notice(NoticeKind::Feedback, "no");
            Ok(())
        })
    }));
    let (saw, _) = alike(&host, &[]).await;
    assert_eq!(saw, ["feedback: no"]);

    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.done();
            Err(Error::Invalid("and yet".to_owned()))
        })
    }));
    let person = Person::default();
    invalid(run(&at(&host).await, &person).await, "and yet");
    assert!(person.saw().is_empty(), "a failure says enough");

    // A host that answers as one did before it could say so has not said it.
    let (mut host, session) = Scripted::join().await;
    host.say(&[commands(&["do"])]).await;
    eventually("it is told", || session.slash_commands().len() == 1).await;
    let person = Arc::new(Person::default());
    let ending = start(&session, &person);
    let call = host.asked("slash.run").await;
    host.answer(&call, serde_json::json!({"outcome": "done"}))
        .await;
    soon("it ends", ending).await.unwrap().expect("it is done");
    assert!(person.saw().is_empty());
}

#[tokio::test]
async fn a_command_that_fails_says_why_and_sends_nothing() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.submit("never".to_owned())?;
            Err(Error::Invalid("no such thing".to_owned()))
        })
    }));
    let person = Person::default();
    invalid(run(&at(&host).await, &person).await, "no such thing");
    assert!(person.saw().is_empty(), "{:?}", person.saw());

    let host = Host::doing(Doing::new(|_, _| panic!("a bug")));
    let failed = run(&at(&host).await, &Person::default()).await;
    let failed = failed.expect_err("it panicked").to_string();
    assert!(failed.contains("/do panicked"), "{failed}");
}

/// A command that waits for `go` and says so.
fn waiting(go: &Arc<Notify>) -> Doing {
    let go = Arc::clone(go);
    Doing::new(move |services, _| {
        let go = Arc::clone(&go);
        Box::pin(async move {
            services.print("waiting");
            go.notified().await;
            services.print("went");
            Ok(())
        })
    })
}

#[tokio::test]
async fn a_command_that_the_person_cancels_stops_in_the_host() {
    let go = Arc::new(Notify::new());
    let host = Host::doing(waiting(&go).cancellable());
    let session = at(&host).await;
    let person = Arc::new(Person::default());
    let running = start(&session, &person);
    eventually("it runs", || person.saw() == ["waiting"]).await;
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());

    // The next one waits until the host is done with the first, rather than being told
    // that it is still running.
    let next = start(&session, &person);
    eventually("the next one runs", || person.saw().len() == 2).await;
    go.notify_one();
    soon("it ends", next).await.unwrap().expect("it goes");
    assert_eq!(person.saw(), ["waiting", "waiting", "went"]);
}

/// The word to cancel overtakes what is long on its way, which the command itself can be.
#[tokio::test]
async fn a_command_that_the_host_does_not_have_yet_is_cancelled_all_the_same() {
    let (mut host, session) = Scripted::join().await;
    let command = serde_json::json!({
        "name": "do", "summary": "", "cancellable": true, "echoed": true,
    });
    let state = serde_json::json!({ "commands": [command] });
    host.say(&[tell("state", state)]).await;
    eventually("it is told", || session.slash_commands().len() == 1).await;
    let running = start(&session, &Arc::new(Person::default()));
    let run = host.asked("slash.run").await;
    running.abort();
    let early = host.asked("slash.cancel").await;
    let refused = serde_json::json!({
        "jsonrpc": "2.0", "id": early["id"],
        "error": {"code": -32000, "message": "no command is running"},
    });
    host.say(&[refused]).await;
    let again = host.asked("slash.cancel").await;
    host.answer(&again, serde_json::json!({})).await;
    host.answer(&run, serde_json::json!({"outcome": "cancelled"}))
        .await;
    // It has heard enough, and the next command can go.
    let _next = start(&session, &Arc::new(Person::default()));
    host.asked("slash.run").await;
}

#[tokio::test]
async fn a_command_that_cannot_be_cancelled_goes_on_and_is_not_heard_again() {
    let go = Arc::new(Notify::new());
    let host = Host::doing(waiting(&go));
    let session = at(&host).await;
    let person = Arc::new(Person::default());
    let running = start(&session, &person);
    eventually("it runs", || person.saw() == ["waiting"]).await;
    running.abort();
    let next = Arc::new(Person::default());
    let ending = start(&session, &next);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(next.saw().is_empty(), "the first one is not over");
    go.notify_one();
    eventually("the next one runs", || next.saw() == ["waiting"]).await;
    go.notify_one();
    soon("it ends", ending).await.unwrap().expect("it goes");
    assert_eq!(next.saw(), ["waiting", "went"]);
    assert_eq!(person.saw(), ["waiting"], "nobody waits for it");
}

#[tokio::test]
async fn two_surfaces_run_commands_at_once_and_each_hears_its_own() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let name = services.ask("Name?").await?;
            services.print(&format!("hello {name}"));
            Ok(())
        })
    }));
    let (one, other) = (at(&host).await, at(&host).await);
    let ada = Arc::new(Person::default());
    let asked = start(&one, &ada);
    eventually("one is asked", || !ada.saw().is_empty()).await;
    let bob = Person::who(&["Bob"]);
    run(&other, &bob).await.expect("nothing holds it up");
    assert_eq!(bob.saw(), ["ask: Name?", "hello Bob"]);
    assert_eq!(ada.saw(), ["ask: Name?"]);
    asked.abort();
}

/// What waits for the person holds up nothing else that crosses the connection.
#[tokio::test]
async fn a_question_that_waits_holds_up_neither_events_nor_calls_nor_leaving() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.ask("Name?").await?;
            Ok(())
        })
    }));
    let session = at(&host).await;
    let person = Arc::new(Person::default());
    let asked = start(&session, &person);
    eventually("it asks", || !person.saw().is_empty()).await;

    session.send("hello".into()).await.expect("it is taken");
    host.model.say(0, "hello yourself").await;
    let last = soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(last.text, "hello yourself");
    session.rename("another").await.expect("it is called that");
    assert!(!asked.is_finished());
    soon("it leaves", session.leave()).await.expect("it can");
    let ended = soon("the command ends with it", asked).await.unwrap();
    ended.expect("what it comes to is no news to a surface that left");
}

#[tokio::test]
async fn a_surface_that_leaves_while_it_is_asked_lets_the_command_finish() {
    let (tell, told) = tokio::sync::oneshot::channel();
    let tell = Mutex::new(Some(tell));
    let host = Host::doing(Doing::new(move |services, _| {
        let tell = tell.lock().unwrap().take().expect("it runs once");
        Box::pin(async move {
            let _ = tell.send(services.ask("Name?").await?);
            Ok(())
        })
    }));
    let session = at(&host).await;
    let person = Arc::new(Person::default());
    let asked = start(&session, &person);
    eventually("it asks", || !person.saw().is_empty()).await;
    // Not a word of leaving: the terminal is closed, and what it held goes.
    asked.abort();
    let _ = asked.await;
    drop(session);
    let answer = soon("the command goes on", told).await.unwrap();
    assert_eq!(answer, "", "nobody answered");
}

/// Says when it is dropped.
struct Gone(Option<tokio::sync::oneshot::Sender<()>>);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = self.0.take().expect("once").send(());
    }
}

#[tokio::test]
async fn an_aside_goes_on_when_its_command_is_over_until_it_is_closed() {
    let (stopped, stops) = tokio::sync::oneshot::channel();
    let stopped = Mutex::new(Some(stopped));
    let go = Arc::new(Notify::new());
    let gate = Arc::clone(&go);
    let host = Host::doing(Doing::new(move |services, _| {
        let gone = Gone(stopped.lock().unwrap().take());
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            let slow = async move {
                gate.notified().await;
                Ok("the answer".to_owned())
            };
            services.aside("answers", Box::pin(slow)).await?;
            let fails = async { Err(Error::Other("no luck".to_owned())) };
            services.aside("fails", Box::pin(fails)).await?;
            let never = async move {
                let _gone = gone;
                std::future::pending().await
            };
            services.aside("never", Box::pin(never)).await
        })
    }));
    let session = at(&host).await;
    let person = Person::default();
    run(&session, &person).await.expect("it does not wait");
    assert_eq!(
        person.saw(),
        ["aside: answers", "aside: fails", "aside: never"]
    );
    let (answers, fails, never) = (person.aside(), person.aside(), person.aside());
    let failed = soon("it fails", fails).await.unwrap_err().to_string();
    assert!(failed.contains("no luck"), "{failed}");
    go.notify_one();
    assert_eq!(soon("it answers", answers).await.unwrap(), "the answer");
    // Closing the box is dropping what it would have shown.
    drop(never);
    soon("the work behind it stops", stops).await.unwrap();
}

#[tokio::test]
async fn an_aside_whose_host_is_lost_says_so() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let never = Box::pin(std::future::pending());
            services.aside("never", never).await
        })
    }));
    let (session, left) = joined(&host).await;
    eventually("the commands are told", || {
        !session.slash_commands().is_empty()
    })
    .await;
    let person = Person::default();
    run(&session, &person).await.expect("it does not wait");
    left.abort();
    let lost = soon("it ends", person.aside()).await.unwrap_err();
    assert!(lost.to_string().contains("was lost"), "{lost}");
}

#[tokio::test]
async fn the_commands_change_when_the_session_loads_its_plugins_again() {
    let go = Arc::new(Notify::new());
    let gate = Arc::clone(&go);
    let host = Host::doing(Doing::new(move |services, _| {
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            services.print("first");
            gate.notified().await;
            Ok(())
        })
    }));
    let session = at(&host).await;
    let before = session.slash_commands();
    let same = session.slash_commands();
    assert!(Arc::ptr_eq(&before[0], &same[0]), "nothing changed");

    let gone = command(&session, "do");
    let person = Arc::new(Person::default());
    let running = start(&session, &person);
    eventually("it runs", || person.saw() == ["first"]).await;
    // The host looks at them again after any command, and can have done so before that.
    let rich = Arc::new(SlashCommandEntry::ordinary(Arc::new(Rich)));
    *host.owner.commands.lock().unwrap() = vec![rich];
    go.notify_one();
    let ended = soon("it ends", running).await.expect("it did not panic");
    ended.expect("it was there when it began");
    let names = |commands: Vec<Arc<SlashCommandEntry>>| {
        let names = commands.iter().map(|command| command.name().to_owned());
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(session.slash_commands()), ["rich"], "told by then");
    run_named(&session, "rich", &person).await.expect("it runs");
    assert_eq!(person.saw(), ["first", "rich"]);

    let own = Arc::clone(&session) as Arc<dyn SessionHandle>;
    let refused = gone.run("it well", &*person, own).await;
    invalid(refused, "there is no /do");
}

/// `state` with commands of these names.
fn commands(names: &[&str]) -> serde_json::Value {
    let commands: Vec<_> = names
        .iter()
        .map(|name| {
            serde_json::json!({
                "name": name, "summary": "", "cancellable": false, "echoed": true,
            })
        })
        .collect();
    tell("state", serde_json::json!({ "commands": commands }))
}

/// What a host says of a command nobody runs changes nothing, and what it asks is
/// answered with that.
#[tokio::test]
async fn what_a_host_asks_out_of_turn_is_refused() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[commands(&["do"])]).await;
    eventually("it is told", || session.slash_commands().len() == 1).await;
    let ask = |id: u64, method: &str, params: serde_json::Value| serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    let question = || serde_json::json!({"session_id": "s", "question": "Name?"});
    host.say(&[
        tell("ui.print", serde_json::json!({"text": "to nobody"})),
        tell(
            "ui.aside",
            serde_json::json!({"aside_id": 7, "title": "late"}),
        ),
        ask(1, "ui.ask", question()),
    ])
    .await;
    let closed = host.asked("aside.close").await;
    assert_eq!(closed["params"]["aside_id"], 7, "{closed}");
    let refused = host.answered(1).await;
    assert!(refused["error"].is_object(), "{refused}");

    // And a question that its command did not wait for goes with the command.
    let person = Arc::new(Person::default());
    let ending = start(&session, &person);
    let call = host.asked("slash.run").await;
    host.say(&[
        ask(2, "ui.ask", question()),
        tell("ui.print", serde_json::json!({"text": "before"})),
        answer(&call, serde_json::json!({"outcome": "done", "done": true})),
    ])
    .await;
    soon("it ends", ending).await.unwrap().expect("it is done");
    assert_eq!(person.saw(), ["ask: Name?", "before", "done"]);
    let unanswered = host.answered(2).await;
    assert!(unanswered["error"].is_object(), "{unanswered}");
}

/// A host decides neither what a command is called nor how much there is to keep.
#[tokio::test]
async fn a_surface_takes_no_more_from_a_host_than_it_can_use() {
    let (mut host, session) = Scripted::join().await;
    let long = "x".repeat(33);
    host.say(&[commands(&[
        "ok",
        "",
        "Not One",
        &long,
        "a\u{1b}[2J",
        "docs:a\u{1b}[2J",
        "docs:review",
        "ok-2",
    ])])
    .await;
    eventually("it is told", || !session.slash_commands().is_empty()).await;
    let names: Vec<_> = session
        .slash_commands()
        .iter()
        .map(|command| command.name().to_owned())
        .collect();
    assert_eq!(names, ["ok", "docs:review", "ok-2"]);

    let many: Vec<_> = (0..5000)
        .map(|at| {
            serde_json::json!({
                "id": format!("a{at}"), "slot": "below-left", "order": 0,
                "spans": [{"text": "x", "role": "dim"}],
            })
        })
        .collect();
    let prompt = serde_json::json!({"adornments": many, "status": "busy"});
    host.say(&[tell("state", serde_json::json!({ "prompt": prompt }))])
        .await;
    eventually("it is told", || !session.prompt_adornments().is_empty()).await;
    assert!(session.prompt_adornments().len() <= 100);
}

#[tokio::test]
async fn a_host_that_is_lost_in_the_middle_of_a_command_ends_it() {
    let question = serde_json::json!({"session_id": "s", "question": "Name?"});
    let pick = serde_json::json!({"session_id": "s", "title": "Which?", "items": []});
    let page = serde_json::json!({
        "page_id": 1, "title": "Prompt", "content": {"type": "text", "text": "words"},
    });
    let switch = serde_json::json!({"type": "stored", "id": "sess_2"});
    for asked in [
        None,
        Some(("ui.ask", question)),
        Some(("ui.pick", pick)),
        Some(("ui.page", page)),
        Some(("ui.switch", switch)),
    ] {
        let (mut host, session) = Scripted::join().await;
        host.say(&[commands(&["do"])]).await;
        eventually("it is told", || session.slash_commands().len() == 1).await;
        let person = Arc::new(Person::default());
        let ending = start(&session, &person);
        host.asked("slash.run").await;
        if let Some((method, params)) = asked {
            let call =
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
            host.say(&[call]).await;
            eventually(method, || !person.saw().is_empty()).await;
        }
        drop(host);
        let lost = soon("it ends", ending).await.unwrap().unwrap_err();
        assert!(lost.to_string().contains("was lost"), "{lost}");
    }
}

/// What opening a row says is the only place there is to say it.
#[tokio::test]
async fn a_row_that_cannot_be_read_says_why() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[commands(&["do"])]).await;
    eventually("it is told", || session.slash_commands().len() == 1).await;
    let person = Arc::new(Person::who(&["0", "0"]));
    let running = start(&session, &person);
    host.asked("slash.run").await;
    let table = serde_json::json!({
        "type": "table", "columns": ["id"], "rows": [{"cells": ["m1"], "has_detail": true}],
    });
    let page = serde_json::json!({"page_id": 4, "title": "Messages", "content": table});
    host.say(&[serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "ui.page", "params": page,
    })])
    .await;
    let asked = host.asked("page.detail").await;
    assert_eq!(asked["params"], serde_json::json!({"page_id": 4, "row": 0}));
    let refused = serde_json::json!({
        "jsonrpc": "2.0", "id": asked["id"], "error": {"code": -32000, "message": "it is gone"},
    });
    host.say(&[refused]).await;
    eventually("it says so", || person.saw().len() == 2).await;
    assert!(person.saw()[1].contains("it is gone"), "{:?}", person.saw());

    // A host that is lost while a row is read takes the page with it.
    host.asked("page.detail").await;
    drop(host);
    let lost = soon("it ends", running).await.unwrap().unwrap_err();
    assert!(lost.to_string().contains("was lost"), "{lost}");
}

#[tokio::test]
async fn a_surface_draws_what_the_plugins_of_the_host_say_now() {
    let host = Host::with(Contributed {
        adornments: vec![Arc::new(Clock), Arc::new(Busy)],
        statuses: vec![Arc::new(Waiting(AtomicU32::new(1)))],
        ..Contributed::default()
    });
    let (session, _left) = joined(&host).await;
    let status = || {
        let statuses = session.statuses();
        statuses.iter().find_map(|status| status.status())
    };
    eventually("the status is told", || status().is_some()).await;
    assert_eq!(status().as_deref(), Some("waiting for the keychain"));
    let kept = session.statuses();
    let env = PromptAdornmentEnv::new("", "");
    let drawn = || {
        let adornments = session.prompt_adornments();
        let drawn = adornments.iter().map(|adornment| {
            let place = (adornment.slot(), adornment.order());
            (adornment.id().to_owned(), place, adornment.render(&env))
        });
        drawn.collect::<Vec<_>>()
    };
    let idle = drawn();
    session.send("go".into()).await.expect("it is taken");
    eventually("they draw something else", || drawn() != idle).await;
    let busy = PromptAdornmentEnv::new("", "").with_busy(true);
    let (id, place, spans) = drawn().pop().expect("one is drawn");
    assert_eq!((id.as_str(), place), ("busy", (Busy.slot(), Busy.order())));
    assert_eq!(spans, Busy.render(&busy));
    host.model.say(0, "went").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    eventually("and are as they were", || drawn() == idle).await;
    assert!(Arc::ptr_eq(&kept[0], &session.statuses()[0]));
}

/// The host asks a command's surface for a session the same way as it sends every surface
/// to the session that took the place of this one. Their order on the wire tells them apart.
#[tokio::test]
async fn where_a_session_went_is_not_what_the_command_before_it_asked_for() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[commands(&["do"])]).await;
    eventually("it is told", || session.slash_commands().len() == 1).await;
    let person = Arc::new(Person::who(&["shown"]));
    let ending = start(&session, &person);
    let run = host.asked("slash.run").await;
    let to = |id: u64, session: &str| {
        serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": "ui.switch",
            "params": {"type": "stored", "id": session},
        })
    };
    host.say(&[to(1, "sess_asked_for")]).await;
    assert_eq!(host.answered(1).await["result"]["id"], "shown");
    assert!(!session.is_moved());
    let done = answer(&run, serde_json::json!({"outcome": "done"}));
    host.say(&[done, to(2, "sess_next")]).await;
    assert_eq!(host.answered(2).await["result"]["id"], "sess_next");
    soon("it ends", ending).await.unwrap().expect("it is done");
    assert!(session.is_moved());
    let saw = person.saw();
    assert!(
        saw.len() == 1 && saw[0].contains("sess_asked_for"),
        "{saw:?}"
    );
}

/// A session that moved goes on elsewhere, however its connection ends. Once the surface has
/// let go of it because nothing goes on, it is over all the same.
#[tokio::test]
async fn a_session_that_moved_has_ended_once_nothing_of_it_goes_on() {
    let (mut host, session) = Scripted::join().await;
    let moved = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "ui.switch",
        "params": {"type": "stored", "id": "sess_next"},
    });
    host.say(&[moved]).await;
    host.answered(1).await;
    eventually("it is told", || session.is_moved()).await;
    drop(host);
    soon("the connection is lost", async {
        while session.interrupt().await.is_ok() {}
    })
    .await;
    assert!(!session.activity().ended, "it goes on elsewhere");
    session.hang_up(true);
    assert!(session.activity().ended, "its host was lost");
}

/// A page to look through says why a row of it cannot be read, and that a search which
/// failed found nothing.
#[tokio::test]
async fn a_page_to_look_through_says_what_it_cannot_read() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[commands(&["do"])]).await;
    eventually("it is told", || session.slash_commands().len() == 1).await;
    let person = Arc::new(Person::who(&["0", "said", "close"]));
    let running = start(&session, &person);
    host.asked("slash.run").await;
    let content = serde_json::json!({"type": "browser", "browser": behind()});
    let page = serde_json::json!({"page_id": 4, "title": "Look", "content": content});
    host.say(&[serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "ui.page", "params": page,
    })])
    .await;
    for (method, params) in [
        (
            "page.detail",
            serde_json::json!({"page_id": 4, "row": 0, "sheet": "records"}),
        ),
        (
            "page.find",
            serde_json::json!({"page_id": 4, "text": "said"}),
        ),
    ] {
        let asked = host.asked(method).await;
        assert_eq!(asked["params"], params);
        let refused = serde_json::json!({
            "jsonrpc": "2.0", "id": asked["id"], "error": {"code": -32000, "message": "it is gone"},
        });
        host.say(&[refused]).await;
    }
    eventually("it says so", || person.saw().len() == 3).await;
    let saw = person.saw();
    assert!(saw[1].contains("it is gone"), "{saw:?}");
    assert_eq!(saw[2], "said is in []");
    running.abort();
}
