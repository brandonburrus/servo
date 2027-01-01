//! The `/mcp` page: the servers, how each stands, what each offers, and what can be done.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use rmcp::model::Tool;
use servo_agent_plugin_sdk::{
    Error, FrontendServices, OpenPage, PageAct, PageAnswer, PageChoice, PagePart, PageQuestion,
    Result, SessionHandle,
};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::admin;
use crate::changes;
use crate::connection::Server;
use crate::error::{Kind, McpError};
use crate::escape::{escape, escape_line};
use crate::oauth::credential_name;
use crate::plugin::{Hub, Setup};
use crate::resources;
use listing::{Group, Listing, Shown, State, Thing, Viewed, act};
pub(crate) use listing::{definition, place};

mod adding;
mod listing;

/// How often to look whether the turn that a change waits for has ended.
const LOOK: Duration = Duration::from_millis(200);

/// How often to look whether a server that was up has gone.
const LOOK_UP: Duration = Duration::from_secs(1);

/// The most of a resource that the page shows, in bytes.
const MOST: usize = 256 * 1024;

/// What came of opening the page.
pub(crate) enum Ran {
    Closed,
    /// The surface shows no pages.
    NoPages,
}

/// Something the page waited for.
enum Done {
    /// A server was started and listed its tools, or did not.
    Checked(Arc<Server>, std::result::Result<Arc<Vec<Tool>>, McpError>),
    /// A server listed what else it offers.
    Listed(Arc<Server>),
    /// The resource of this row was read.
    Read(String, std::result::Result<String, McpError>),
}

/// The page while it is up.
pub(crate) struct Screen<'a> {
    setup: Arc<Setup>,
    hub: Arc<Hub>,
    services: &'a dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
    servers: BTreeMap<String, Shown>,
    /// What the person was shown last, which is what their actions are about.
    listing: Listing,
    viewed: Option<Viewed>,
    /// The servers with a stored login.
    logins: BTreeSet<String>,
    /// How a server failed that is being tried again.
    retried: BTreeMap<String, McpError>,
    /// The servers that went while the page was up, and were started again once for it.
    gone: BTreeSet<String>,
    /// The servers that were changed while a turn runs, which has to end first.
    changed: BTreeSet<String>,
    tasks: JoinSet<Done>,
}

impl<'a> Screen<'a> {
    pub(crate) fn new(
        setup: Arc<Setup>,
        hub: Arc<Hub>,
        services: &'a dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Self {
        Self {
            setup,
            hub,
            services,
            session,
            servers: BTreeMap::new(),
            listing: Listing::new(BTreeMap::new(), None),
            viewed: None,
            logins: BTreeSet::new(),
            retried: BTreeMap::new(),
            gone: BTreeSet::new(),
            changed: BTreeSet::new(),
            tasks: JoinSet::new(),
        }
    }

    /// Show the page until the person closes it.
    pub(crate) async fn run(mut self) -> Result<Ran> {
        self.logins = self.stored_logins().await;
        self.look();
        self.listing = self.listed();
        let Ok(page) = self.services.open_page(self.listing.page(None)).await else {
            return Ok(Ran::NoPages);
        };
        loop {
            let act = tokio::select! {
                act = page.next() => act,
                () = self.progress(&*page) => continue,
            };
            let Some(act) = act else {
                return Ok(Ran::Closed);
            };
            match self.act(&*page, &act).await {
                Ok(None) => {}
                Ok(Some(line)) => {
                    drop(page);
                    self.services.fill_prompt(&line)?;
                    return Ok(Ran::Closed);
                }
                Err(error) => page.say(error.message()),
            }
        }
    }

    /// Wait for the next thing that changes the page by itself, and show it.
    async fn progress(&mut self, page: &dyn OpenPage) {
        let said = tokio::select! {
            Some(done) = self.tasks.join_next() => done.ok().and_then(|done| self.done(done)),
            () = turn_ended(&self.setup, &self.hub, !self.changed.is_empty()) => {
                if let Some(used) = self.hub.used() {
                    self.adopt(used);
                }
                None
            }
            name = one_gone(&self.setup, &self.servers) => {
                self.went(&name);
                None
            }
        };
        self.show(page, None);
        if let Some(said) = said {
            page.say(&said);
        }
    }

    /// The server called `name` was up and is not any more. It is started again once, so that
    /// the page says how it stands, and not again when it goes once more.
    fn went(&mut self, name: &str) {
        let Some(server) = self.setup.connections.get(name) else {
            return;
        };
        if self.gone.insert(name.to_owned()) {
            self.set(name, State::Starting);
            self.check(&server);
        } else {
            let error = McpError::connect(name, "it stopped soon after it started");
            self.set(name, State::Failed(error));
        }
    }

    /// Take in something that is done. Answers with what to say of it.
    fn done(&mut self, done: Done) -> Option<String> {
        match done {
            Done::Checked(server, outcome) => {
                if !self.is_current(&server) {
                    return None;
                }
                let name = server.name().to_owned();
                let before = self.retried.remove(&name);
                let said = before.map(|before| match &outcome {
                    Ok(_) => format!("{name} works now."),
                    Err(error) if *error == before => "It failed the same way.".to_owned(),
                    Err(error) if error.kind() == Kind::NeedsLogin => {
                        format!("{name} needs a login.")
                    }
                    Err(_) => "It failed in another way.".to_owned(),
                });
                if outcome.is_ok() {
                    let server = Arc::clone(&server);
                    self.tasks.spawn(async move {
                        let _ = server.current_offers().await;
                        Done::Listed(server)
                    });
                }
                let state = match outcome {
                    Ok(tools) => State::Ready(tools),
                    Err(error) if error.kind() == Kind::NeedsLogin => State::NeedsLogin,
                    Err(error) => State::Failed(error),
                };
                self.set(&name, state);
                said
            }
            Done::Listed(server) => {
                if self.is_current(&server)
                    && let Some(shown) = self.servers.get_mut(server.name())
                {
                    shown.offers = server.offers();
                }
                None
            }
            Done::Read(id, outcome) => match outcome {
                Ok(text) => {
                    self.viewed = Some(Viewed { id, text });
                    Some(String::new())
                }
                Err(error) => Some(escape_line(error.problem())),
            },
        }
    }

    /// Whether `server` is the one the session has, and not one from before a change.
    fn is_current(&self, server: &Arc<Server>) -> bool {
        let current = self.setup.connections.get(server.name());
        current.is_some_and(|current| Arc::ptr_eq(&current, server))
    }

    fn set(&mut self, name: &str, state: State) {
        if let Some(shown) = self.servers.get_mut(name) {
            shown.group = state.group().unwrap_or(shown.group);
            shown.state = state;
        }
    }

    /// Bring the servers in line with the setup, and start those that are not up. One that is
    /// as it was stays as it is on the page.
    fn look(&mut self) {
        let mut before = std::mem::take(&mut self.servers);
        let setup = Arc::clone(&self.setup);
        for (name, entry) in &setup.resolved.servers {
            let server = setup.connections.get(name);
            let was = before.remove(name);
            // One that is turned on leaves the group of those that are off at once.
            let group = was.as_ref().map(|was| was.group);
            let group = group.filter(|group| *group != Group::Off);
            let group = group.unwrap_or(Group::Ready);
            let state = match (&server, was) {
                (None, _) => State::Off,
                (Some(server), _) if !server.entry().approved => State::NeedsApproval,
                (Some(server), was) => match (server.known_tools(), was) {
                    (Some(tools), _) => State::Ready(tools),
                    (None, Some(was))
                        if was.entry == *entry && !matches!(was.state, State::Changed) =>
                    {
                        was.state
                    }
                    (None, _) => {
                        self.check(server);
                        State::Starting
                    }
                },
            };
            let also_in = setup.resolved.shadowed.iter();
            let also_in = also_in.filter(|lost| lost.name == *name);
            let shown = Shown {
                entry: entry.clone(),
                group: state.group().unwrap_or(group),
                state,
                offers: server.map(|server| server.offers()).unwrap_or_default(),
                logged_in: self.logins.contains(name),
                also_in: also_in.map(|lost| place(&lost.file)).collect(),
            };
            self.servers.insert(name.clone(), shown);
        }
    }

    /// Go by `setup`, which the session does from now on.
    fn adopt(&mut self, setup: Arc<Setup>) {
        self.setup = setup;
        self.changed.clear();
        self.look();
    }

    /// Start `server` if it is not up, and hear how it stands.
    fn check(&mut self, server: &Arc<Server>) {
        let server = Arc::clone(server);
        self.tasks.spawn(async move {
            let outcome = server.tools().await;
            Done::Checked(server, outcome)
        });
    }

    /// Stop the server called `name` and start it again.
    fn restart(&mut self, name: &str) {
        let Some(server) = self.setup.connections.get(name) else {
            return;
        };
        self.gone.remove(name);
        self.set(name, State::Starting);
        self.tasks.spawn(async move {
            server.shutdown().await;
            let outcome = server.tools().await;
            Done::Checked(server, outcome)
        });
    }

    fn listed(&self) -> Listing {
        Listing::new(self.servers.clone(), self.viewed.clone())
    }

    /// Show the page as it is now, with the person on the server called `on` if one is named.
    fn show(&mut self, page: &dyn OpenPage, on: Option<&str>) {
        self.listing = self.listed();
        page.show(self.listing.page(on));
    }

    /// Ask something on the page, and take in what else happens meanwhile.
    async fn ask(&mut self, page: &dyn OpenPage, question: PageQuestion) -> Option<PageAnswer> {
        let mut answer = page.ask(question);
        loop {
            tokio::select! {
                answer = &mut answer => return answer,
                () = self.progress(page) => {}
            }
        }
    }

    /// Do what the person asked for. Answers with the line to put in their prompt, which
    /// closes the page.
    async fn act(&mut self, page: &dyn OpenPage, act: &PageAct) -> Result<Option<String>> {
        if act.action == act::ADD {
            self.add(page).await?;
            return Ok(None);
        }
        let Some((id, thing)) = act
            .row()
            .and_then(|id| Some((id.to_owned(), self.listing.thing(id)?)))
        else {
            return Ok(None);
        };
        let Some(server) = self.listing.server(thing).cloned() else {
            return Ok(None);
        };
        let name = server.name().to_owned();
        match act.action.as_str() {
            act::USE => return Ok(self.listing.typed(thing)),
            act::VIEW => self.view(page, id, thing, &name),
            act::LOG_IN => self.log_in(page, &name).await?,
            act::LOG_OUT => self.log_out(page, &name).await?,
            act::REVIEW => self.review(page, &server).await?,
            act::REMOVE => self.remove(page, &server).await?,
            act::TURN_ON => self.turn(page, &server, true).await?,
            act::TURN_OFF => self.turn(page, &server, false).await?,
            act::TRY_AGAIN => {
                if let State::Failed(error) = server.state {
                    self.retried.insert(name.clone(), error);
                }
                self.restart(&name);
                self.show(page, None);
            }
            act::RESTART => {
                self.restart(&name);
                self.show(page, None);
            }
            _ => {}
        }
        Ok(None)
    }

    /// Show what a resource holds, or take it off the page again.
    fn view(&mut self, page: &dyn OpenPage, id: String, thing: Thing, server: &str) {
        if self.listing.shows(thing).is_some() {
            self.viewed = None;
            return self.show(page, None);
        }
        let uri = self.listing.readable(thing).map(str::to_owned);
        let (Some(uri), Some(server)) = (uri, self.setup.connections.get(server)) else {
            return;
        };
        page.say(&format!("Reading {}", escape_line(&uri)));
        self.tasks.spawn(async move {
            let read = server.read(&uri).await;
            Done::Read(id, read.map(|read| shown_text(&read.contents)))
        });
    }

    /// Have the session run by what was just written about the server called `name`, and say
    /// `said`. The person is put on that server when `go` says so.
    async fn apply(&mut self, page: &dyn OpenPage, name: &str, said: &str, go: bool) {
        let on = go.then_some(name);
        let applied = changes::apply(&self.hub, self.session.as_ref()).await;
        let said = match applied {
            Ok(Some(latest)) => {
                self.adopt(latest);
                said.to_owned()
            }
            Ok(None) => {
                self.changed.insert(name.to_owned());
                self.set(name, State::Changed);
                format!("{said} It applies when this turn ends.")
            }
            Err(error) => {
                self.set(name, State::Changed);
                format!(
                    "{said} The session does not use it yet: {}",
                    error.message()
                )
            }
        };
        self.show(page, on);
        page.say(&said);
    }

    async fn turn(&mut self, page: &dyn OpenPage, server: &Shown, on: bool) -> Result<()> {
        let name = server.name();
        let toggle = admin::toggle_edit(&self.setup.resolved, name, server.entry.scope, !on);
        if let Some(edit) = toggle.map_err(changes::spoken)?.edit {
            changes::write(self.services, edit).await?;
        }
        let said = match on {
            true => format!("{name} is on."),
            false => format!("{name} is off. The model no longer sees it."),
        };
        self.apply(page, name, &said, false).await;
        Ok(())
    }

    async fn remove(&mut self, page: &dyn OpenPage, server: &Shown) -> Result<()> {
        let name = server.name();
        let login = match server.logged_in {
            true => ", and its login is deleted",
            false => "",
        };
        let file = place(&server.entry.file);
        let text = format!("It leaves {file}{login}. To keep it for later, turn it off instead.");
        let question = PageQuestion::new(format!("Remove {name}?"))
            .with_text(vec![PagePart::note(text)])
            .with_choices(vec![PageChoice::new("Keep"), PageChoice::new("Remove")]);
        if self.ask(page, question).await != Some(PageAnswer::Chosen(1)) {
            return Ok(());
        }
        let (_, forgot) =
            changes::remove(self.services, &self.setup, name, server.entry.scope).await?;
        self.logins = self.stored_logins().await;
        let said = match forgot {
            Ok(_) => format!("Removed {name}."),
            Err(error) => format!("Removed {name}. {}", error.message()),
        };
        self.apply(page, name, &said, false).await;
        Ok(())
    }

    async fn review(&mut self, page: &dyn OpenPage, server: &Shown) -> Result<()> {
        let name = server.name();
        let file = place(&server.entry.file);
        let mut text = vec![
            PagePart::note(format!(
                "{} If {file} changes this, Servo asks again.",
                server.risk()
            )),
            PagePart::text(""),
        ];
        text.extend(server.facts());
        let question = PageQuestion::new(format!("Let this project use {name}?"))
            .with_text(text)
            .with_choices(vec![PageChoice::new("Not now"), PageChoice::new("Approve")]);
        if self.ask(page, question).await != Some(PageAnswer::Chosen(1)) {
            return Ok(());
        }
        changes::approve(self.services, &server.entry.def).await?;
        self.apply(page, name, &format!("Approved {name}."), false)
            .await;
        Ok(())
    }

    async fn log_out(&mut self, page: &dyn OpenPage, name: &str) -> Result<()> {
        changes::log_out(&self.setup, name).await?;
        self.logins = self.stored_logins().await;
        if let Some(shown) = self.servers.get_mut(name) {
            shown.logged_in = false;
        }
        self.restart(name);
        self.show(page, None);
        page.say(&format!(
            "Deleted the login for {name}. The service may still list Servo in its own settings."
        ));
        Ok(())
    }

    /// Log in with the browser. The person can stop waiting for it.
    async fn log_in(&mut self, page: &dyn OpenPage, name: &str) -> Result<()> {
        let (say, mut announced) = mpsc::unbounded_channel::<String>();
        let setup = Arc::clone(&self.setup);
        let server = name.to_owned();
        // Leaving this function stops it.
        let mut login = JoinSet::new();
        login.spawn(async move {
            let announce = |text: &str| {
                let _ = say.send(text.lines().last().unwrap_or_default().to_owned());
            };
            admin::login(&setup.resolved, &server, &setup.secrets, &announce).await
        });
        let mut waiting = page.ask(waiting_for(name, None));
        let outcome = loop {
            tokio::select! {
                outcome = login.join_next() => break outcome,
                Some(address) = announced.recv() => {
                    waiting = page.ask(waiting_for(name, Some(&address)));
                }
                _ = &mut waiting => {
                    login.shutdown().await;
                    page.say("Stopped waiting. Nothing was stored.");
                    return Ok(());
                }
                () = self.progress(page) => {}
            }
        };
        drop(waiting);
        match outcome {
            Some(Ok(outcome)) => outcome.map_err(changes::spoken)?,
            _ => return Err(Error::Other("the login did not finish".to_owned())),
        };
        self.logins = self.stored_logins().await;
        if let Some(shown) = self.servers.get_mut(name) {
            shown.logged_in = self.logins.contains(name);
        }
        self.restart(name);
        self.show(page, None);
        page.say(&format!("Logged in to {name}."));
        Ok(())
    }

    /// The servers that have a stored login, by the names of the secrets alone.
    async fn stored_logins(&self) -> BTreeSet<String> {
        let resolved = self.setup.resolved.servers.iter();
        let remote = resolved.filter(|(_, entry)| entry.def.transport.url().is_some());
        let names: BTreeSet<String> = remote.map(|(name, _)| name.clone()).collect();
        if names.is_empty() {
            return names;
        }
        let stored = changes::with_secrets(&self.setup.secrets, |secrets| {
            let listed = secrets.store().map(|store| store.list());
            Ok(listed.and_then(std::result::Result::ok).unwrap_or_default())
        });
        let stored = stored.await.unwrap_or_default();
        let has = |name: &String| stored.iter().any(|held| held.name == credential_name(name));
        names.into_iter().filter(has).collect()
    }
}

/// Resolves once the session goes by another setup than `setup`, if it is to.
async fn turn_ended(setup: &Arc<Setup>, hub: &Hub, waits: bool) {
    if !waits {
        return std::future::pending().await;
    }
    loop {
        tokio::time::sleep(LOOK).await;
        if hub.used().is_some_and(|used| !Arc::ptr_eq(&used, setup)) {
            return;
        }
    }
}

/// Resolves with the first server that the page has as ready and that is not up any more.
async fn one_gone(setup: &Setup, servers: &BTreeMap<String, Shown>) -> String {
    loop {
        tokio::time::sleep(LOOK_UP).await;
        let ready = servers
            .iter()
            .filter(|(_, shown)| matches!(shown.state, State::Ready(_)));
        for (name, _) in ready {
            if setup
                .connections
                .get(name)
                .is_some_and(|server| server.is_down())
            {
                return name.clone();
            }
        }
    }
}

/// The question that stands while the browser has the person. It is only ever stopped.
fn waiting_for(name: &str, address: Option<&str>) -> PageQuestion {
    let mut text = vec![PagePart::text(
        "Waiting for you to log in, in your browser.",
    )];
    if let Some(address) = address {
        text.push(PagePart::note("If it didn't open, go to:"));
        text.push(PagePart::text(address));
    }
    PageQuestion::new(format!("Log in to {name}"))
        .with_text(text)
        .with_choices(vec![PageChoice::new("Stop waiting")])
}

/// What a resource holds, as far as the page shows it.
fn shown_text(contents: &[rmcp::model::ResourceContents]) -> String {
    let mut text = resources::text(contents, &[]);
    if text.len() > MOST {
        let end = (0..=MOST).rev().find(|at| text.is_char_boundary(*at));
        text.truncate(end.unwrap_or_default());
        text.push_str("\n\n[The rest is not shown]");
    }
    if text.trim().is_empty() {
        return "It is empty.".to_owned();
    }
    escape(&text).into_owned()
}

#[cfg(test)]
pub(crate) mod tests;
