//! `/fork take`: look at what is new in a fork and bring it into the files of the session it
//! was forked from, or put back what was taken last.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ForkChanges, FrontendServices, ListFilter, NoticeKind, OpenPage, PageAnswer, PageChoice,
    PagePart, PageQuestion, Result, SessionHandle, SessionMeta, Sessions, Taken,
};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::files::{became, counted};

mod page;

use page::{Forks, SEE, TAKE, one};

/// What `/fork take` says to a line it cannot read.
pub(super) const USAGE: &str = "/fork take takes the id of a fork, or nothing for the forks of \
                                this session, and --undo to put back what was taken last";

/// What a `/fork take` line asks for.
#[derive(Default)]
pub(super) struct Asked {
    session: Option<String>,
    undo: bool,
}

impl Asked {
    /// Read the words behind `take`, or `None` for a line that is not one of it.
    pub(super) fn read<'a>(words: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut asked = Self::default();
        for word in words {
            match word {
                "--undo" if !asked.undo => asked.undo = true,
                id if !id.starts_with('-') && asked.session.is_none() => {
                    asked.session = Some(id.to_owned());
                }
                _ => return None,
            }
        }
        Some(asked)
    }
}

/// Whether `meta` is a fork that has files of its own.
fn has_files(meta: &SessionMeta) -> bool {
    let from = meta.forked_from.as_ref();
    let place = from.and_then(|from| from.workspace.as_ref());
    place.is_some_and(|place| place.worktree.is_some())
}

/// What a person knows `meta` by.
fn called(meta: &SessionMeta) -> String {
    let title = meta.title.clone();
    title.unwrap_or_else(|| format!("Session {}", meta.id))
}

pub(super) async fn run(
    asked: Asked,
    services: &dyn FrontendServices,
    session: &dyn SessionHandle,
) -> Result<()> {
    let manager = services.sessions();
    let me = session.id();
    let all = ListFilter::all().with_limit(usize::MAX);
    let stored = manager.list(all).await?.entries;
    let named = match &asked.session {
        Some(name) => match find(&stored, name) {
            Ok(meta) => Some(meta),
            Err(why) => {
                services.notice(NoticeKind::Feedback, &why);
                return Ok(());
            }
        },
        // In a fork, its own changes are meant.
        None => stored.iter().find(|meta| meta.id == me && has_files(meta)),
    };
    if asked.undo {
        let back = manager.fork_untake(named.map_or(&me, |meta| &meta.id));
        let back = back.await?;
        services.done();
        services.notice(NoticeKind::Feedback, &put_back(&back));
        return Ok(());
    }
    let took = match named {
        Some(meta) => {
            let changes = manager.fork_changes(&meta.id).await?;
            if changes.files.is_empty() {
                services.notice(NoticeKind::Feedback, &nothing_new(&changes));
                return Ok(());
            }
            let title = format!("Take from \u{201c}{}\u{201d}", called(meta));
            let open = Open::on(title, changes, services, &manager);
            open.await?
        }
        None => {
            let forks = stored.into_iter().filter(|meta| {
                let from = meta.forked_from.as_ref();
                has_files(meta) && from.is_some_and(|from| from.session_id == me)
            });
            choose(Forks::new(forks.collect()), services, &manager).await?
        }
    };
    if let Some(took) = took {
        // It had a page up, so what it says is no sign by itself.
        services.done();
        services.notice(NoticeKind::Feedback, &took);
    }
    Ok(())
}

/// The session whose id is `name` or starts with it.
fn find<'a>(stored: &'a [SessionMeta], name: &str) -> std::result::Result<&'a SessionMeta, String> {
    if let Some(meta) = stored.iter().find(|meta| meta.id.as_str() == name) {
        return Ok(meta);
    }
    let mut fits = stored
        .iter()
        .filter(|meta| meta.id.as_str().starts_with(name));
    match (fits.next(), fits.next()) {
        (Some(meta), None) => Ok(meta),
        (Some(_), Some(_)) => Err(format!(
            "More than one session has an id that starts with {name}"
        )),
        (None, _) => Err(format!(
            "No session has the id {name}. /fork take lists the forks"
        )),
    }
}

/// Show the forks, and what is new in the one the person picks. Gives back what to say when
/// something was taken.
async fn choose(
    mut forks: Forks,
    services: &dyn FrontendServices,
    manager: &Arc<dyn Sessions>,
) -> Result<Option<String>> {
    let list = services.open_page(forks.page()).await?;
    // Each comparison takes git a while, so the list is up before the first is there. They
    // stop when the page is closed.
    let (tell, mut told) = mpsc::unbounded_channel();
    let mut comparing = JoinSet::new();
    let (ids, asks) = (forks.ids(), Arc::clone(manager));
    comparing.spawn(async move {
        for id in ids {
            let found = asks.fork_changes(&id).await;
            if tell.send((id, found)).is_err() {
                break;
            }
        }
    });
    loop {
        let act = tokio::select! {
            Some((id, found)) = told.recv() => {
                forks = forks.with(&id, found);
                list.show(forks.page());
                continue;
            }
            act = list.next() => act,
        };
        let Some(act) = act else {
            return Ok(None);
        };
        let fork = act.row().and_then(|id| forks.changes(id));
        let Some((name, changes)) = fork.filter(|_| act.action == SEE) else {
            continue;
        };
        // It may have worked on since the list was made.
        let id = changes.session.clone();
        let found = manager.fork_changes(&id).await;
        forks = forks.with(&id, found);
        list.show(forks.page());
        match forks.changes(id.as_str()) {
            Some((_, now)) if !now.files.is_empty() => {
                if let Some(took) = Open::on(name, now.clone(), services, manager).await? {
                    return Ok(Some(took));
                }
            }
            _ => list.say("It has no changes that you do not have"),
        }
    }
}

/// The page of one fork.
struct Open<'a> {
    page: Box<dyn OpenPage>,
    title: String,
    changes: ForkChanges,
    manager: &'a Arc<dyn Sessions>,
}

impl<'a> Open<'a> {
    /// Show `changes`, until the person closes the page or has taken them. Gives back what to
    /// say about what was taken.
    async fn on(
        title: String,
        changes: ForkChanges,
        services: &dyn FrontendServices,
        manager: &'a Arc<dyn Sessions>,
    ) -> Result<Option<String>> {
        let page = services.open_page(one(&title, &changes, manager)).await?;
        let mut open = Self {
            page,
            title,
            changes,
            manager,
        };
        while let Some(act) = open.page.next().await {
            if act.action != TAKE || !open.sure().await {
                continue;
            }
            let seen = &open.changes.seen;
            match open.manager.fork_take(&open.changes.session, seen).await {
                Ok(taken) => return Ok(Some(took(&taken, &open.changes))),
                Err(error) => open.again(error.message()).await,
            }
        }
        Ok(None)
    }

    /// Whether to go on, which is asked while something may still write files.
    async fn sure(&self) -> bool {
        let Some(busy) = &self.changes.busy else {
            return true;
        };
        let question = PageQuestion::new("Take the changes while the fork is working?")
            .with_text(vec![PagePart::note(busy.clone())])
            .with_choices(vec![PageChoice::new("Wait"), PageChoice::new("Take now")]);
        self.page.ask(question).await == Some(PageAnswer::Chosen(1))
    }

    /// Show what is new now, and say `why` nothing was taken.
    async fn again(&mut self, why: &str) {
        if let Ok(changes) = self.manager.fork_changes(&self.changes.session).await {
            self.changes = changes;
            self.page
                .show(one(&self.title, &self.changes, self.manager));
        }
        self.page.say(why);
    }
}

/// How many files are named one by one before the rest are counted.
const NAMED: usize = 10;

fn nothing_new(changes: &ForkChanges) -> String {
    let mut said = format!("{} has no changes that you do not have.", changes.branch);
    if let Some(left_out) = page::left_out(changes) {
        said.push_str(&format!("\n{left_out}"));
    }
    said
}

/// What is said once the changes are in.
fn took(taken: &Taken, seen: &ForkChanges) -> String {
    let mut lines = vec![format!(
        "Took {} from {}. {} uncommitted in {}.",
        counted(taken.files.len()),
        taken.branch,
        match taken.files.len() {
            1 => "It is",
            _ => "They are",
        },
        taken.to
    )];
    let files = seen.files.iter().take(NAMED);
    lines.extend(files.map(|file| format!("{}: {}", became(file.status).0, file.path)));
    if let Some(more) = seen.files.len().checked_sub(NAMED).filter(|more| *more > 0) {
        lines.push(format!("{more} more"));
    }
    lines.extend(taken.notes.iter().cloned());
    lines.push("/fork take --undo puts them back.".to_owned());
    lines.join("\n")
}

fn put_back(taken: &Taken) -> String {
    let mut lines = vec![format!(
        "Put back {} in {} that came from {}. /fork take can take them again.",
        counted(taken.files.len()),
        taken.to,
        taken.branch
    )];
    lines.extend(taken.notes.iter().cloned());
    lines.join("\n")
}

#[cfg(test)]
mod tests;
