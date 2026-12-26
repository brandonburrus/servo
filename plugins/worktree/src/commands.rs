//! `/worktree` and `/branch`: what checkout a session works in, and changing it.
//!
//! Both talk to the person and never to the model, so nothing either does is
//! committed to a session's log. Creating and removing a worktree goes through
//! the session manager, which owns the trust decision a worktree carries; reading
//! a checkout and switching its branch are plain git, done here.

use servo_agent_sdk::{EndReason, NewSession, Page, SwitchTo, TurnReason, Warning};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, Completion, Error, FrontendServices, HookOutcome, HookPayload, HookPoint,
    HostContext, ListFilter, NoticeKind, PickItem, Result, SessionControl, SessionHandle, Sessions,
    SlashCommand, WorktreeRemoved,
};

use crate::git::{self, Checkout, Head, Refusal};

/// How many files or commits a refusal names before it says how many more.
const LISTED: usize = 20;

/// The most branches the prompt offers.
const OFFERED: usize = 100;

/// How many lines of what a removal takes can be read around the list that
/// asks about it.
const REPORT_FITS: usize = 8;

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
        "Show this session's checkout, or create, list, and remove worktrees"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn details(&self) -> &str {
        "Reports this session's checkout, and creates, lists, and removes worktrees.\n\n\
         - With no argument: the checkout, its branch and upstream, and other sessions in it\n\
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
            "" => {
                status(
                    services,
                    &session,
                    self.home.as_deref(),
                    self.cwd.as_deref(),
                )
                .await
            }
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
        if let Some(reason) = hook_refusal(session.fire_hook(payload).await) {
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
                    .map(|(id, pid)| format!("{id} (process {pid})"))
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
        if let Some((id, pid)) = held.first() {
            services.notice(
                NoticeKind::Feedback,
                &format!(
                    "Session {id} (process {pid}) is open in {}, so it is not removed\n\nHint: servo session stop {id} ends it",
                    self.shown(&entry.path)
                ),
            );
            return Ok(());
        }
        let current = dir.starts_with(&entry.path);
        // Leaving the session would interrupt the turn, which may be writing here.
        if current && running(&**session).await {
            services.notice(
                NoticeKind::Feedback,
                "A turn is running; remove this session's worktree after it ends",
            );
            return Ok(());
        }
        // git refuses a locked worktree even when forced, and finding that out
        // after leaving it would move the person for nothing.
        if let Some(reason) = &entry.locked {
            let because = if reason.is_empty() {
                String::new()
            } else {
                format!(" ({reason})")
            };
            services.notice(
                NoticeKind::Feedback,
                &format!(
                    "{} is locked{because}, so it is not removed\n\nHint: run git worktree unlock {}",
                    self.shown(&entry.path),
                    entry.path.display()
                ),
            );
            return Ok(());
        }
        let Some(confirmed) = self
            .confirm_removal(services, &entry, &main, current)
            .await?
        else {
            return Ok(());
        };
        let mut payload = HookPayload::new(HookPoint::WorktreeRemove);
        payload.path = Some(entry.path.display().to_string());
        payload.root = self.root.as_ref().map(|root| root.display().to_string());
        payload.branch = entry.branch.clone();
        payload.cwd = Some(dir.display().to_string());
        if let Some(reason) = hook_refusal(session.fire_hook(payload).await) {
            services.notice(
                NoticeKind::Feedback,
                &format!("Worktree removal was blocked: {reason}"),
            );
            return Ok(());
        }
        if current {
            // A background job can start a turn while the person is deciding.
            if running(&**session).await {
                services.notice(
                    NoticeKind::Feedback,
                    "A turn started, so nothing was removed; try again after it ends",
                );
                return Ok(());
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
                return Ok(());
            }
        }
        // Forcing deletes whatever is there now, and a hook or the session being
        // closed may have written since the person was shown what would go.
        if confirmed.force {
            let path = entry.path.clone();
            if blocking(move || git::uncommitted(&path)).await?.ok() != Some(confirmed.shown) {
                services.notice(
                    NoticeKind::Feedback,
                    &format!(
                        "{} changed after you confirmed, so it is not removed; run /worktree rm again to see what it holds now",
                        self.shown(&entry.path)
                    ),
                );
                return Ok(());
            }
        }
        let removed = worktrees
            .remove_worktree(&entry.path, confirmed.force)
            .await?;
        services.done();
        services.notice(
            NoticeKind::Feedback,
            &removed_message(&self.shown(&removed.path), &removed),
        );
        Ok(())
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
    ) -> Result<Option<(git::Entry, Vec<(String, u32)>)>> {
        let sessions = services.sessions();
        let control = services.control();
        let candidates: Vec<_> = entries
            .into_iter()
            .filter(|entry| !entry.main && self.manages(&entry.path))
            .collect();
        let held = holders(
            &*sessions,
            control.as_deref(),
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
                held.retain(|(id, _)| id != me);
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
        let name = entry.branch.clone().unwrap_or_else(|| {
            entry
                .path
                .file_name()
                .map_or_else(String::new, |leaf| leaf.to_string_lossy().into_owned())
        });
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
        shown(path, self.home.as_deref())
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
            services.notice(
                NoticeKind::Feedback,
                "A turn is running; switch branches after it ends",
            );
            return Ok(());
        }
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
                        std::slice::from_ref(&other),
                    )
                    .await?
                    .pop()
                    .unwrap_or_default();
                    let by = held
                        .first()
                        .map(|(id, pid)| format!(", where session {id} (process {pid}) is open"))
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
        shown(path, self.home.as_deref())
    }
}

/// `/worktree` with no argument: the checkout, its branch, and who else is in it.
async fn status(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Result<()> {
    let dir = directory(&**session, cwd).await?;
    let found = blocking({
        let dir = dir.clone();
        move || {
            Checkout::detect(&dir).map(|checkout| {
                let upstream = git::upstream(&checkout.root).ok().flatten();
                (checkout, upstream)
            })
        }
    })
    .await?;
    let Some((checkout, upstream)) = found else {
        services.done();
        services.notice(
            NoticeKind::Feedback,
            &format!("{} is not in a git checkout", shown(&dir, home)),
        );
        return Ok(());
    };
    let mut lines = vec![match (checkout.is_linked(), checkout.main()) {
        (false, _) => format!(
            "Working in {}, the main checkout",
            shown(&checkout.root, home)
        ),
        (true, Some(main)) => format!(
            "Working in {}, a worktree of {}",
            shown(&checkout.root, home),
            shown(&main, home)
        ),
        (true, None) => format!(
            "Working in {}, a worktree of a bare repository",
            shown(&checkout.root, home)
        ),
    }];
    lines.push(head_line(&checkout, upstream.as_deref()));
    let control = services.control();
    let others: Vec<_> = holders(
        &*services.sessions(),
        control.as_deref(),
        std::slice::from_ref(&checkout.root),
    )
    .await?
    .pop()
    .unwrap_or_default()
    .into_iter()
    .filter(|(id, _)| *id != session.id().to_string())
    .collect();
    lines.push(if others.is_empty() {
        "No other session is open in this checkout".to_owned()
    } else {
        format!(
            "Also open in this checkout, on the same branch: {}",
            others
                .iter()
                .map(|(id, pid)| format!("session {id} (process {pid})"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    services.print(&lines.join("\n\n"));
    Ok(())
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
            &format!("{} is not in a git checkout", shown(dir, home)),
        ),
        Some((checkout, upstream)) => services.notice(
            NoticeKind::Feedback,
            &format!(
                "{} in {}",
                head_line(&checkout, upstream.as_deref()),
                shown(&checkout.root, home)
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
/// subdirectories that a process holds open now, as id and pid.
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
    dirs: &[PathBuf],
) -> Result<Vec<Vec<(String, u32)>>> {
    let canonical: Vec<_> = dirs.iter().map(|dir| canonicalize(dir)).collect();
    let listing = sessions
        .list(ListFilter::all().with_limit(usize::MAX))
        .await?;
    let mut held = vec![Vec::new(); dirs.len()];
    let Some(control) = control else {
        return Ok(held);
    };
    for meta in listing.entries.into_iter().chain(listing.unsaved) {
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
            for index in matching {
                held[index].push((meta.id.to_string(), pid));
            }
        }
    }
    Ok(held)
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

/// Run git off the async thread: a checkout of a large tree takes seconds.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Process(format!("the git task stopped: {error}")))
}

/// Why a hook did not let an operation continue, if it did not.
fn hook_refusal(outcome: HookOutcome) -> Option<String> {
    match outcome {
        HookOutcome::Continue => None,
        HookOutcome::Block { reason }
        | HookOutcome::Deny { reason }
        | HookOutcome::Stop { reason }
        | HookOutcome::Allow { reason }
        | HookOutcome::Ask { reason } => Some(reason),
        _ => Some("blocked by a hook".to_owned()),
    }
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

/// A path as a person reads it: under the host's home directory, written from `~`.
fn shown(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests;
