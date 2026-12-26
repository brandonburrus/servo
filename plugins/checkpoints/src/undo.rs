//! `/undo`: pick a restore point and put the workspace files back as they were
//! before it.
//!
//! It restores files and nothing else. The conversation stays as it is, because
//! `/fork` already rewinds that; the model is told at its next message that the
//! files moved.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use servo_agent_sdk::{
    Error, FrontendServices, NoticeKind, PickItem, Result, SessionHandle, SlashCommand,
};

use crate::git::Refusal;
use crate::hooks::{OUTSIDE_LABEL, checkout_root, ended};
use crate::settings::ID;
use crate::shadow::{Kind, Row, Shadow, history_was_removed};
use crate::summary::{self, Notes};

mod page;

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

/// The picker row for a restore point: what changed, how much, and what the
/// turn was asked.
fn item(row: &Row, now: i64) -> PickItem {
    let files = match row.files {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let detail = match &row.prompt {
        Some(prompt) => format!("{files} \u{b7} \"{prompt}\""),
        None => files,
    };
    PickItem::new(row.label.clone())
        .with_detail(detail)
        .with_trailing(age(now, row.at))
}

fn say(refusal: &Refusal) -> String {
    refusal.to_string()
}

#[async_trait]
impl SlashCommand for Undo {
    fn name(&self) -> &str {
        "undo"
    }

    fn summary(&self) -> &str {
        "Put the workspace files back as they were before a change"
    }

    fn details(&self) -> &str {
        "Restores the workspace files to an earlier point.\n\n\
         - One restore point per tool call that changed files, one for changes outside any call, and one per earlier undo\n\
         - Picking one puts the files back as they were just before it, and says what changed\n\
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
                "/undo takes no arguments; it lists the restore points to pick from",
            );
            return Ok(());
        }
        // Restoring files under a running turn would change them under the model's
        // feet and race the snapshot its next call takes.
        if running(&*session).await {
            services.notice(
                NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then /undo",
            );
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
        let nothing = match removed {
            true => {
                "Nothing to undo: this session's older restore points were removed to free \
                 disk space, and no tool call has changed a file since"
            }
            false => "Nothing to undo yet: no tool call has changed a file in this session",
        };
        if !dir.join("repo").is_dir() {
            services.notice(NoticeKind::Feedback, nothing);
            return Ok(());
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
        let rows = {
            let shadow = shadow.clone();
            blocking(move || -> Result<Vec<Row>, Refusal> {
                let rows = shadow.rows()?;
                if !rows.is_empty() {
                    return Ok(rows);
                }
                // A call that was interrupted is never followed by the hook that
                // records it, so with no row yet, what it changed is only a
                // difference from the baseline. Recording it makes it a row to pick.
                shadow.snapshot(Kind::Outside, OUTSIDE_LABEL, None, None)?;
                shadow.rows()
            })
            .await?
        };
        let rows = match rows {
            Ok(rows) if !rows.is_empty() => rows,
            Ok(_) => {
                services.notice(NoticeKind::Feedback, nothing);
                return Ok(());
            }
            Err(refusal) => {
                services.notice(NoticeKind::Feedback, &say(&refusal));
                return Ok(());
            }
        };

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            });
        let items = rows.iter().map(|row| item(row, now)).collect();
        let title = match removed {
            true => {
                "Restore the files to just before (older points were removed to free disk space):"
            }
            false => "Restore the files to just before:",
        };
        let Some(index) = services.pick(title, items).await? else {
            services.notice(NoticeKind::Feedback, "Nothing was changed");
            return Ok(());
        };
        let Some(row) = rows.get(index).cloned() else {
            services.notice(
                NoticeKind::Feedback,
                "That restore point is not in the list; nothing was changed",
            );
            return Ok(());
        };
        // The row that keeps comes first, so the Enter that picked the restore
        // point cannot also confirm it.
        let choices = vec![
            PickItem::new("Keep").with_detail("nothing is changed"),
            PickItem::new("Restore").with_detail(format!("to just before: {}", row.label)),
        ];
        let question = "Restore the files to before this change?";
        if services.pick(question, choices).await? != Some(1) {
            services.print("Nothing was changed");
            return Ok(());
        }
        // Asked again: a queued message may have started a turn while a person
        // was deciding.
        if running(&*session).await {
            services.print("This session is running a turn; interrupt it with Esc, then /undo");
            return Ok(());
        }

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
        // It asked which change to take back, so what it prints is no sign by itself.
        services.done();
        services.print(&summary::report(&row.label, &undone));
        if summary::changed_anything(&undone) {
            Notes::shared().leave(&dir, summary::note(&row.label, &undone));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
