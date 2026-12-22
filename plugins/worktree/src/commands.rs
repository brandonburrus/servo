//! `/worktree` and `/branch`: what checkout a session works in, and changing it.
//!
//! Both talk to the person and never to the model, so nothing either does is
//! committed to a session's log. Creating and removing a worktree goes through
//! the session manager, which owns the trust decision a worktree carries; reading
//! a checkout and switching its branch are plain git, done here.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, CreateOpts, Error, FrontendServices, HookOutcome, HookPayload, HookPoint,
    ListFilter, PickItem, Result, SessionHandle, SessionManager, SlashCommand,
};

use crate::git::{self, Checkout, Head, Refusal};

/// How many files or commits a refusal names before it says how many more.
const LISTED: usize = 20;

/// `/worktree`: report, create, list, or remove worktrees.
#[derive(Clone, Debug)]
pub(crate) struct WorktreeCommand {
    /// Where Servo creates worktrees; a worktree under it is one Servo made.
    pub(crate) root: Option<PathBuf>,
}

/// `/branch`: report or switch the session's branch in place.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BranchCommand;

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
        "With no argument it names the checkout this session works in, its branch and \
         upstream, and any other session open in it. `new [name]` creates a worktree on \
         branch `servo/<name>` from this session's HEAD and switches to a fresh session \
         in it. `ls` (or `list`) shows every worktree of the repository with the session \
         holding it and its dirty and unmerged counts. `rm [name]` (or `remove`, \
         `delete`) removes a worktree Servo created, never forcing it: a worktree with \
         changes or one a session holds is refused, and its branch is deleted only when \
         git agrees it is merged."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new(
                "new",
                "Create a worktree and switch to a fresh session in it",
            )
            .with_usage("[name]")
            .with_details(
                "Creates a worktree on branch `servo/<name>` from this session's HEAD and \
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
                    "Removes a worktree Servo created, never forcing it: a worktree with changes \
                     or one a session holds is refused, and its branch is deleted only when git \
                     agrees it is merged.",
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
            "" => status(services, &session).await,
            "new" => self.create(services, &session, rest).await,
            "ls" | "list" if rest.is_empty() => self.list(services, &session).await,
            "rm" | "remove" | "delete" => self.remove(services, &session, rest).await,
            _ => {
                services.print(&format!(
                    "`/worktree {args}` is not something it does; it takes \
                     `[new [name] | ls | rm [name]]`"
                ));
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
        let dir = directory(&**session).await?;
        let mut payload = HookPayload::new(HookPoint::WorktreeCreate);
        payload.source = Some("manual".to_owned());
        payload.name = name.clone();
        payload.cwd = Some(dir.display().to_string());
        payload.root = self.root.as_ref().map(|root| root.display().to_string());
        payload.branch = name
            .as_ref()
            .map(|name| format!("{}{name}", git::BRANCH_PREFIX));
        if let Some(reason) = hook_refusal(session.fire_hook(payload).await) {
            services.print(&format!("Worktree creation was blocked: {reason}"));
            return Ok(());
        }
        let opened = services
            .manager()
            .create(CreateOpts::none().with_cwd(dir).with_worktree(name))
            .await?;
        for warning in &opened.warnings {
            services.print(&format!("Warning: {warning}"));
        }
        let place = match opened.session.cwd() {
            Some(path) => {
                let branch = blocking({
                    let path = path.clone();
                    move || git::branch_at(&path)
                })
                .await?;
                match branch {
                    Some(branch) => format!("`{}` on `{branch}`", shown(&path)),
                    None => format!("`{}`", shown(&path)),
                }
            }
            None => "a new worktree".to_owned(),
        };
        services.print(&format!("Opened a new session in {place}"));
        services.switch_to(opened.session).await
    }

    async fn list(
        &self,
        services: &dyn FrontendServices,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let dir = directory(&**session).await?;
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
        let manager = services.manager();
        let mut rows = vec![
            "| Path | Branch | Created by Servo | Open in | Dirty | Unmerged |".to_owned(),
            "|---|---|---|---|---|---|".to_owned(),
        ];
        for entry in entries.into_iter().filter(|entry| !entry.bare) {
            let held = holders(&*manager, &entry.path).await?;
            let (dirty, unmerged) = blocking({
                let (path, branch, main) = (entry.path.clone(), entry.branch.clone(), main.clone());
                let is_main = entry.main;
                move || counts(&path, branch.as_deref(), main.as_deref(), is_main)
            })
            .await?;
            rows.push(format!(
                "| `{}`{} | {} | {} | {} | {dirty} | {unmerged} |",
                shown(&entry.path),
                if entry.main { " (main)" } else { "" },
                entry
                    .branch
                    .as_deref()
                    .map_or_else(|| "detached".to_owned(), |branch| format!("`{branch}`")),
                if self.manages(&entry.path) {
                    "yes"
                } else {
                    "no"
                },
                held.iter()
                    .map(|(id, pid)| format!("`{id}` (process {pid})"))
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
        let dir = directory(&**session).await?;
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
            services.print("This repository has no main checkout to remove a worktree from");
            return Ok(());
        };
        let manager = services.manager();
        let mut removable = Vec::new();
        for entry in entries
            .into_iter()
            .filter(|entry| !entry.main && self.manages(&entry.path))
        {
            let held = holders(&*manager, &entry.path).await?;
            removable.push((entry, held));
        }
        let chosen = if name.is_empty() {
            let free: Vec<_> = removable
                .into_iter()
                .filter(|(_, held)| held.is_empty())
                .collect();
            if free.is_empty() {
                services.print(
                    "No worktree Servo created is free to remove; `/worktree ls` lists them",
                );
                return Ok(());
            }
            let items = free
                .iter()
                .map(|(entry, _)| {
                    PickItem::new(shown(&entry.path)).with_detail(
                        entry
                            .branch
                            .clone()
                            .unwrap_or_else(|| "detached".to_owned()),
                    )
                })
                .collect();
            match services.pick("Remove which worktree?", items).await? {
                Some(index) => free.into_iter().nth(index),
                None => return Ok(()),
            }
        } else {
            removable.into_iter().find(|(entry, _)| {
                // A drawn name is now shown with its leading prefix, such as
                // `agents/mechanical-dragon-7d2`: matching on the whole relative
                // tail, not just the leaf, lets that name be typed back in.
                entry.path.ends_with(name) || entry.path == Path::new(name)
            })
        };
        let Some((entry, held)) = chosen else {
            services.print(&format!(
                "No worktree named `{name}` that Servo created; `/worktree ls` lists them"
            ));
            return Ok(());
        };
        if dir.starts_with(&entry.path) {
            services.print(&format!(
                "This session works in `{}`, so it cannot remove it\n\nHint: switch to another session first, with `/new` or `/resume`",
                shown(&entry.path)
            ));
            return Ok(());
        }
        if let Some((id, pid)) = held.first() {
            services.print(&format!(
                "Session `{id}` (process {pid}) is open in `{}`, so it is not removed",
                shown(&entry.path)
            ));
            return Ok(());
        }
        let report = blocking({
            let (path, branch, head, main) = (
                entry.path.clone(),
                entry.branch.clone(),
                entry.head.clone(),
                main.clone(),
            );
            move || -> std::result::Result<(Vec<String>, Vec<String>), Refusal> {
                let dirty = git::dirty_files(&path, true)?;
                let unmerged = match (&branch, &head) {
                    (Some(branch), _) => git::unmerged(&main, branch)?,
                    // A detached worktree has no branch to keep its commits
                    // reachable, so the question is whether removing it would
                    // lose any: the same check, against its own HEAD commit.
                    (None, Some(head)) => git::unreachable_from_main(&main, head)?,
                    (None, None) => Vec::new(),
                };
                Ok((dirty, unmerged))
            }
        })
        .await?;
        let (dirty, unmerged) = match report {
            Ok(report) => report,
            Err(refusal) => {
                say(services, &refusal);
                return Ok(());
            }
        };
        if !dirty.is_empty() {
            services.print(&format!(
                "`{}` has changes that are not committed, so it is not removed:\n\n{}\n\nHint: commit or discard them first",
                shown(&entry.path),
                listed(&dirty)
            ));
            return Ok(());
        }
        if entry.branch.is_none() && !unmerged.is_empty() {
            services.print(&format!(
                "`{}` is at a commit nothing else reaches, with {} commits that removing it would lose:\n\n{}\n\nHint: from a session in that worktree, `/branch <name>` keeps them before you remove it",
                shown(&entry.path),
                unmerged.len(),
                listed(&unmerged)
            ));
            return Ok(());
        }
        let branch = entry
            .branch
            .clone()
            .unwrap_or_else(|| "detached".to_owned());
        let question = if unmerged.is_empty() {
            format!(
                "Remove `{}` (branch `{branch}`)? Type `yes` to remove it",
                shown(&entry.path)
            )
        } else {
            format!(
                "Branch `{branch}` has {} commits nothing else reaches, and it will be kept:\n\n{}\n\nRemove `{}`? Type `yes` to remove it",
                unmerged.len(),
                listed(&unmerged),
                shown(&entry.path)
            )
        };
        let answer = services.ask(&question).await?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            services.print("Nothing was removed");
            return Ok(());
        }
        let mut payload = HookPayload::new(HookPoint::WorktreeRemove);
        payload.path = Some(entry.path.display().to_string());
        payload.root = self.root.as_ref().map(|root| root.display().to_string());
        payload.branch = entry.branch.clone();
        payload.cwd = Some(dir.display().to_string());
        if let Some(reason) = hook_refusal(session.fire_hook(payload).await) {
            services.print(&format!("Worktree removal was blocked: {reason}"));
            return Ok(());
        }
        let removed = manager.remove_worktree(&entry.path).await?;
        let mut said = format!("Removed `{}`", shown(&removed.path));
        match (
            &removed.branch,
            removed.branch_deleted,
            &removed.kept_because,
        ) {
            (Some(branch), true, _) => said.push_str(&format!(" and deleted branch `{branch}`")),
            (Some(branch), false, Some(why)) => {
                said.push_str(&format!("; branch `{branch}` is kept: {why}"));
            }
            (Some(branch), false, None) => said.push_str(&format!("; branch `{branch}` is kept")),
            (None, _, _) => {}
        }
        services.print(&said);
        Ok(())
    }

    fn manages(&self, path: &Path) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| path.starts_with(canonicalize(root)))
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
         another worktree has checked out. The conversation is not changed."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let name = args.trim();
        let dir = directory(&*session).await?;
        if name.is_empty() {
            return branch_status(services, &dir).await;
        }
        if running(&*session).await {
            services.print("A turn is running; switch branches after it ends");
            return Ok(());
        }
        let entries = blocking({
            let dir = dir.clone();
            move || git::list(&dir)
        })
        .await?;
        let root = Checkout::detect(&dir).map(|checkout| checkout.root);
        if let Ok(entries) = &entries
            && let Some(other) = entries.iter().find(|entry| {
                entry.branch.as_deref() == Some(name) && Some(&entry.path) != root.as_ref()
            })
        {
            let held = holders(&*services.manager(), &other.path).await?;
            let by = held
                .first()
                .map(|(id, pid)| format!(", where session `{id}` (process {pid}) is open"))
                .unwrap_or_default();
            services.print(&format!(
                "`{name}` is checked out in `{}`{by}, so this checkout cannot switch to it\n\nHint: a branch can be checked out in one worktree at a time",
                shown(&other.path)
            ));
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
                    |up| format!("tracking `{up}`"),
                );
                let what = if switched.unchanged {
                    "Already on"
                } else if switched.created {
                    "Switched to new branch"
                } else {
                    "Switched to"
                };
                services.print(&format!(
                    "{what} `{}` in `{}`, {tracking}",
                    switched.branch,
                    shown(&dir)
                ));
            }
            Err(refusal) => say(services, &refusal),
        }
        Ok(())
    }
}

/// `/worktree` with no argument: the checkout, its branch, and who else is in it.
async fn status(services: &dyn FrontendServices, session: &Arc<dyn SessionHandle>) -> Result<()> {
    let dir = directory(&**session).await?;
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
        services.print(&format!("`{}` is not in a git checkout", shown(&dir)));
        return Ok(());
    };
    let mut lines = vec![match (checkout.is_linked(), checkout.main()) {
        (false, _) => format!("Working in `{}`, the main checkout", shown(&checkout.root)),
        (true, Some(main)) => format!(
            "Working in `{}`, a worktree of `{}`",
            shown(&checkout.root),
            shown(&main)
        ),
        (true, None) => format!(
            "Working in `{}`, a worktree of a bare repository",
            shown(&checkout.root)
        ),
    }];
    lines.push(head_line(&checkout, upstream.as_deref()));
    let others: Vec<_> = holders(&*services.manager(), &checkout.root)
        .await?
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
                .map(|(id, pid)| format!("session `{id}` (process {pid})"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    services.print(&lines.join("\n\n"));
    Ok(())
}

/// `/branch` with no argument.
async fn branch_status(services: &dyn FrontendServices, dir: &Path) -> Result<()> {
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
    match found {
        None => services.print(&format!("`{}` is not in a git checkout", shown(dir))),
        Some((checkout, upstream)) => services.print(&format!(
            "{} in `{}`",
            head_line(&checkout, upstream.as_deref()),
            shown(&checkout.root)
        )),
    }
    Ok(())
}

fn head_line(checkout: &Checkout, upstream: Option<&str>) -> String {
    match &checkout.head {
        Some(Head::Branch(branch)) => match upstream {
            Some(upstream) => format!("On branch `{branch}`, tracking `{upstream}`"),
            None => format!("On branch `{branch}`, with no upstream"),
        },
        Some(Head::Detached(commit)) => {
            format!(
                "HEAD is detached at `{}`",
                commit.get(..7).unwrap_or(commit)
            )
        }
        None => "HEAD is not on a branch".to_owned(),
    }
}

/// The sessions stored under `dir` or one of its subdirectories that a process
/// holds open now, as id and pid.
///
/// Listed with no limit and matched by prefix rather than exact equality:
/// `ListFilter::in_dir` would exclude a session started in a subdirectory of
/// `dir`, and the manager's own default page could leave a holder past its
/// edge out of a safety check this cannot afford to get wrong.
async fn holders(manager: &dyn SessionManager, dir: &Path) -> Result<Vec<(String, u32)>> {
    let canonical = canonicalize(dir);
    let listing = manager
        .list(ListFilter::all().with_limit(usize::MAX))
        .await?;
    let mut held = Vec::new();
    for meta in listing.entries {
        if !canonicalize(Path::new(&meta.cwd)).starts_with(&canonical) {
            continue;
        }
        if let Some(pid) = manager.holder(&meta.id).await? {
            held.push((meta.id.to_string(), pid));
        }
    }
    Ok(held)
}

/// `path`, resolved through symlinks when it can be, unresolved otherwise.
fn canonicalize(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A worktree's dirty-file and unmerged-commit counts, as table cells.
fn counts(
    path: &Path,
    branch: Option<&str>,
    main: Option<&Path>,
    is_main: bool,
) -> (String, String) {
    let dirty =
        git::dirty_files(path, true).map_or_else(|_| "?".to_owned(), |d| d.len().to_string());
    let unmerged = match (is_main, branch, main) {
        (false, Some(branch), Some(main)) => git::unmerged(main, branch)
            .map_or_else(|_| "?".to_owned(), |commits| commits.len().to_string()),
        _ => String::new(),
    };
    (dirty, unmerged)
}

/// The directory a session works in.
///
/// The session's own answer first: one that has not sent a turn has no
/// `session.created` to read it from. The process's directory is the last
/// resort, for a handle that cannot say at all.
async fn directory(session: &dyn SessionHandle) -> Result<PathBuf> {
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
    std::env::current_dir()
        .map_err(|error| Error::Invalid(format!("cannot tell which directory to look in: {error}")))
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
        Some(hint) => services.print(&format!("{problem}\n\nHint: {hint}")),
        None => services.print(&problem),
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// At most [`LISTED`] lines as a list, and how many more there are.
fn listed(lines: &[String]) -> String {
    let mut out: Vec<String> = lines
        .iter()
        .take(LISTED)
        .map(|line| format!("- `{}`", line.trim()))
        .collect();
    if lines.len() > LISTED {
        out.push(format!("- and {} more", lines.len() - LISTED));
    }
    out.join("\n")
}

/// A path as a person reads it: under the home directory, written from `~`.
fn shown(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::fs;
    use std::sync::Mutex;

    use servo_agent_sdk::{
        ChildSpec, CommandDoc, EndReason, EventStream, Listing, ModelInfo, Opened, ResumeOpts,
        SessionId, SessionMeta, SessionSnapshot, SessionStatus, Spawned, TurnId, TurnOutcome,
        WorktreeChoice, WorktreeRemoved,
    };

    use super::*;
    use crate::git::testing::{commit, repository, run};

    /// A session that answers for its id and directory, is busy when told to
    /// be, and answers hook firings with the outcome it was given.
    struct Session {
        id: SessionId,
        cwd: Option<PathBuf>,
        busy: bool,
        hook: HookOutcome,
        fired: Arc<Mutex<Vec<HookPayload>>>,
    }

    impl Session {
        fn at(id: &str, cwd: &Path) -> Arc<dyn SessionHandle> {
            Arc::new(Self {
                id: SessionId::new(id),
                cwd: Some(cwd.to_path_buf()),
                busy: false,
                hook: HookOutcome::Continue,
                fired: Arc::new(Mutex::new(Vec::new())),
            })
        }

        fn hooking(id: &str, cwd: &Path, outcome: HookOutcome) -> Arc<Self> {
            Arc::new(Self {
                id: SessionId::new(id),
                cwd: Some(cwd.to_path_buf()),
                busy: false,
                hook: outcome,
                fired: Arc::new(Mutex::new(Vec::new())),
            })
        }

        fn fired(&self) -> Vec<HookPayload> {
            self.fired.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl SessionHandle for Session {
        fn id(&self) -> SessionId {
            self.id.clone()
        }
        fn depth(&self) -> u8 {
            0
        }
        fn cwd(&self) -> Option<PathBuf> {
            self.cwd.clone()
        }
        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Invalid("not here".to_owned()))
        }
        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Invalid("not here".to_owned()))
        }
        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Invalid("not here".to_owned()))
        }
        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Invalid("not here".to_owned()))
        }
        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }
        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }
        async fn wait_idle(&self) -> Result<TurnOutcome> {
            if self.busy {
                std::future::pending::<()>().await;
            }
            Err(Error::Invalid("no turn".to_owned()))
        }
        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Invalid("not here".to_owned()))
        }
        async fn fire_hook(&self, payload: HookPayload) -> HookOutcome {
            self.fired.lock().unwrap().push(payload);
            self.hook.clone()
        }
    }

    /// A manager over real git: it creates and removes worktrees under `root`,
    /// lists the sessions it was told about, and names the holders it was given.
    struct Manager {
        root: PathBuf,
        created: Mutex<Vec<CreateOpts>>,
        sessions: Vec<(String, PathBuf)>,
        held: HashMap<String, u32>,
        removed: Mutex<Vec<PathBuf>>,
    }

    impl Manager {
        fn new(root: &Path) -> Self {
            Self {
                root: root.to_path_buf(),
                created: Mutex::new(Vec::new()),
                sessions: Vec::new(),
                held: HashMap::new(),
                removed: Mutex::new(Vec::new()),
            }
        }

        fn holding(mut self, id: &str, cwd: &Path, pid: u32) -> Self {
            self.sessions.push((id.to_owned(), cwd.to_path_buf()));
            self.held.insert(id.to_owned(), pid);
            self
        }
    }

    fn meta(id: &str, cwd: &Path) -> SessionMeta {
        SessionMeta {
            id: SessionId::new(id),
            cwd: cwd.display().to_string(),
            title: None,
            created_at: String::new(),
            updated_at: String::new(),
            model: String::new(),
            provider: String::new(),
            api: String::new(),
            parent_id: None,
            depth: 0,
            forked_from: None,
            status: SessionStatus::Idle,
            servo_version: String::new(),
        }
    }

    #[async_trait]
    impl SessionManager for Manager {
        async fn create(&self, opts: CreateOpts) -> Result<Opened> {
            self.created.lock().unwrap().push(opts.clone());
            let cwd = opts.cwd.clone().expect("a directory");
            let cwd = match &opts.worktree {
                WorktreeChoice::New(name) => {
                    git::add(&cwd, &self.root, name.as_deref(), "agents")
                        .map_err(|refusal| Error::Invalid(refusal.problem))?
                        .path
                }
                _ => cwd,
            };
            Ok(Opened {
                session: Session::at("new", &cwd),
                warnings: vec!["heads up".to_owned()],
            })
        }
        async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
            Err(Error::Invalid("not here".to_owned()))
        }
        async fn list(&self, filter: ListFilter) -> Result<Listing> {
            Ok(Listing {
                entries: self
                    .sessions
                    .iter()
                    .filter(|(_, cwd)| filter.cwd.as_deref().is_none_or(|dir| *cwd == dir))
                    .map(|(id, cwd)| meta(id, cwd))
                    .collect(),
                warnings: Vec::new(),
            })
        }
        fn models(&self) -> Vec<String> {
            Vec::new()
        }
        async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            Ok(())
        }
        async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
            Ok(self.held.get(id.as_str()).copied())
        }
        async fn remove_worktree(&self, path: &Path) -> Result<WorktreeRemoved> {
            self.removed.lock().unwrap().push(path.to_path_buf());
            let checkout = Checkout::detect(path).expect("a worktree");
            let main = checkout.main().expect("a main checkout");
            let branch = checkout.branch().map(str::to_owned);
            git::remove(&main, path).map_err(|refusal| Error::Invalid(refusal.problem))?;
            let kept_because = match &branch {
                Some(branch) => git::delete_branch(&main, branch)
                    .map_err(|refusal| Error::Invalid(refusal.problem))?,
                None => None,
            };
            Ok(WorktreeRemoved {
                path: path.to_path_buf(),
                branch_deleted: branch.is_some() && kept_because.is_none(),
                branch,
                kept_because,
            })
        }
    }

    /// A surface that keeps what it was told, answers asks from a script, and
    /// picks the row it was told to.
    struct Said {
        manager: Arc<Manager>,
        printed: Mutex<Vec<String>>,
        answers: Mutex<VecDeque<String>>,
        asked: Mutex<Vec<String>>,
        pick: Option<usize>,
        switched: Mutex<Vec<SessionId>>,
    }

    impl Said {
        fn new(manager: Manager) -> Self {
            Self {
                manager: Arc::new(manager),
                printed: Mutex::new(Vec::new()),
                answers: Mutex::new(VecDeque::new()),
                asked: Mutex::new(Vec::new()),
                pick: None,
                switched: Mutex::new(Vec::new()),
            }
        }

        fn answering(self, answer: &str) -> Self {
            self.answers.lock().unwrap().push_back(answer.to_owned());
            self
        }

        fn text(&self) -> String {
            self.printed.lock().unwrap().join("\n---\n")
        }
    }

    #[async_trait]
    impl FrontendServices for Said {
        fn print(&self, markdown: &str) {
            self.printed.lock().unwrap().push(markdown.to_owned());
        }
        async fn ask(&self, question: &str) -> Result<String> {
            self.asked.lock().unwrap().push(question.to_owned());
            Ok(self.answers.lock().unwrap().pop_front().unwrap_or_default())
        }
        async fn pick(&self, _title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(self.pick.filter(|index| *index < items.len()))
        }
        fn manager(&self) -> Arc<dyn SessionManager> {
            Arc::clone(&self.manager) as Arc<dyn SessionManager>
        }
        async fn switch_to(&self, session: Arc<dyn SessionHandle>) -> Result<()> {
            self.switched.lock().unwrap().push(session.id());
            Ok(())
        }
        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }
        fn quit(&self) {}
    }

    /// A repository `proj` with one commit, and where worktrees go.
    fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        repository(&repo, false);
        (temp, repo, base.join("trees"))
    }

    fn worktree(root: &Path) -> WorktreeCommand {
        WorktreeCommand {
            root: Some(root.to_path_buf()),
        }
    }

    #[tokio::test]
    async fn worktree_alone_reports_a_main_checkout_with_nobody_else_in_it() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root).holding("me", &repo, 1));
        worktree(&root)
            .run("", &said, Session::at("me", &repo))
            .await
            .unwrap();
        let text = said.text();
        assert!(text.contains("the main checkout"), "{text}");
        assert!(
            text.contains("On branch `main`, with no upstream"),
            "{text}"
        );
        assert!(text.contains("No other session is open"), "{text}");
    }

    #[tokio::test]
    async fn worktree_alone_names_the_main_checkout_of_a_worktree_and_who_else_is_in_it() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root).holding("me", &created.path, 1).holding(
            "other",
            &created.path,
            4242,
        ));
        worktree(&root)
            .run("", &said, Session::at("me", &created.path))
            .await
            .unwrap();
        let text = said.text();
        assert!(
            text.contains(&format!("a worktree of `{}`", repo.display())),
            "{text}"
        );
        assert!(text.contains("On branch `servo/fix`"), "{text}");
        assert!(text.contains("session `other` (process 4242)"), "{text}");
        assert!(!text.contains("session `me`"), "{text}");
    }

    #[tokio::test]
    async fn worktree_alone_outside_a_repository_says_so() {
        let temp = tempfile::tempdir().unwrap();
        let said = Said::new(Manager::new(temp.path()));
        worktree(temp.path())
            .run("", &said, Session::at("me", temp.path()))
            .await
            .unwrap();
        assert!(
            said.text().contains("is not in a git checkout"),
            "{}",
            said.text()
        );
    }

    #[tokio::test]
    async fn worktree_new_opens_a_session_in_a_named_worktree_and_switches_to_it() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("new fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        let created = said.manager.created.lock().unwrap().clone();
        assert_eq!(
            created,
            vec![
                CreateOpts::none()
                    .with_cwd(&repo)
                    .with_worktree(Some("fix".to_owned()))
            ]
        );
        let text = said.text();
        assert!(text.contains("Warning: heads up"), "{text}");
        assert!(text.contains("proj/fix` on `servo/fix`"), "{text}");
        assert_eq!(*said.switched.lock().unwrap(), vec![SessionId::new("new")]);
    }

    #[tokio::test]
    async fn worktree_new_refuses_a_bad_name_before_building_anything() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("new Bad/Name", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(said.manager.created.lock().unwrap().is_empty());
        assert!(
            said.text().contains("is not a worktree name"),
            "{}",
            said.text()
        );
        assert!(said.text().contains("Hint:"), "{}", said.text());
    }

    #[tokio::test]
    async fn worktree_new_without_a_name_draws_one() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("new", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert_eq!(
            said.manager.created.lock().unwrap()[0].worktree,
            WorktreeChoice::New(None)
        );
        assert!(said.text().contains("on `servo/"), "{}", said.text());
    }

    #[tokio::test]
    async fn worktree_new_blocked_by_a_hook_creates_nothing_and_prints_the_reason() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking(
            "me",
            &repo,
            HookOutcome::Block {
                reason: "no worktrees today".to_owned(),
            },
        );
        worktree(&root)
            .run("new fix", &said, session.clone())
            .await
            .unwrap();
        assert!(said.manager.created.lock().unwrap().is_empty());
        assert!(said.switched.lock().unwrap().is_empty());
        assert!(
            said.text().contains("no worktrees today"),
            "{}",
            said.text()
        );
        let fired = session.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].point, HookPoint::WorktreeCreate);
        assert_eq!(fired[0].source.as_deref(), Some("manual"));
        assert_eq!(fired[0].name.as_deref(), Some("fix"));
        assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
        assert_eq!(fired[0].root, Some(root.display().to_string()));
        assert_eq!(fired[0].branch.as_deref(), Some("servo/fix"));
    }

    #[tokio::test]
    async fn worktree_new_fires_the_create_hook_before_creating_and_continues_when_allowed() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("new fix", &said, session.clone())
            .await
            .unwrap();
        let fired = session.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].point, HookPoint::WorktreeCreate);
        assert_eq!(fired[0].source.as_deref(), Some("manual"));
        assert_eq!(fired[0].name.as_deref(), Some("fix"));
        assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
        assert_eq!(fired[0].root, Some(root.display().to_string()));
        assert_eq!(fired[0].branch.as_deref(), Some("servo/fix"));
        assert_eq!(
            said.manager.created.lock().unwrap().clone(),
            vec![
                CreateOpts::none()
                    .with_cwd(&repo)
                    .with_worktree(Some("fix".to_owned()))
            ]
        );
        assert_eq!(*said.switched.lock().unwrap(), vec![SessionId::new("new")]);
    }

    #[tokio::test]
    async fn worktree_new_without_a_name_sends_no_name_or_branch_and_blocks_on_a_deny() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking(
            "me",
            &repo,
            HookOutcome::Deny {
                reason: "not this either".to_owned(),
            },
        );
        worktree(&root)
            .run("new", &said, session.clone())
            .await
            .unwrap();
        assert!(said.manager.created.lock().unwrap().is_empty());
        assert!(said.text().contains("not this either"), "{}", said.text());
        let fired = session.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].name, None);
        assert_eq!(fired[0].branch, None);
        assert_eq!(fired[0].source.as_deref(), Some("manual"));
    }

    #[tokio::test]
    async fn worktree_new_refuses_a_bad_name_before_firing_a_hook() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("new Bad/Name", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty());
    }

    #[tokio::test]
    async fn worktree_ls_lists_every_checkout_with_its_holder_and_counts() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        commit(&created.path, "a.txt", "a\n", "ahead");
        fs::write(created.path.join("scratch"), "x").unwrap();
        let said = Said::new(Manager::new(&root).holding("held", &created.path, 77));
        worktree(&root)
            .run("list", &said, Session::at("me", &repo))
            .await
            .unwrap();
        let text = said.text();
        let rows: Vec<&str> = text.lines().collect();
        assert_eq!(rows.len(), 4, "{text}");
        assert!(
            rows[2].contains("(main)") && rows[2].contains("| no |"),
            "{text}"
        );
        assert!(rows[3].contains("`servo/fix`"), "{text}");
        assert!(rows[3].contains("| yes |"), "{text}");
        assert!(rows[3].contains("`held` (process 77)"), "{text}");
        assert!(rows[3].ends_with("| 1 | 1 |"), "{text}");
    }

    #[tokio::test]
    async fn worktree_ls_outside_a_repository_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let said = Said::new(Manager::new(temp.path()));
        worktree(temp.path())
            .run("ls", &said, Session::at("me", temp.path()))
            .await
            .unwrap();
        assert!(said.text().contains("failed"), "{}", said.text());
    }

    #[tokio::test]
    async fn worktree_remove_takes_a_clean_worktree_and_its_merged_branch_once_confirmed() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root)).answering("yes");
        worktree(&root)
            .run("rm fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert_eq!(
            *said.manager.removed.lock().unwrap(),
            vec![created.path.clone()]
        );
        assert!(!created.path.exists());
        let text = said.text();
        assert!(text.contains("and deleted branch `servo/fix`"), "{text}");
        assert!(said.asked.lock().unwrap()[0].contains("Type `yes`"));
    }

    #[tokio::test]
    async fn worktree_remove_names_unmerged_commits_and_keeps_their_branch() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        commit(&created.path, "a.txt", "a\n", "the only change");
        let said = Said::new(Manager::new(&root)).answering("y");
        worktree(&root)
            .run("remove fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        let asked = said.asked.lock().unwrap()[0].clone();
        assert!(
            asked.contains("has 1 commits nothing else reaches"),
            "{asked}"
        );
        assert!(asked.contains("the only change"), "{asked}");
        assert!(
            said.text().contains("branch `servo/fix` is kept"),
            "{}",
            said.text()
        );
        run(&repo, &["rev-parse", "--verify", "servo/fix"]);
    }

    #[tokio::test]
    async fn worktree_remove_blocked_by_a_hook_keeps_the_worktree_and_branch_and_prints_the_reason()
    {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root)).answering("yes");
        let session = Session::hooking(
            "me",
            &repo,
            HookOutcome::Block {
                reason: "still need that tree".to_owned(),
            },
        );
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(said.asked.lock().unwrap().len() == 1, "confirmed first");
        assert!(said.manager.removed.lock().unwrap().is_empty());
        assert!(created.path.exists());
        run(&repo, &["rev-parse", "--verify", "servo/fix"]);
        assert!(
            said.text().contains("still need that tree"),
            "{}",
            said.text()
        );
        let fired = session.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
        assert_eq!(fired[0].path, Some(created.path.display().to_string()));
        assert_eq!(fired[0].root, Some(root.display().to_string()));
        assert_eq!(fired[0].branch.as_deref(), Some("servo/fix"));
        assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
    }

    #[tokio::test]
    async fn worktree_remove_fires_the_remove_hook_after_confirmation_and_removes_when_allowed() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root)).answering("yes");
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(said.asked.lock().unwrap().len() == 1, "confirmed first");
        let fired = session.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
        assert_eq!(fired[0].path, Some(created.path.display().to_string()));
        assert_eq!(fired[0].root, Some(root.display().to_string()));
        assert_eq!(fired[0].branch.as_deref(), Some("servo/fix"));
        assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
        assert_eq!(
            *said.manager.removed.lock().unwrap(),
            vec![created.path.clone()]
        );
        assert!(!created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_sends_no_branch_for_a_detached_worktree() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        run(&created.path, &["switch", "--quiet", "--detach"]);
        let said = Said::new(Manager::new(&root)).answering("yes");
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        let fired = session.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
        assert_eq!(fired[0].branch, None);
        assert!(!created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_safety_refusals_and_declines_never_fire_a_hook() {
        {
            let (_temp, repo, root) = tree();
            let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
            fs::write(created.path.join("scratch"), "x").unwrap();
            let said = Said::new(Manager::new(&root));
            let session = Session::hooking("me", &repo, HookOutcome::Continue);
            worktree(&root)
                .run("rm fix", &said, session.clone())
                .await
                .unwrap();
            assert!(session.fired().is_empty(), "dirty");
            assert!(said.asked.lock().unwrap().is_empty());
        }
        {
            let (_temp, repo, root) = tree();
            let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
            let said = Said::new(Manager::new(&root).holding("other", &created.path, 9));
            let session = Session::hooking("me", &repo, HookOutcome::Continue);
            worktree(&root)
                .run("rm fix", &said, session.clone())
                .await
                .unwrap();
            assert!(session.fired().is_empty(), "held");
            assert!(created.path.exists());
        }
        {
            let (_temp, repo, root) = tree();
            let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
            let said = Said::new(Manager::new(&root));
            let session = Session::hooking("me", &created.path, HookOutcome::Continue);
            worktree(&root)
                .run("rm fix", &said, session.clone())
                .await
                .unwrap();
            assert!(session.fired().is_empty(), "current directory");
            assert!(created.path.exists());
        }
        {
            let (_temp, repo, root) = tree();
            let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
            run(&created.path, &["switch", "--quiet", "--detach"]);
            commit(&created.path, "a.txt", "a\n", "lost without a branch");
            let said = Said::new(Manager::new(&root));
            let session = Session::hooking("me", &repo, HookOutcome::Continue);
            worktree(&root)
                .run("rm fix", &said, session.clone())
                .await
                .unwrap();
            assert!(session.fired().is_empty(), "unreachable commits");
            assert!(said.asked.lock().unwrap().is_empty());
        }
        {
            let (_temp, repo, root) = tree();
            let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
            let said = Said::new(Manager::new(&root)).answering("no");
            let session = Session::hooking("me", &repo, HookOutcome::Continue);
            worktree(&root)
                .run("rm fix", &said, session.clone())
                .await
                .unwrap();
            assert!(session.fired().is_empty(), "declined");
            assert!(created.path.exists());
            assert_eq!(said.asked.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn worktree_remove_matches_a_drawn_name_by_its_prefixed_relative_path() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, None, "agents").unwrap();
        let leaf = created
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let said = Said::new(Manager::new(&root)).answering("yes");
        worktree(&root)
            .run(
                &format!("rm agents/{leaf}"),
                &said,
                Session::at("me", &repo),
            )
            .await
            .unwrap();
        assert_eq!(
            *said.manager.removed.lock().unwrap(),
            vec![created.path.clone()]
        );
        assert!(!created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_refuses_a_detached_worktree_with_commits_nothing_else_reaches() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        run(&created.path, &["switch", "--quiet", "--detach"]);
        commit(&created.path, "a.txt", "a\n", "lost without a branch");
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("rm fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(said.asked.lock().unwrap().is_empty(), "refused, not asked");
        let text = said.text();
        assert!(text.contains("nothing else reaches"), "{text}");
        assert!(text.contains("lost without a branch"), "{text}");
        assert!(created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_does_nothing_without_a_yes() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root)).answering("no");
        worktree(&root)
            .run("delete fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(created.path.exists());
        assert!(said.manager.removed.lock().unwrap().is_empty());
        assert!(said.text().contains("Nothing was removed"));
    }

    #[tokio::test]
    async fn worktree_remove_refuses_a_dirty_worktree_without_asking() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        fs::write(created.path.join("scratch"), "x").unwrap();
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("rm fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(said.asked.lock().unwrap().is_empty());
        let text = said.text();
        assert!(text.contains("not committed"), "{text}");
        assert!(text.contains("`?? scratch`"), "{text}");
        assert!(created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_refuses_a_worktree_held_by_a_session_in_a_subdirectory_of_it() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        fs::create_dir_all(created.path.join("src")).unwrap();
        let said = Said::new(Manager::new(&root).holding("other", &created.path.join("src"), 9));
        worktree(&root)
            .run("rm fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text().contains("Session `other` (process 9) is open"),
            "{}",
            said.text()
        );
        assert!(created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_refuses_a_held_worktree_and_this_sessions_own() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root).holding("other", &created.path, 9));
        worktree(&root)
            .run("rm fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text().contains("Session `other` (process 9) is open"),
            "{}",
            said.text()
        );

        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("rm fix", &said, Session::at("me", &created.path))
            .await
            .unwrap();
        assert!(
            said.text().contains("This session works in"),
            "{}",
            said.text()
        );
        assert!(said.text().contains("/new"), "{}", said.text());
        assert!(created.path.exists());
    }

    #[tokio::test]
    async fn worktree_remove_never_offers_a_worktree_servo_did_not_create() {
        let (_temp, repo, root) = tree();
        let elsewhere = repo.parent().unwrap().join("mine");
        run(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "mine",
                &elsewhere.to_string_lossy(),
            ],
        );
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("rm mine", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text().contains("No worktree named `mine`"),
            "{}",
            said.text()
        );
        assert!(elsewhere.exists());

        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("rm", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(said.text().contains("free to remove"), "{}", said.text());
    }

    #[tokio::test]
    async fn worktree_remove_without_a_name_offers_a_pick_and_a_cancel_removes_nothing() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("rm", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(created.path.exists());
        assert!(said.asked.lock().unwrap().is_empty());

        let mut said = Said::new(Manager::new(&root)).answering("yes");
        said.pick = Some(0);
        worktree(&root)
            .run("rm", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(!created.path.exists());
    }

    #[tokio::test]
    async fn worktree_with_an_unknown_verb_names_its_usage() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        worktree(&root)
            .run("prune", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text().contains("[new [name] | ls | rm [name]]"),
            "{}",
            said.text()
        );
    }

    #[tokio::test]
    async fn branch_alone_names_the_branch_checkout_and_upstream() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        BranchCommand
            .run("", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text()
                .contains("On branch `main`, with no upstream in"),
            "{}",
            said.text()
        );

        let temp = tempfile::tempdir().unwrap();
        let said = Said::new(Manager::new(&root));
        BranchCommand
            .run("", &said, Session::at("me", temp.path()))
            .await
            .unwrap();
        assert!(said.text().contains("is not in a git checkout"));
    }

    #[tokio::test]
    async fn branch_switches_or_creates_in_place() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        BranchCommand
            .run("feature", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text().contains("Switched to new branch `feature`"),
            "{}",
            said.text()
        );
        assert_eq!(git::branch_at(&repo).as_deref(), Some("feature"));

        let said = Said::new(Manager::new(&root));
        BranchCommand
            .run("main", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(
            said.text().contains("Switched to `main`"),
            "{}",
            said.text()
        );
    }

    #[tokio::test]
    async fn branch_refuses_while_a_turn_runs() {
        let (_temp, repo, root) = tree();
        let said = Said::new(Manager::new(&root));
        let busy = Arc::new(Session {
            id: SessionId::new("me"),
            cwd: Some(repo.clone()),
            busy: true,
            hook: HookOutcome::Continue,
            fired: Arc::new(Mutex::new(Vec::new())),
        });
        BranchCommand.run("feature", &said, busy).await.unwrap();
        assert!(said.text().contains("A turn is running"), "{}", said.text());
        assert_eq!(git::branch_at(&repo).as_deref(), Some("main"));
    }

    #[tokio::test]
    async fn branch_refuses_a_branch_another_worktree_holds_naming_its_session() {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root).holding("main-session", &repo, 5));
        BranchCommand
            .run("main", &said, Session::at("me", &created.path))
            .await
            .unwrap();
        let text = said.text();
        assert!(text.contains("is checked out in"), "{text}");
        assert!(
            text.contains("session `main-session` (process 5)"),
            "{text}"
        );
        assert_eq!(git::branch_at(&created.path).as_deref(), Some("servo/fix"));
    }

    #[tokio::test]
    async fn branch_refuses_to_strand_uncommitted_work() {
        let (_temp, repo, root) = tree();
        fs::write(repo.join("README"), "edited\n").unwrap();
        let said = Said::new(Manager::new(&root));
        BranchCommand
            .run("other", &said, Session::at("me", &repo))
            .await
            .unwrap();
        let text = said.text();
        assert!(
            text.starts_with("Uncommitted changes would be stranded"),
            "{text}"
        );
        assert!(text.contains("Hint: commit or stash"), "{text}");
    }

    #[tokio::test]
    async fn a_session_that_cannot_name_its_directory_falls_back_to_the_process() {
        let session = Session {
            id: SessionId::new("me"),
            cwd: None,
            busy: false,
            hook: HookOutcome::Continue,
            fired: Arc::new(Mutex::new(Vec::new())),
        };
        assert_eq!(
            directory(&session).await.unwrap(),
            std::env::current_dir().unwrap()
        );
    }

    #[test]
    fn the_command_documents_each_form_as_a_subcommand() {
        let forms: Vec<String> = WorktreeCommand { root: None }
            .subcommands()
            .iter()
            .map(|doc| doc.spelled())
            .collect();
        assert_eq!(
            forms,
            ["/new [name]", "/ls", "/rm [name]"],
            "the forms it takes are documented"
        );
    }

    #[test]
    fn long_lists_say_how_many_more_and_paths_under_home_fold() {
        let lines: Vec<String> = (0..25).map(|n| format!("line {n}")).collect();
        let text = listed(&lines);
        assert_eq!(text.lines().count(), 21);
        assert!(text.ends_with("- and 5 more"));
        assert_eq!(capitalised("git said"), "Git said");
        assert_eq!(capitalised(""), "");
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            assert_eq!(shown(&home), "~");
            assert_eq!(shown(&home.join("a/b")), "~/a/b");
        }
        assert_eq!(shown(Path::new("/elsewhere")), "/elsewhere");
    }
}
