//! `/worktree` and `/branch`: what checkout a session works in, and changing it.
//!
//! Both talk to the person and never to the model, so nothing either does is
//! committed to a session's log. Creating and removing a worktree goes through
//! the session manager, which owns the trust decision a worktree carries; reading
//! a checkout and switching its branch are plain git, done here.

use servo_agent_sdk::shown_path;
use servo_agent_sdk::{
    CommandActivity, EndReason, NewSession, OpenPage, Page, PageAnswer, PageChoice, PageField,
    PagePart, PageQuestion, StoredSession, SwitchTo, TurnReason, Warning, WorktreeAdmin,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, Completion, Error, FrontendServices, HookPayload, HookPoint, HostContext,
    ListFilter, NoticeKind, PickItem, Result, SessionControl, SessionHandle, SessionId, Sessions,
    SlashCommand, TurnHold, WorktreeRemoved,
};

use crate::git::{self, Checkout, Head, Refusal};

mod screen;

use screen::{Tree, Trees};

/// How many files or commits a refusal names before it says how many more.
const LISTED: usize = 20;

/// The most branches the prompt offers.
const OFFERED: usize = 100;

/// How many lines of what a removal takes can be read around the list that
/// asks about it.
const REPORT_FITS: usize = 8;

/// A session that a process has open.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Holder {
    id: String,
    pid: u32,
    /// Where it works.
    cwd: PathBuf,
    title: Option<String>,
    /// Whether it is the session that asks.
    me: bool,
    /// Whether another session started it.
    agent: bool,
    /// Whether it is kept, so that it can be opened by its id.
    saved: bool,
}

impl Holder {
    /// What a person knows it by.
    fn called(&self) -> String {
        let title = self.title.clone();
        title.unwrap_or_else(|| format!("session {}", self.id))
    }
}

/// The worktree to remove.
struct Removing<'a> {
    worktrees: &'a dyn WorktreeAdmin,
    entry: &'a git::Entry,
    main: &'a Path,
    /// Where this session works.
    dir: &'a Path,
    /// Whether that is in it.
    current: bool,
}

/// What came of removing a worktree.
enum Taken {
    Removed(String),
    /// It is still there, and why.
    Kept(String),
}

/// What the person left the page of the worktrees for.
enum Next {
    New(String),
    Start(PathBuf),
    Go(String),
}

/// What a person agreed to lose.
struct Confirmed {
    /// Whether git has to be forced, which deletes what is not committed.
    force: bool,
    /// What was not committed when they were shown it.
    shown: Vec<git::Uncommitted>,
}

/// How the session being left ended, read as a surface reads it when it
/// switches: the turn it last ran, else the one its log already had.
async fn ended_as(session: &dyn SessionHandle) -> EndReason {
    // A turn that started during the switch is abandoned by the close. Waiting
    // for it here could wait on an approval no surface is left to answer.
    if running(session).await {
        return EndReason::Interrupted;
    }
    let reason = match session.wait_idle().await {
        Ok(outcome) => Some(outcome.reason),
        Err(_) => session
            .snapshot()
            .await
            .ok()
            .and_then(|snapshot| snapshot.turns.last()?.reason),
    };
    match reason {
        None | Some(TurnReason::Completed | TurnReason::Stopped) => EndReason::Completed,
        Some(TurnReason::Interrupted) => EndReason::Interrupted,
        Some(_) => EndReason::Error,
    }
}

/// `/worktree`: report, create, list, or remove worktrees.
#[derive(Clone, Debug)]
pub(crate) struct WorktreeCommand {
    /// Where Servo creates worktrees; a worktree under it is one Servo made.
    pub(crate) root: Option<PathBuf>,
    /// The configured `worktree.default_prefix`, which a new branch goes under.
    pub(crate) prefix: String,
    /// The host's home, for showing paths under `~`.
    pub(crate) home: Option<PathBuf>,
    /// The host's working directory, for a session that has not sent a turn yet.
    pub(crate) cwd: Option<PathBuf>,
}

impl WorktreeCommand {
    pub(crate) fn from_host(root: Option<PathBuf>, prefix: String, host: &HostContext) -> Self {
        Self {
            root,
            prefix,
            home: host.home().map(Path::to_path_buf),
            cwd: host.cwd().map(Path::to_path_buf),
        }
    }
}

/// Turn `worktree.auto` on or off in the user config. The host applies it to
/// this session too while it has sent nothing.
async fn set_auto(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    setting: &str,
) -> Result<()> {
    let on = match setting {
        "" | "on" => true,
        "off" => false,
        _ => {
            services.notice(
                NoticeKind::Feedback,
                &format!("/worktree auto takes on or off, not {setting}"),
            );
            return Ok(());
        }
    };
    let Some(config) = services.config() else {
        return Err(Error::Invalid(
            "This surface cannot manage configuration".to_owned(),
        ));
    };
    let value = if on { "true" } else { "false" };
    config
        .config_set_for_session(session, "worktree.auto", value)
        .await?;
    // A `!` command settles where a session works, as a first prompt does.
    let effect = if on {
        "on: a new session gets its own worktree on its first prompt or `!` command, \
         this one too if it has had neither"
    } else {
        "off, for this session too if it has had no prompt or `!` command"
    };
    services.done();
    services.notice(
        NoticeKind::Feedback,
        &format!(
            "Automatic worktrees are {effect}. A project's `worktree.auto` setting wins over yours."
        ),
    );
    Ok(())
}

/// Turn `worktree.auto` on or off from the page, and say what that means there.
async fn turn(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    on: bool,
) -> String {
    let Some(config) = services.config() else {
        return "This surface cannot manage configuration".to_owned();
    };
    let value = if on { "true" } else { "false" };
    let set = config.config_set_for_session(session, "worktree.auto", value);
    match (set.await, on) {
        (Err(error), _) => error.to_string(),
        (Ok(_), true) => {
            "Each new session now gets a worktree of its own, unless its project says \
                          otherwise"
                .to_owned()
        }
        (Ok(_), false) => "New sessions stay in the folder you start them in, unless their \
                           project says otherwise"
            .to_owned(),
    }
}

/// `text` on the one line that a page says something on.
fn one_line(text: &str) -> String {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join(". ")
}

/// The last part of `path`.
fn leaf(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |leaf| leaf.to_string_lossy().into_owned())
}

/// `/branch`: report or switch the session's branch in place.
#[derive(Clone, Debug, Default)]
pub(crate) struct BranchCommand {
    /// The host's home, for showing paths under `~`.
    pub(crate) home: Option<PathBuf>,
    /// The host's working directory, for a session that has not sent a turn yet.
    pub(crate) cwd: Option<PathBuf>,
}

impl BranchCommand {
    pub(crate) fn from_host(host: &HostContext) -> Self {
        Self {
            home: host.home().map(Path::to_path_buf),
            cwd: host.cwd().map(Path::to_path_buf),
        }
    }
}

#[async_trait]
impl SlashCommand for WorktreeCommand {
    fn name(&self) -> &str {
        "worktree"
    }

    fn summary(&self) -> &str {
        "Look through the worktrees, and create or remove them"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Finding worktrees")
            .with_form("new", "Creating a worktree")
            .with_form("rm", "Removing {}")
            .with_form("auto", "Saving the setting")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn details(&self) -> &str {
        "Shows the repository's worktrees, and creates and removes them.\n\n\
         - With no argument: a page of them, with the session in each and what is not committed\n\
         - `new [name]`: a worktree on `<prefix>/<name>` from this HEAD, and a session in it\n\
         - `ls`: every worktree, the session holding it, and its dirty and unmerged counts\n\
         - `rm [name]`: remove one Servo created, after showing what is lost and asking\n\
         - `auto [on|off]`: a worktree for each new session, or not"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new(
                "new",
                "Create a worktree and switch to a fresh session in it",
            )
            .with_usage("[name]")
            .with_details(
                "Creates a worktree on branch `<prefix>/<name>` from this session's HEAD and \
                 switches to a fresh session in it.",
            ),
            CommandDoc::new("ls", "List the repository's worktrees")
                .with_aliases(vec!["list".to_owned()])
                .with_details(
                    "Shows every worktree of the repository with the session holding it and its \
                     dirty and unmerged counts.",
                ),
            CommandDoc::new("rm", "Remove a worktree Servo created")
                .with_usage("[name]")
                .with_aliases(vec!["remove".to_owned(), "delete".to_owned()])
                .with_details(
                    "Removes a worktree Servo created.\n\n\
                     - Shows what would be lost, then asks from a list that starts on Keep\n\
                     - Uncommitted work is deleted only if you pick Remove\n\
                     - Unmerged branches are kept\n\
                     - Refused while another session is using it\n\
                     - From inside it, Servo first opens a session in the main checkout",
                ),
            CommandDoc::new("auto", "Give each new session its own worktree, or stop")
                .with_usage("[on|off]")
                .with_details(
                    "Sets `worktree.auto` in your user config.\n\n\
                     - `auto` or `auto on` turns it on\n\
                     - `auto off` turns it off, this session's first prompt included\n\
                     - A project's `.servo.json` that sets `worktree.auto` wins over it",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let args = args.trim();
        let (verb, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let rest = rest.trim();
        match verb {
            "" => self.look(services, &session).await,
            "new" => self.create(services, &session, rest).await,
            "ls" | "list" if rest.is_empty() => self.list(services, &session).await,
            "rm" | "remove" | "delete" => self.remove(services, &session, rest).await,
            "auto" => set_auto(services, &session, rest).await,
            _ => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!(
                        "/worktree {args} is not something it does; it takes \
                         [new [name] | ls | rm [name] | auto [on|off]]"
                    ),
                );
                Ok(())
            }
        }
    }
}

impl WorktreeCommand {
    /// Every worktree of the repository `dir` is in, with who is in each.
    async fn survey(
        &self,
        services: &dyn FrontendServices,
        me: &str,
        dir: &Path,
    ) -> Result<Result<Trees, Refusal>> {
        let listed = blocking({
            let dir = dir.to_path_buf();
            move || git::list(&dir)
        });
        let entries = match listed.await? {
            Ok(entries) => entries,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let main = entries.iter().find(|entry| entry.main).cloned();
        let entries: Vec<_> = entries.into_iter().filter(|entry| !entry.bare).collect();
        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        let dir = canonicalize(dir);
        // A worktree can be in a folder of another one. A session is in the nearest.
        let nearest = |of: &Path| {
            let around = paths.iter().filter(|path| of.starts_with(path));
            around.max_by_key(|path| path.components().count())
        };
        let control = services.control();
        let held = holders(&*services.sessions(), control.as_deref(), me, &paths).await?;
        let trees = entries.iter().zip(held).map(|(entry, mut held)| {
            held.retain(|held| nearest(&held.cwd) == Some(&entry.path));
            held.sort_by_key(|held| !held.me);
            Tree {
                made: !entry.main && self.manages(&entry.path),
                here: nearest(&dir) == Some(&entry.path),
                entry: entry.clone(),
                held,
            }
        });
        Ok(Ok(Trees::new(trees.collect(), main, self.home.clone())))
    }

    /// Show the worktrees, and do what the person asks for there.
    async fn look(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let dir = directory(&**session, self.cwd.as_deref()).await?;
        let detected = blocking({
            let dir = dir.clone();
            move || Checkout::detect(&dir).is_some()
        });
        if !detected.await? {
            services.done();
            services.notice(
                NoticeKind::Feedback,
                &format!("{} is not in a git checkout", self.shown(&dir)),
            );
            return Ok(());
        }
        match self.choose(services, session, &dir).await? {
            None => Ok(()),
            Some(Next::New(name)) => self.create(services, session, &name).await,
            Some(Next::Go(id)) => {
                let to = SwitchTo::Stored(StoredSession::new(id));
                services.switch_to(to).await.map(drop)
            }
            Some(Next::Start(path)) => {
                let new = NewSession::default().with_cwd(&path).without_worktree();
                services.switch_to(SwitchTo::New(new)).await?;
                let place = self.shown(&path);
                services.notice(
                    NoticeKind::Feedback,
                    &format!("Opened a new session in {place}"),
                );
                Ok(())
            }
        }
    }

    /// Whether the person's config gives each new session a worktree. `None` where the
    /// surface cannot change that.
    async fn automatic(services: &dyn FrontendServices) -> Result<Option<bool>> {
        let Some(config) = services.config() else {
            return Ok(None);
        };
        let set = config.config_get("worktree.auto").await?;
        Ok(Some(set == Some(serde_json::Value::Bool(true))))
    }

    /// Have the page up until the person closes it, or wants to be somewhere else.
    async fn choose(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
        dir: &Path,
    ) -> Result<Option<Next>> {
        let me = session.id().to_string();
        let mut trees = match self.survey(services, &me, dir).await? {
            Ok(trees) => trees,
            Err(refusal) => {
                say(services, &refusal);
                return Ok(None);
            }
        };
        let mut auto = Self::automatic(services).await?;
        let page = services.open_page(trees.page(&self.prefix, auto)).await?;
        while let Some(act) = page.next().await {
            let tree = act.row().and_then(|id| trees.named(id)).cloned();
            let said = match (act.action.as_str(), tree) {
                (screen::NEW, _) => match self.name(&trees, dir, &*page).await? {
                    Some(name) => return Ok(Some(Next::New(name))),
                    None => continue,
                },
                (screen::START, Some(tree)) => return Ok(Some(Next::Start(tree.entry.path))),
                (screen::GO, Some(tree)) => match tree.to() {
                    Some(held) => return Ok(Some(Next::Go(held.id.clone()))),
                    None => continue,
                },
                (screen::AUTO, _) => turn(services, session, auto != Some(true)).await,
                (screen::REMOVE, Some(tree)) => {
                    let path = tree.entry.path;
                    match self.discard(services, session, &path, dir, &*page).await? {
                        Some(said) => said,
                        None => continue,
                    }
                }
                _ => continue,
            };
            if let Ok(now) = self.survey(services, &me, dir).await? {
                trees = now;
            }
            auto = Self::automatic(services).await?;
            page.show(trees.page(&self.prefix, auto));
            page.say(&one_line(&said));
        }
        Ok(None)
    }

    /// Ask what to call a new worktree, until the name is one that it can have.
    async fn name(&self, trees: &Trees, dir: &Path, page: &dyn OpenPage) -> Result<Option<String>> {
        let mut text = git::drawn_name("").unwrap_or_default();
        let mut error = None;
        loop {
            let question = PageQuestion::new("Name the new worktree")
                .with_text(vec![PagePart::note(
                    "It branches from where you are now, and a new session opens in it. This \
                     one keeps running.",
                )])
                .with_field(Some(PageField::new(text)))
                .with_error(error)
                .with_verb(Some("Create".to_owned()));
            let Some(PageAnswer::Typed(name)) = page.ask(question).await else {
                return Ok(None);
            };
            let name = name.trim().to_owned();
            let branch = git::prefixed(&self.prefix, &name);
            error = match git::validate_name(&name) {
                _ if name.is_empty() => Some("It needs a name".to_owned()),
                // The field has the name, so only the reason is said.
                Err(refusal) => refusal.problem.rsplit(": ").next().map(capitalised),
                Ok(()) => {
                    let taken = trees.has(&branch)
                        || blocking({
                            let dir = dir.to_path_buf();
                            move || git::branch_exists(&dir, &branch)
                        })
                        .await?
                        .unwrap_or(false);
                    taken.then(|| "There is already one with that name".to_owned())
                }
            };
            if error.is_none() {
                return Ok(Some(name));
            }
            text = name;
        }
    }

    /// Ask whether to remove the worktree at `path`, and do it. Answers with what there is
    /// to say of it, or `None` when it is kept.
    async fn discard(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
        path: &Path,
        dir: &Path,
        page: &dyn OpenPage,
    ) -> Result<Option<String>> {
        let Some(worktrees) = services.worktrees() else {
            return Ok(Some("This surface cannot remove worktrees".to_owned()));
        };
        // The list can be old by now: another session may have gone in.
        let trees = match self.survey(services, session.id().as_str(), dir).await? {
            Ok(trees) => trees,
            Err(refusal) => return Ok(Some(refusal.problem)),
        };
        let Some(tree) = trees.named(&path.display().to_string()).cloned() else {
            return Ok(Some("It is gone already".to_owned()));
        };
        let entry = tree.entry.clone();
        if let Some(why) = self.stays(session, &entry, &tree.held, tree.here).await {
            return Ok(Some(why));
        }
        let taken = blocking({
            let entry = entry.clone();
            move || {
                let lost = screen::takes(&trees, &tree)?;
                let changes = git::changes(&entry.path)?;
                let confirmed = Confirmed {
                    force: changes.dirty_count > 0 || changes.truncated,
                    shown: git::uncommitted(&entry.path)?,
                };
                Ok::<_, Refusal>((lost, confirmed, trees.main_path()))
            }
        });
        let (lost, confirmed, main) = match taken.await? {
            Ok((lost, confirmed, Some(main))) => (lost, confirmed, main),
            Ok(_) => return Ok(Some("This repository has no main checkout".to_owned())),
            Err(refusal) => return Ok(Some(refusal.problem)),
        };
        let name = entry.branch.clone().unwrap_or_else(|| leaf(&entry.path));
        let question = PageQuestion::new(format!("Remove {name}?"))
            .with_text(lost)
            .with_choices(vec![PageChoice::new("Keep"), PageChoice::new("Remove")]);
        if page.ask(question).await != Some(PageAnswer::Chosen(1)) {
            return Ok(None);
        }
        let removing = Removing {
            worktrees: &*worktrees,
            entry: &entry,
            main: &main,
            dir: &canonicalize(dir),
            current: false,
        };
        let taken = self.take(services, session, removing, confirmed).await;
        Ok(Some(match taken {
            Ok(Taken::Removed(said)) => {
                services.done();
                said
            }
            Ok(Taken::Kept(why)) => why,
            Err(error) => error.to_string(),
        }))
    }

    async fn create(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
        name: &str,
    ) -> Result<()> {
        let name = (!name.is_empty()).then(|| name.to_owned());
        // Checked here as well as by the manager, so a typo is answered before a
        // new session is built for it.
        if let Some(name) = &name
            && let Err(refusal) = git::validate_name(name)
        {
            say(services, &refusal);
            return Ok(());
        }
        let dir = directory(&**session, self.cwd.as_deref()).await?;
        let mut payload = HookPayload::new(HookPoint::WorktreeCreate);
        payload.source = Some("manual".to_owned());
        payload.name = name.clone();
        payload.cwd = Some(dir.display().to_string());
        payload.root = self.root.as_ref().map(|root| root.display().to_string());
        payload.branch = name.as_ref().map(|name| git::prefixed(&self.prefix, name));
        if let Some(reason) = session.fire_hook(payload).await.refusal() {
            services.notice(
                NoticeKind::Feedback,
                &format!("Worktree creation was blocked: {reason}"),
            );
            return Ok(());
        }
        let switched = services
            .switch_to(SwitchTo::New(
                NewSession::default().with_cwd(dir).with_worktree(name),
            ))
            .await?;
        let place = match switched.cwd {
            Some(path) => {
                let branch = blocking({
                    let path = path.clone();
                    move || git::branch_at(&path)
                })
                .await?;
                match branch {
                    Some(branch) => format!("{} on {branch}", self.shown(&path)),
                    None => self.shown(&path).to_string(),
                }
            }
            None => "a new worktree".to_owned(),
        };
        services.notice(
            NoticeKind::Feedback,
            &format!("Opened a new session in {place}"),
        );
        Ok(())
    }

    async fn list(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let dir = directory(&**session, self.cwd.as_deref()).await?;
        let entries = match blocking(move || git::list(&dir)).await? {
            Ok(entries) => entries,
            Err(refusal) => {
                say(services, &refusal);
                return Ok(());
            }
        };
        let main = entries
            .iter()
            .find(|entry| entry.main)
            .map(|entry| entry.path.clone());
        let sessions = services.sessions();
        let control = services.control();
        let mut rows = vec![
            "| Path | Branch | Created by Servo | Open in | Dirty | Unmerged |".to_owned(),
            "|---|---|---|---|---|---|".to_owned(),
        ];
        let entries: Vec<_> = entries.into_iter().filter(|entry| !entry.bare).collect();
        let mut held = holders(
            &*sessions,
            control.as_deref(),
            session.id().as_str(),
            &entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>(),
        )
        .await?
        .into_iter();
        for entry in entries {
            let held = held.next().unwrap_or_default();
            let (dirty, unmerged) = blocking({
                let (path, branch, main) = (entry.path.clone(), entry.branch.clone(), main.clone());
                let is_main = entry.main;
                move || counts(&path, branch.as_deref(), main.as_deref(), is_main)
            })
            .await?;
            rows.push(format!(
                "| `{}`{} | {} | {} | {} | {dirty} | {unmerged} |",
                self.shown(&entry.path),
                if entry.main { " (main)" } else { "" },
                entry
                    .branch
                    .as_deref()
                    .map_or_else(|| "detached".to_owned(), |branch| branch.to_string()),
                if self.manages(&entry.path) {
                    "yes"
                } else {
                    "no"
                },
                held.iter()
                    .map(|held| format!("{} (process {})", held.id, held.pid))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
        services.print(&rows.join("\n"));
        Ok(())
    }

    async fn remove(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
        name: &str,
    ) -> Result<()> {
        let dir = directory(&**session, self.cwd.as_deref()).await?;
        let entries = match blocking({
            let dir = dir.clone();
            move || git::list(&dir)
        })
        .await?
        {
            Ok(entries) => entries,
            Err(refusal) => {
                say(services, &refusal);
                return Ok(());
            }
        };
        let Some(main) = entries
            .iter()
            .find(|entry| entry.main)
            .map(|e| e.path.clone())
        else {
            services.notice(
                NoticeKind::Feedback,
                "This repository has no main checkout to remove a worktree from",
            );
            return Ok(());
        };
        let Some(worktrees) = services.worktrees() else {
            return Err(Error::Invalid(
                "This surface cannot remove worktrees".to_owned(),
            ));
        };
        let me = session.id().to_string();
        let dir = canonicalize(&dir);
        let Some((entry, held)) = self
            .choose_removal(services, entries, name, &me, &dir)
            .await?
        else {
            return Ok(());
        };
        let current = dir.starts_with(&entry.path);
        if let Some(why) = self.stays(session, &entry, &held, current).await {
            services.notice(NoticeKind::Feedback, &why);
            return Ok(());
        }
        let Some(confirmed) = self
            .confirm_removal(services, &entry, &main, current)
            .await?
        else {
            return Ok(());
        };
        let removal = Removing {
            worktrees: &*worktrees,
            entry: &entry,
            main: &main,
            dir: &dir,
            current,
        };
        match self.take(services, session, removal, confirmed).await? {
            Taken::Removed(said) => {
                services.done();
                services.notice(NoticeKind::Feedback, &said);
            }
            Taken::Kept(why) if why.is_empty() => {}
            Taken::Kept(why) => services.notice(NoticeKind::Feedback, &why),
        }
        Ok(())
    }

    /// Why `entry` is not to be removed, before the person is asked anything. `held` is who
    /// else is in it, and `current` whether this session is.
    async fn stays(
        &self,
        session: &Arc<dyn SessionHandle>,
        entry: &git::Entry,
        held: &[Holder],
        current: bool,
    ) -> Option<String> {
        if let Some(Holder { id, pid, .. }) = held.first() {
            return Some(format!(
                "Session {id} (process {pid}) is open in {}, so it is not removed\n\nHint: servo session stop {id} ends it",
                self.shown(&entry.path)
            ));
        }
        // Leaving the session would interrupt the turn, which may be writing here.
        if current && running(&**session).await {
            return Some(
                "A turn is running; remove this session's worktree after it ends".to_owned(),
            );
        }
        // git refuses a locked worktree even when forced, and finding that out
        // after leaving it would move the person for nothing.
        let reason = entry.locked.as_ref()?;
        let because = if reason.is_empty() {
            String::new()
        } else {
            format!(" ({reason})")
        };
        Some(format!(
            "{} is locked{because}, so it is not removed\n\nHint: run git worktree unlock {}",
            self.shown(&entry.path),
            entry.path.display()
        ))
    }

    /// Remove a worktree that the person agreed to lose.
    async fn take(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
        removing: Removing<'_>,
        confirmed: Confirmed,
    ) -> Result<Taken> {
        let Removing {
            worktrees,
            entry,
            main,
            dir,
            current,
        } = removing;
        let mut payload = HookPayload::new(HookPoint::WorktreeRemove);
        payload.path = Some(entry.path.display().to_string());
        payload.root = self.root.as_ref().map(|root| root.display().to_string());
        payload.branch = entry.branch.clone();
        payload.cwd = Some(dir.display().to_string());
        if let Some(reason) = session.fire_hook(payload).await.refusal() {
            return Ok(Taken::Kept(format!(
                "Worktree removal was blocked: {reason}"
            )));
        }
        if current {
            // A background job can start a turn while the person is deciding.
            if running(&**session).await {
                return Ok(Taken::Kept(
                    "A turn started, so nothing was removed; try again after it ends".to_owned(),
                ));
            }
            // A session's workspace is fixed, so leaving the worktree is a new
            // session in the main checkout. It is opened first: a refusal to open
            // it must leave the person where they were.
            services
                .switch_to(SwitchTo::New(NewSession::default().with_cwd(main)))
                .await?;
            // The session being left holds the worktree until it is closed, and
            // the surface would close it only after this command returns.
            let reason = ended_as(&**session).await;
            let closed = services.sessions().close(Arc::clone(session), reason).await;
            // Background jobs that did not stop may still be using the worktree.
            if let Err(error) = closed {
                services.warn(&Warning::new(
                    format!("the worktree is kept, because the session being left did not close cleanly: {error}"),
                    format!("once nothing is using it, run /worktree rm {}", entry.path.display()),
                ));
                return Ok(Taken::Kept(String::new()));
            }
        }
        // Forcing deletes whatever is there now, and a hook or the session being
        // closed may have written since the person was shown what would go.
        if confirmed.force {
            let path = entry.path.clone();
            if blocking(move || git::uncommitted(&path)).await?.ok() != Some(confirmed.shown) {
                return Ok(Taken::Kept(format!(
                    "{} changed after you confirmed, so it is not removed; run /worktree rm again to see what it holds now",
                    self.shown(&entry.path)
                )));
            }
        }
        let removed = worktrees
            .remove_worktree(&entry.path, confirmed.force)
            .await?;
        Ok(Taken::Removed(removed_message(
            &self.shown(&removed.path),
            &removed,
        )))
    }

    /// The worktree `name` asks for, or the one picked when it names none, with
    /// the sessions other than `me` open in it. `None` once the person has
    /// dismissed the pick or been told there is nothing to remove.
    async fn choose_removal(
        &self,
        services: &dyn FrontendServices,
        entries: Vec<git::Entry>,
        name: &str,
        me: &str,
        dir: &Path,
    ) -> Result<Option<(git::Entry, Vec<Holder>)>> {
        let sessions = services.sessions();
        let control = services.control();
        let candidates: Vec<_> = entries
            .into_iter()
            .filter(|entry| !entry.main && self.manages(&entry.path))
            .collect();
        let held = holders(
            &*sessions,
            control.as_deref(),
            me,
            &candidates
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>(),
        )
        .await?;
        let removable: Vec<_> = candidates
            .into_iter()
            .zip(held)
            .map(|(entry, mut held)| {
                held.retain(|held| !held.me);
                (entry, held)
            })
            .collect();
        let chosen = if name.is_empty() {
            let free: Vec<_> = removable
                .into_iter()
                .filter(|(_, held)| held.is_empty())
                .collect();
            if free.is_empty() {
                services.notice(
                    NoticeKind::Feedback,
                    "No worktree Servo created is free to remove; /worktree ls lists them",
                );
                return Ok(None);
            }
            let items = free
                .iter()
                .map(|(entry, _)| {
                    let branch = entry.branch.as_deref().unwrap_or("detached");
                    let detail = if dir.starts_with(&entry.path) {
                        format!("{branch}, this session")
                    } else {
                        branch.to_owned()
                    };
                    PickItem::new(self.shown(&entry.path)).with_detail(detail)
                })
                .collect();
            match services.pick("Remove which worktree?", items).await? {
                Some(index) => free.into_iter().nth(index),
                None => return Ok(None),
            }
        } else {
            removable.into_iter().find(|(entry, _)| {
                // A drawn name is now shown with its leading prefix, such as
                // `agents/mechanical-dragon-7d2`: matching on the whole relative
                // tail, not just the leaf, lets that name be typed back in.
                entry.path.ends_with(name) || entry.path == Path::new(name)
            })
        };
        if chosen.is_none() {
            services.notice(
                NoticeKind::Feedback,
                &format!("No worktree named {name} that Servo created; /worktree ls lists them"),
            );
        }
        Ok(chosen)
    }

    /// Show what removing `entry` would lose and ask, in a list that starts on
    /// keeping it. `None` keeps it.
    async fn confirm_removal(
        &self,
        services: &dyn FrontendServices,
        entry: &git::Entry,
        main: &Path,
        current: bool,
    ) -> Result<Option<Confirmed>> {
        let (shown_path, entry_of, main_of) =
            (self.shown(&entry.path), entry.clone(), main.to_path_buf());
        let assessed = blocking(move || assess(&shown_path, &entry_of, &main_of)).await?;
        let (removal, shown) = match assessed {
            Ok(assessed) => assessed,
            Err(refusal) => {
                say(services, &refusal);
                return Ok(None);
            }
        };
        if !removal.notes.is_empty() {
            let report = removal.notes.join("\n\n");
            // The list opens over the transcript and takes the keys that scroll
            // it, so a long report is read on a page of its own first. A surface
            // with no page shows it in the transcript alone.
            if report.lines().count() > REPORT_FITS {
                let page = Page::text("What removing this worktree takes", report.clone());
                let _ = services.page(page).await;
            }
            services.print(&report);
        }
        let mut effect = removal.effect;
        if current {
            effect.push_str(", then opens a session in the main checkout");
        }
        let name = entry.branch.clone().unwrap_or_else(|| leaf(&entry.path));
        let items = vec![
            PickItem::new("Keep").with_detail("nothing is removed"),
            PickItem::new("Remove").with_detail(effect),
        ];
        if services
            .pick(&format!("Remove worktree {name}?"), items)
            .await?
            != Some(1)
        {
            services.notice(NoticeKind::Feedback, "Nothing was removed");
            return Ok(None);
        }
        Ok(Some(Confirmed {
            force: removal.force,
            shown,
        }))
    }

    fn manages(&self, path: &Path) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| path.starts_with(canonicalize(root)))
    }

    fn shown(&self, path: &Path) -> String {
        shown_path(path, self.home.as_deref())
    }
}

#[async_trait]
impl SlashCommand for BranchCommand {
    fn name(&self) -> &str {
        "branch"
    }

    fn summary(&self) -> &str {
        "Show this session's branch, or switch it in place"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Finding branches").with_argument("Switching to {}")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        "[name]"
    }

    fn details(&self) -> &str {
        "With no argument it names the branch, the checkout, and the upstream. With a \
         name it switches this checkout to that branch: the local one, else \
         `origin/<name>` with tracking, else a new branch from HEAD. It refuses while a \
         turn runs, while tracked files have uncommitted changes, and for a branch \
         another worktree has checked out. After a space, the prompt lists the branches it \
         can switch to, newest commit first. The conversation is not changed."
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let Ok(dir) = directory(&*session, self.cwd.as_deref()).await else {
            return Vec::new();
        };
        match blocking(move || git::branches(&dir)).await {
            Ok(Ok(branches)) => offered(branches, args),
            _ => Vec::new(),
        }
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let name = args.trim();
        let dir = directory(&*session, self.cwd.as_deref()).await?;
        if name.is_empty() {
            return branch_status(services, &dir, self.home.as_deref()).await;
        }
        if running(&*session).await {
            services.notice(NoticeKind::Feedback, TURN_RUNNING);
            return Ok(());
        }
        // Every session that works in this checkout is kept from starting a turn until
        // its files are those of the other branch.
        let _held = match held_still(services, session.id().as_str(), &dir).await? {
            Ok(held) => held,
            Err(refusal) => {
                services.notice(NoticeKind::Feedback, &refusal);
                return Ok(());
            }
        };
        let switched = blocking({
            let (dir, name) = (dir.clone(), name.to_owned());
            move || git::switch(&dir, &name)
        })
        .await?;
        match switched {
            Ok(switched) => {
                let tracking = switched.upstream.as_deref().map_or_else(
                    || "with no upstream".to_owned(),
                    |up| format!("tracking {up}"),
                );
                let what = if switched.unchanged {
                    "Already on"
                } else if switched.created {
                    "Switched to new branch"
                } else {
                    "Switched to"
                };
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!(
                        "{what} {} in {}, {tracking}",
                        switched.branch,
                        self.shown(&dir)
                    ),
                );
            }
            Err(refusal) => {
                if let Some(other) = refusal.blocked_by_worktree() {
                    let other = other.to_path_buf();
                    let control = services.control();
                    let held = holders(
                        &*services.sessions(),
                        control.as_deref(),
                        session.id().as_str(),
                        std::slice::from_ref(&other),
                    )
                    .await?
                    .pop()
                    .unwrap_or_default();
                    let by = held
                        .first()
                        .map(|held| {
                            format!(", where session {} (process {}) is open", held.id, held.pid)
                        })
                        .unwrap_or_default();
                    services.notice(NoticeKind::Feedback, &format!(
                        "{name} is checked out in {}{by}, so this checkout cannot switch to it\n\nHint: a branch can be checked out in one worktree at a time",
                        self.shown(&other)
                    ));
                } else {
                    say(services, &refusal);
                }
            }
        }
        Ok(())
    }
}

/// The branches whose name has `typed` in it, those that start with it first.
fn offered(mut branches: Vec<git::Branch>, typed: &str) -> Vec<Completion> {
    let typed = typed.trim().to_lowercase();
    branches.retain(|branch| branch.name.to_lowercase().contains(&typed));
    branches.sort_by_key(|branch| !branch.name.to_lowercase().starts_with(&typed));
    branches.truncate(OFFERED);
    let row = |branch: git::Branch| {
        let detail = match branch.remote {
            true => format!("on origin, {}", branch.age),
            false => branch.age,
        };
        Completion::new(branch.name, detail)
    };
    branches.into_iter().map(row).collect()
}

impl BranchCommand {
    fn shown(&self, path: &Path) -> String {
        shown_path(path, self.home.as_deref())
    }
}

/// `/branch` with no argument.
async fn branch_status(
    services: &dyn FrontendServices,
    dir: &Path,
    home: Option<&Path>,
) -> Result<()> {
    let found = blocking({
        let dir = dir.to_path_buf();
        move || {
            Checkout::detect(&dir).map(|checkout| {
                let upstream = git::upstream(&checkout.root).ok().flatten();
                (checkout, upstream)
            })
        }
    })
    .await?;
    services.done();
    match found {
        None => services.notice(
            NoticeKind::Feedback,
            &format!("{} is not in a git checkout", shown_path(dir, home)),
        ),
        Some((checkout, upstream)) => services.notice(
            NoticeKind::Feedback,
            &format!(
                "{} in {}",
                head_line(&checkout, upstream.as_deref()),
                shown_path(&checkout.root, home)
            ),
        ),
    }
    Ok(())
}

fn head_line(checkout: &Checkout, upstream: Option<&str>) -> String {
    match &checkout.head {
        Some(Head::Branch(branch)) => match upstream {
            Some(upstream) => format!("On branch {branch}, tracking {upstream}"),
            None => format!("On branch {branch}, with no upstream"),
        },
        Some(Head::Detached(commit)) => {
            format!("HEAD is detached at {}", commit.get(..7).unwrap_or(commit))
        }
        None => "HEAD is not on a branch".to_owned(),
    }
}

/// For each of `dirs`, the sessions stored under it or one of its
/// subdirectories that a process holds open now, `me` being the one that asks.
///
/// The session list is read once for every directory asked about, so a surface
/// showing many worktrees does not list all stored sessions once per worktree.
/// Listed with no limit and matched by prefix rather than exact equality:
/// `ListFilter::in_dir` would exclude a session started in a subdirectory of
/// `dir`, and the manager's own default page could leave a holder past its
/// edge out of a safety check this cannot afford to get wrong. A run that is not
/// saved is in no list a person sees, but it works in its directory all the same.
async fn holders(
    sessions: &dyn Sessions,
    control: Option<&dyn SessionControl>,
    me: &str,
    dirs: &[PathBuf],
) -> Result<Vec<Vec<Holder>>> {
    let canonical: Vec<_> = dirs.iter().map(|dir| canonicalize(dir)).collect();
    let listing = sessions
        .list(ListFilter::all().with_limit(usize::MAX))
        .await?;
    let mut held = vec![Vec::new(); dirs.len()];
    let Some(control) = control else {
        return Ok(held);
    };
    let saved = listing.entries.into_iter().map(|meta| (meta, true));
    let unsaved = listing.unsaved.into_iter().map(|meta| (meta, false));
    for (meta, saved) in saved.chain(unsaved) {
        let cwd = canonicalize(Path::new(&meta.cwd));
        let matching: Vec<_> = canonical
            .iter()
            .enumerate()
            .filter(|(_, dir)| cwd.starts_with(dir))
            .map(|(index, _)| index)
            .collect();
        if matching.is_empty() {
            continue;
        }
        if let Some(pid) = control.holder(&meta.id).await? {
            let id = meta.id.to_string();
            let holder = Holder {
                me: id == me,
                id,
                pid,
                cwd,
                title: meta.title,
                agent: meta.parent_id.is_some(),
                saved,
            };
            for index in matching {
                held[index].push(holder.clone());
            }
        }
    }
    Ok(held)
}

/// Keep every session that works in the checkout of `dir` from running a turn, or say
/// which one is running one.
async fn held_still(
    services: &dyn FrontendServices,
    me: &str,
    dir: &Path,
) -> Result<std::result::Result<Vec<TurnHold>, String>> {
    let Some(control) = services.control() else {
        return Ok(Ok(Vec::new()));
    };
    let Some(root) = Checkout::detect(dir).map(|checkout| checkout.root) else {
        return Ok(Ok(Vec::new()));
    };
    let sessions = services.sessions();
    let held = holders(&*sessions, Some(&*control), me, std::slice::from_ref(&root)).await?;
    let mut holds = Vec::new();
    for holder in held.into_iter().flatten() {
        // One in a checkout inside this one has files of its own.
        if Checkout::detect(&holder.cwd)
            .is_none_or(|it| canonicalize(&it.root) != canonicalize(&root))
        {
            continue;
        }
        let Some(hold) = control
            .hold_turns(&SessionId::new(holder.id.clone()))
            .await?
        else {
            let name = match holder.title {
                _ if holder.me => return Ok(Err(TURN_RUNNING.to_owned())),
                Some(title) => format!("“{title}”"),
                None => format!("session {}", holder.id),
            };
            return Ok(Err(format!(
                "{name} is at work in this checkout; switch branches after it ends"
            )));
        };
        holds.push(hold);
    }
    Ok(Ok(holds))
}

/// `path`, resolved through symlinks when it can be, unresolved otherwise.
fn canonicalize(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// What to tell the person once `removed` is gone, shown as `shown`.
pub fn removed_message(shown: &str, removed: &WorktreeRemoved) -> String {
    let mut said = format!("Removed {shown}");
    match (
        &removed.branch,
        removed.branch_deleted,
        &removed.kept_because,
    ) {
        (Some(branch), true, _) => said.push_str(&format!(" and deleted branch {branch}")),
        (Some(branch), false, Some(why)) => {
            said.push_str(&format!("; branch {branch} is kept: {why}"));
        }
        (Some(branch), false, None) => said.push_str(&format!("; branch {branch} is kept")),
        (None, _, _) => {}
    }
    said
}

/// What removing a worktree takes, said before the person is asked.
#[derive(Debug)]
pub struct Removal {
    /// Whether git has to be forced, which deletes what is not committed.
    pub force: bool,
    /// What the person reads before answering: the work at stake.
    pub notes: Vec<String>,
    /// The work that is gone for good once it is removed, each in a few words.
    pub lost: Vec<String>,
    /// What the row that removes it says it does.
    pub effect: String,
}

/// What removing `entry` of the repository at `main` would lose, shown as `shown`,
/// and what was not committed when that was read.
///
/// # Errors
///
/// git refused.
pub fn assess(
    shown: &str,
    entry: &git::Entry,
    main: &Path,
) -> std::result::Result<(Removal, Vec<git::Uncommitted>), Refusal> {
    let changes = git::changes(&entry.path)?;
    let uncommitted = git::uncommitted(&entry.path)?;
    let unmerged = match (&entry.branch, &entry.head) {
        (Some(branch), _) => git::unmerged(main, branch)?,
        // A detached worktree has no branch to keep its commits reachable, so the
        // question is whether removing it would lose any: the same check, against
        // its own HEAD commit.
        (None, Some(head)) => git::unreachable_from_main(main, head)?,
        (None, None) => Vec::new(),
    };
    let removal = plan_removal(shown, entry.branch.as_deref(), &changes, &unmerged);
    Ok((removal, uncommitted))
}

/// Work out what removing a worktree would lose.
///
/// Pure so every wording is checked without a filesystem or a surface. `branch`
/// is `None` for a detached HEAD, whose unmerged commits nothing else reaches, so
/// removing the worktree loses them.
fn plan_removal(
    shown: &str,
    branch: Option<&str>,
    changes: &git::Changes,
    unmerged: &[String],
) -> Removal {
    let mut notes = Vec::new();
    let mut lost = Vec::new();
    if changes.dirty_count > 0 {
        notes.push(format!(
            "{shown} has changes that are not committed, and removing it deletes them:\n\n{}",
            listed_total(&changes.dirty, changes.dirty_count, changes.truncated)
        ));
        let files = if changes.dirty_count == 1 {
            "file"
        } else {
            "files"
        };
        let at_least = if changes.truncated { "at least " } else { "" };
        lost.push(format!(
            "{at_least}{} uncommitted {files}",
            changes.dirty_count
        ));
    }
    // Cut off status output is not proof of a clean tree: a change could sit
    // past the cutoff, and a forced removal would take it.
    if changes.truncated {
        notes.push(
            "git's status output was cut off, so there may be changes this does not list."
                .to_owned(),
        );
    }
    let commits = if unmerged.len() == 1 {
        "commit"
    } else {
        "commits"
    };
    match branch {
        _ if unmerged.is_empty() => {}
        Some(branch) => notes.push(format!(
            "Branch {branch} has {} {commits} nothing else reaches, and it is kept:\n\n{}",
            unmerged.len(),
            listed(unmerged)
        )),
        None => {
            notes.push(format!(
                "{shown} is at a commit nothing else reaches, and removing it loses {} {commits}:\n\n{}\n\nHint: to keep them, keep the worktree and run /branch <name> from a session in it",
                unmerged.len(),
                listed(unmerged)
            ));
            lost.push(format!("{} {commits}", unmerged.len()));
        }
    }
    let ignored = ignored_note(changes);
    if !ignored.is_empty() {
        notes.push(ignored);
    }
    Removal {
        force: changes.dirty_count > 0 || changes.truncated,
        effect: if lost.is_empty() {
            "deletes the checkout".to_owned()
        } else {
            format!("deletes {}", lost.join(" and "))
        },
        notes,
        lost,
    }
}

/// How much of a worktree is not committed, and how many of its branch's commits
/// nothing else has. Each is `None` where git could not say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// The entries that are not committed, and whether there may be more.
    pub dirty: Option<(usize, bool)>,
    /// `None` also for the main checkout and a detached HEAD, which have no branch
    /// of their own to count.
    pub unmerged: Option<usize>,
}

/// The counts of the worktree at `path`, on `branch`, in the repository whose main
/// checkout is `main`.
#[must_use]
pub fn counts_of(path: &Path, branch: Option<&str>, main: Option<&Path>, is_main: bool) -> Counts {
    let dirty = git::changes(path)
        .ok()
        .map(|changes| (changes.dirty_count, changes.truncated));
    let unmerged = match (is_main, branch, main) {
        (false, Some(branch), Some(main)) => git::unmerged(main, branch)
            .ok()
            .map(|commits| commits.len()),
        _ => None,
    };
    Counts { dirty, unmerged }
}

/// A worktree's dirty-file and unmerged-commit counts, as table cells.
fn counts(
    path: &Path,
    branch: Option<&str>,
    main: Option<&Path>,
    is_main: bool,
) -> (String, String) {
    let counted = counts_of(path, branch, main, is_main);
    let dirty = counted.dirty.map_or_else(
        || "?".to_owned(),
        |(count, truncated)| count_cell(count, truncated),
    );
    let unmerged = match (is_main, branch, main) {
        (false, Some(_), Some(_)) => counted
            .unmerged
            .map_or_else(|| "?".to_owned(), |commits| commits.to_string()),
        _ => String::new(),
    };
    (dirty, unmerged)
}

/// The directory a session works in.
///
/// The session's own answer first: one that has not sent a turn has no
/// `session.created` to read it from. The host's working directory is the last
/// resort, for a handle that cannot say at all.
async fn directory(session: &dyn SessionHandle, cwd: Option<&Path>) -> Result<PathBuf> {
    if let Some(cwd) = session.cwd() {
        return Ok(cwd);
    }
    if let Some(info) = session
        .snapshot()
        .await
        .ok()
        .and_then(|snapshot| snapshot.session)
    {
        return Ok(PathBuf::from(info.cwd));
    }
    cwd.map(Path::to_path_buf).ok_or_else(|| {
        Error::Invalid(
            "cannot tell which directory to look in: the host supplied no working directory"
                .to_owned(),
        )
    })
}

/// Whether a turn is in flight, asked of the session rather than of a screen:
/// `wait_idle` stays pending while one runs, so a probe of no duration tells.
async fn running(session: &dyn SessionHandle) -> bool {
    tokio::time::timeout(Duration::ZERO, session.wait_idle())
        .await
        .is_err()
}

/// Why `/branch <name>` waits.
const TURN_RUNNING: &str = "A turn is running; switch branches after it ends";

/// Run git off the async thread: a checkout of a large tree takes seconds.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Process(format!("the git task stopped: {error}")))
}

fn say(services: &dyn FrontendServices, refusal: &Refusal) {
    let problem = capitalised(&refusal.problem);
    match &refusal.hint {
        Some(hint) => services.notice(NoticeKind::Feedback, &format!("{problem}\n\nHint: {hint}")),
        None => services.notice(NoticeKind::Feedback, &problem),
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A count as a table cell; `+` marks a lower bound cut off by git's output
/// limit.
fn count_cell(count: usize, truncated: bool) -> String {
    if truncated {
        format!("{count}+")
    } else {
        count.to_string()
    }
}

/// A sentence about the ignored entries git deletes with the worktree, or
/// nothing when there are none.
fn ignored_note(changes: &git::Changes) -> String {
    if changes.ignored_count == 0 {
        return String::new();
    }
    let count = changes.ignored_count;
    let lower_bound = if changes.truncated { "at least " } else { "" };
    let noun = if count == 1 { "entry" } else { "entries" };
    format!("It also has {lower_bound}{count} ignored {noun}, which git removes with the worktree.")
}

/// At most [`LISTED`] lines as a list, and how many more there are.
fn listed(lines: &[String]) -> String {
    listed_total(lines, lines.len(), false)
}

/// At most [`LISTED`] lines as a list, and how many more there are. With
/// `truncated`, the total is a lower bound and the rest says so.
fn listed_total(lines: &[String], total: usize, truncated: bool) -> String {
    let mut out: Vec<String> = lines
        .iter()
        .take(LISTED)
        .map(|line| format!("- {}", line.trim()))
        .collect();
    let shown = lines.len().min(LISTED);
    let total = total.max(shown);
    if total > shown {
        let at_least = if truncated { "at least " } else { "" };
        out.push(format!("- and {at_least}{} more", total - shown));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests;
