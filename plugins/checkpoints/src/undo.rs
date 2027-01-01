//! `/undo`: look through the restore points, see what going back to one changes, and put
//! the workspace files back as they were before it.
//!
//! It restores files and nothing else. The conversation stays as it is, because
//! `/fork` already rewinds that; the model is told at its next message that the
//! files moved.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, NoticeKind, OpenPage, Page, PageAnswer, PageChoice,
    PageQuestion, Result, SessionHandle, SlashCommand,
};

use crate::git::Refusal;
use crate::hooks::{OUTSIDE_LABEL, checkout_root, ended};
use crate::settings::ID;
use crate::shadow::{Kind, Row, Shadow, Undone, history_was_removed, unix_now};
use crate::summary::{self, Notes};

mod page;

use page::{Points, Restored};

/// The `/undo` command. It holds nothing from registration: what the session's
/// checkpoints are kept by is read from the shadow repository the hooks recorded
/// it in.
pub(crate) struct Undo;

/// Whether the session is in the middle of a turn: its idle wait is still pending.
async fn running(session: &dyn SessionHandle) -> bool {
    tokio::time::timeout(Duration::ZERO, session.wait_idle())
        .await
        .is_err()
}

/// Run blocking git work off the surface's thread.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Other(format!("the undo's git work stopped: {error}")))
}

/// How long ago a row was recorded, in the largest unit that is at least one.
fn age(now: i64, at: i64) -> String {
    let seconds = (now - at).max(0);
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86_400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

fn say(refusal: &Refusal) -> String {
    refusal.to_string()
}

const RUNNING: &str = "This session is running a turn; interrupt it with Esc, then /undo";

/// The restore points and the files as they are now. `None` when nothing changed yet.
async fn points(shadow: &Arc<Shadow>, removed: bool) -> Result<Result<Option<Points>, Refusal>> {
    let shadow = shadow.clone();
    blocking(move || {
        let mut rows = shadow.rows()?;
        if rows.is_empty() {
            // A call that was interrupted is never followed by the hook that
            // records it, so with no row yet, what it changed is only a
            // difference from the baseline. Recording it makes it a row to pick.
            shadow.snapshot(Kind::Outside, OUTSIDE_LABEL, None, None)?;
            rows = shadow.rows()?;
        }
        if rows.is_empty() {
            return Ok(None);
        }
        let now = shadow.now()?;
        Ok(Some(Points::new(shadow, now, rows, removed, unix_now())))
    })
    .await
}

/// Show a page that nothing is done on.
async fn look(services: &dyn FrontendServices, page: Page) -> Result<()> {
    let page = services.open_page(page).await?;
    while page.next().await.is_some() {}
    Ok(())
}

/// What came of asking whether to restore.
enum Asked {
    Restore,
    Keep,
    /// What the page says is not so any more, and these are the points now.
    Moved(Points),
}

/// The kind of the `plugin.event` that says which files an undo changed.
const UNDONE: &str = "undone";
/// So many file names go into it.
const FILES: usize = 200;

/// `/undo` with its page up.
struct Open<'a> {
    services: &'a dyn FrontendServices,
    session: &'a dyn SessionHandle,
    dir: &'a Path,
    shadow: &'a Arc<Shadow>,
    removed: bool,
}

impl Open<'_> {
    /// The point the person has the files go back to, or `None` once they have closed the
    /// page.
    async fn choose(&self, mut points: Points) -> Result<Option<Row>> {
        let list = self.services.open_page(points.page()).await?;
        if self.removed {
            list.say("Older points were removed to free disk space");
        }
        while let Some(act) = list.next().await {
            let Some(point) = act.row().and_then(|id| points.named(id)) else {
                continue;
            };
            let asked = match act.action.as_str() {
                page::SEE => self.see(&points, point, &*list).await?,
                page::RESTORE => self.asks(&points, point, &*list).await?,
                _ => Asked::Keep,
            };
            match asked {
                Asked::Restore => return Ok(Some(points.point(point).clone())),
                Asked::Keep => {}
                Asked::Moved(now) => {
                    points = now;
                    list.show(points.page());
                    list.say("Your files changed in the meantime. Nothing was restored");
                }
            }
        }
        Ok(None)
    }

    /// Show the files that going back to `point` changes, on top of `list`.
    async fn see(&self, points: &Points, point: usize, list: &dyn OpenPage) -> Result<Asked> {
        let files = {
            let points = points.clone();
            blocking(move || points.files(point)).await?
        };
        let files = match files {
            Ok(files) if !files.is_empty() => files,
            Ok(_) => {
                list.say("The files are already as they were before this change");
                return Ok(Asked::Keep);
            }
            Err(why) => {
                list.say(&why);
                return Ok(Asked::Keep);
            }
        };
        let page = Restored::page(points, point, files);
        let page = self.services.open_page(page).await?;
        while let Some(act) = page.next().await {
            if act.action != page::RESTORE {
                continue;
            }
            match self.asks(points, point, &*page).await? {
                Asked::Keep => {}
                asked => return Ok(asked),
            }
        }
        Ok(Asked::Keep)
    }

    /// Ask on `page` whether to go back to `point`.
    async fn asks(&self, points: &Points, point: usize, page: &dyn OpenPage) -> Result<Asked> {
        let text = {
            let points = points.clone();
            blocking(move || points.asks(point)).await?
        };
        let text = match text {
            Ok(text) => text,
            Err(why) => {
                page.say(&why);
                return Ok(Asked::Keep);
            }
        };
        // The answer that keeps comes first, so that a hasty Enter restores nothing.
        let question = PageQuestion::new("Restore the files to before this change?")
            .with_text(text)
            .with_choices(vec![
                PageChoice::new("Keep"),
                // The Mac app asks in a dialog of its own, and gives this answer by its ID.
                PageChoice::new("Restore").with_id("restore".into()),
            ]);
        if page.ask(question).await != Some(PageAnswer::Chosen(1)) {
            return Ok(Asked::Keep);
        }
        // Asked again: a queued message may have started a turn while a person
        // was deciding.
        if running(self.session).await {
            page.say(RUNNING);
            return Ok(Asked::Keep);
        }
        // One that started and ended since then can have changed files too.
        ended(self.dir).await;
        let now = match self::points(self.shadow, self.removed).await? {
            Ok(Some(now)) => now,
            Ok(None) => return Ok(Asked::Keep),
            Err(refusal) => {
                page.say(&say(&refusal));
                return Ok(Asked::Keep);
            }
        };
        let points = points.clone();
        blocking(move || match points.agrees(&now, point) {
            true => Asked::Restore,
            false => Asked::Moved(now),
        })
        .await
    }
}

#[async_trait]
impl SlashCommand for Undo {
    fn name(&self) -> &str {
        "undo"
    }

    fn summary(&self) -> &str {
        "Put the workspace files back as they were before a change"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Finding changes to undo")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Restores the workspace files to an earlier point.\n\n\
         - One restore point per tool call that changed files, one for changes outside any call, and one per earlier undo\n\
         - `Enter` shows the files that going back to one changes, and their lines\n\
         - `r` puts the files back as they were just before it, once you confirm\n\
         - Your own changes since the last point are saved first, so `/undo` can bring them back\n\
         - Files git ignores are never touched\n\
         - The conversation is not rewound (`/fork` does that); the model hears of the change at its next message\n\
         - Refused while a turn is running, and outside a git checkout"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            services.notice(
                NoticeKind::Feedback,
                "/undo takes no arguments; it shows the changes to go back to",
            );
            return Ok(());
        }
        // Restoring files under a running turn would change them under the model's
        // feet and race the snapshot its next call takes.
        if running(&*session).await {
            services.notice(NoticeKind::Feedback, RUNNING);
            return Ok(());
        }
        // A fail-open checkpoint hook switched off on its own can leave the note
        // that tells the model what an undo moved or the recording of new restore
        // points unavailable. An undo now could change files the model is never
        // told about, so refuse it while any checkpoint hook is off.
        if !session.hooks_active(ID) {
            services.notice(
                NoticeKind::Feedback,
                "One or more checkpoint hooks are switched off for this session because a \
                 hook failed (the plugin's error says why). Nothing was changed: the model \
                 may not be told what an undo moved. /resume the session or start a new \
                 one to turn them back on",
            );
            return Ok(());
        }
        let Some(dir) = session.plugin_dir(ID) else {
            services.notice(
                NoticeKind::Feedback,
                "This session has no directory of its own, so it keeps no checkpoints",
            );
            return Ok(());
        };
        ended(&dir).await;
        let root = checkout_root(&session.cwd().unwrap_or_default());
        // Read from the filesystem rather than asked of git, as the plugin does
        // everywhere it looks at the checkout: a hostile repository's own
        // configuration is never run.
        if !root.join(".git").exists() {
            services.notice(
                NoticeKind::Feedback,
                &format!(
                    "Checkpoints are off: {} is not a git checkout",
                    root.display()
                ),
            );
            return Ok(());
        }
        // Nothing has been snapshotted until a call has run: do not create a
        // repository only to find it empty.
        let removed = history_was_removed(&dir);
        if !dir.join("repo").is_dir() {
            return look(services, page::nothing(removed)).await;
        }
        let opened = {
            let (dir, root) = (dir.clone(), root.clone());
            blocking(move || Shadow::open(&dir, &root, None)).await?
        };
        let shadow = match opened {
            Ok(Some(shadow)) => Arc::new(shadow),
            Ok(None) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!(
                        "Checkpoints are off: {} is not a git checkout",
                        root.display()
                    ),
                );
                return Ok(());
            }
            Err(refusal) => {
                services.notice(NoticeKind::Feedback, &say(&refusal));
                return Ok(());
            }
        };
        let points = match self::points(&shadow, removed).await? {
            Ok(Some(points)) => points,
            Ok(None) => return look(services, page::nothing(removed)).await,
            Err(refusal) => {
                services.notice(NoticeKind::Feedback, &say(&refusal));
                return Ok(());
            }
        };
        let open = Open {
            services,
            session: &*session,
            dir: &dir,
            shadow: &shadow,
            removed,
        };
        let Some(row) = open.choose(points).await? else {
            return Ok(());
        };

        let undone = {
            let (shadow, row) = (shadow.clone(), row.clone());
            blocking(move || shadow.undo(&row)).await?
        };
        let undone = match undone {
            Ok(undone) => undone,
            Err(refusal) => {
                services.notice(NoticeKind::Feedback, &say(&refusal));
                return Ok(());
            }
        };
        // It had a page up, so what it prints is no sign by itself.
        services.done();
        services.print(&summary::report(&row.label, &undone));
        if summary::changed_anything(&undone) {
            Notes::shared().leave(&dir, summary::note(&row.label, &undone));
            // For whoever learns from the session: which files the owner did not want so. The
            // undo is done, and its note does not wait for this.
            let data = serde_json::json!({
                "files": files_of(&undone),
                // Then the changes an earlier undo took back are here again.
                "of_undo": row.kind == Kind::Undo,
            });
            let _ = session.log_event(ID, UNDONE, data);
        }
        Ok(())
    }
}

/// The files that `undone` put back, removed ones included, and at most [`FILES`] of them.
fn files_of(undone: &Undone) -> Vec<&str> {
    let files = undone.changed_back.iter().chain(&undone.recreated);
    let files = files.chain(&undone.removed).map(String::as_str);
    files.take(FILES).collect()
}

#[cfg(test)]
mod tests;
