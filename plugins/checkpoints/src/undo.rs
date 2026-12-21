//! `/undo`: pick a restore point and put the workspace files back as they were
//! before it.
//!
//! It restores files and nothing else. The conversation stays as it is, because
//! `/fork` already rewinds that; the model is told at its next message that the
//! files moved.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use servo_agent_sdk::{Error, FrontendServices, PickItem, Result, SessionHandle, SlashCommand};

use crate::git::Refusal;
use crate::hooks::{OUTSIDE_LABEL, checkout_root};
use crate::settings::ID;
use crate::shadow::{Kind, Row, Shadow};
use crate::summary::{self, Notes};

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
        "Lists the restore points of this session, newest first: one for each tool call \
         that changed files, one for changes made outside any call, and one for each \
         earlier undo. Picking one restores the files to how they were just before it \
         and says what was changed back, re-created, and removed; your own changes \
         since the last restore point are saved first, so `/undo` can bring them back. \
         Files git ignores are never touched. The conversation is not rewound (`/fork` \
         does that); the model is told at its next message that the files moved. \
         Refused while a turn is running, and outside a git checkout."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            services.print("`/undo` takes no arguments; it lists the restore points to pick from");
            return Ok(());
        }
        // Restoring files under a running turn would change them under the model's
        // feet and race the snapshot its next call takes.
        if running(&*session).await {
            services.print("This session is running a turn; interrupt it with Esc, then `/undo`");
            return Ok(());
        }
        // A fail-open checkpoint hook switched off on its own can leave the note
        // that tells the model what an undo moved or the recording of new restore
        // points unavailable. An undo now could change files the model is never
        // told about, so refuse it while any checkpoint hook is off.
        if !session.hooks_active(ID) {
            services.print(
                "One or more checkpoint hooks are switched off for this session because a \
                 hook failed (the plugin's error says why). Nothing was changed: the model \
                 may not be told what an undo moved. `/resume` the session or start a new \
                 one to turn them back on",
            );
            return Ok(());
        }
        let Some(dir) = session.plugin_dir(ID) else {
            services.print("This session has no directory of its own, so it keeps no checkpoints");
            return Ok(());
        };
        let root = checkout_root(&session.cwd().unwrap_or_default());
        // Read from the filesystem rather than asked of git, as the plugin does
        // everywhere it looks at the checkout: a hostile repository's own
        // configuration is never run.
        if !root.join(".git").exists() {
            services.print(&format!(
                "Checkpoints are off: `{}` is not a git checkout",
                root.display()
            ));
            return Ok(());
        }
        // Nothing has been snapshotted until a call has run: do not create a
        // repository only to find it empty.
        let nothing = "Nothing to undo yet: no tool call has changed a file in this session";
        if !dir.join("repo").is_dir() {
            services.print(nothing);
            return Ok(());
        }
        let opened = {
            let (dir, root) = (dir.clone(), root.clone());
            blocking(move || Shadow::open(&dir, &root, None)).await?
        };
        let shadow = match opened {
            Ok(Some(shadow)) => Arc::new(shadow),
            Ok(None) => {
                services.print(&format!(
                    "Checkpoints are off: `{}` is not a git checkout",
                    root.display()
                ));
                return Ok(());
            }
            Err(refusal) => {
                services.print(&say(&refusal));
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
                services.print(nothing);
                return Ok(());
            }
            Err(refusal) => {
                services.print(&say(&refusal));
                return Ok(());
            }
        };

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            });
        let items = rows.iter().map(|row| item(row, now)).collect();
        let title = "Restore the files to just before:";
        let Some(index) = services.pick(title, items).await? else {
            services.print("Nothing was changed");
            return Ok(());
        };
        let Some(row) = rows.get(index).cloned() else {
            services.print("That restore point is not in the list; nothing was changed");
            return Ok(());
        };

        let undone = {
            let (shadow, row) = (shadow.clone(), row.clone());
            blocking(move || shadow.undo(&row)).await?
        };
        let undone = match undone {
            Ok(undone) => undone,
            Err(refusal) => {
                services.print(&say(&refusal));
                return Ok(());
            }
        };
        services.print(&summary::report(&row.label, &undone));
        if summary::changed_anything(&undone) {
            Notes::shared().leave(&dir, summary::note(&row.label, &undone));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::testing::{Project, Shape, Surface};

    async fn run(project: &Project, surface: &Surface, args: &str) {
        let handle: Arc<dyn SessionHandle> = project.handle.clone();
        Undo.run(args, surface, handle)
            .await
            .expect("the command answers");
    }

    /// A session that edited `README` and made `new.txt` in one call.
    async fn after_one_edit() -> Project {
        let project = Project::new();
        project.turn("fix the readme").await;
        project
            .call("Edit the readme", "sed", |p| {
                p.write("README", "changed\n");
                p.write("new.txt", "made\n");
            })
            .await;
        project
    }

    #[test]
    fn an_age_is_the_largest_whole_unit() {
        let now = 1_000_000;
        assert_eq!(age(now, now), "0s ago");
        assert_eq!(age(now, now - 59), "59s ago");
        assert_eq!(age(now, now - 60), "1m ago");
        assert_eq!(age(now, now - 3599), "59m ago");
        assert_eq!(age(now, now - 3600), "1h ago");
        assert_eq!(age(now, now - 86_399), "23h ago");
        assert_eq!(age(now, now - 86_400), "1d ago");
        assert_eq!(age(now, now + 500), "0s ago", "a clock that ran backwards");
    }

    #[tokio::test]
    async fn the_picker_names_each_change_with_its_size_prompt_and_age() {
        let project = after_one_edit().await;
        let surface = Surface::choosing(None);
        run(&project, &surface, "").await;

        let offered = surface.offered.lock().unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].label, "Edit the readme");
        assert_eq!(
            offered[0].detail.as_deref(),
            Some("2 files \u{b7} \"fix the readme\"")
        );
        assert!(
            offered[0]
                .trailing
                .as_deref()
                .is_some_and(|age| age.ends_with("s ago")),
            "{:?}",
            offered[0].trailing
        );
    }

    #[tokio::test]
    async fn one_file_and_no_prompt_read_plainly() {
        let row = Row {
            seq: 1,
            label: "x".to_owned(),
            kind: crate::shadow::Kind::Call,
            call: None,
            prompt: None,
            files: 1,
            at: 0,
            before: String::new(),
            after: String::new(),
        };
        assert_eq!(item(&row, 0).detail.as_deref(), Some("1 file"));
    }

    #[tokio::test]
    async fn picking_a_change_puts_the_files_back_and_names_what_moved() {
        let project = after_one_edit().await;
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;

        assert_eq!(project.read("README").as_deref(), Some("hello\n"));
        assert_eq!(project.read("new.txt"), None);
        let said = surface.text();
        assert!(
            said.contains("Restored the workspace to before \"Edit the readme\""),
            "{said}"
        );
        assert!(said.contains("Changed back (1): `README`"), "{said}");
        assert!(said.contains("Removed (1): `new.txt`"), "{said}");
    }

    #[tokio::test]
    async fn the_model_is_told_at_its_next_message_and_only_then() {
        let project = after_one_edit().await;
        run(&project, &Surface::choosing(Some(0)), "").await;

        let sent = project.turn("carry on").await;
        assert!(
            sent.starts_with("carry on\n\n[checkpoints: the person ran /undo"),
            "{sent}"
        );
        assert!(sent.contains("Changed back: `README`."), "{sent}");
        assert!(sent.contains("Removed: `new.txt`."), "{sent}");
        assert_eq!(project.turn("more").await, "more");
    }

    #[tokio::test]
    async fn an_undo_can_itself_be_undone() {
        let project = after_one_edit().await;
        run(&project, &Surface::choosing(Some(0)), "").await;

        // Newest first: the undo is the top row, and picking it brings the changes back.
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        let offered: Vec<String> = surface
            .offered
            .lock()
            .unwrap()
            .iter()
            .map(|item| item.label.clone())
            .collect();
        assert_eq!(
            offered,
            ["/undo to before Edit the readme", "Edit the readme"]
        );
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
        assert_eq!(project.read("new.txt").as_deref(), Some("made\n"));
    }

    #[tokio::test]
    async fn the_persons_own_changes_are_saved_first_and_named() {
        let project = after_one_edit().await;
        project.write("mine.txt", "by hand");
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;

        let said = surface.text();
        assert!(said.contains("saved first (`mine.txt`)"), "{said}");
        let labels: Vec<String> = project.rows().into_iter().map(|row| row.label).collect();
        assert!(
            labels.contains(&"Changes since the last checkpoint".to_owned()),
            "{labels:?}"
        );
    }

    #[tokio::test]
    async fn the_checkout_is_found_from_the_directory_the_session_is_in() {
        let project = after_one_edit().await;
        // `/undo` is built for the directory the process started in, not for the
        // session's: it must find the checkout from the session itself.
        project.enter("src/deep");
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert_eq!(project.read("README").as_deref(), Some("hello\n"));
        assert!(surface.text().contains("Restored"), "{}", surface.text());
    }

    #[tokio::test]
    async fn pressing_escape_changes_nothing() {
        let project = after_one_edit().await;
        let surface = Surface::choosing(None);
        run(&project, &surface, "").await;
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
        assert!(surface.text().contains("Nothing was changed"));
        assert_eq!(Notes::shared().take(&project.plugin_dir()), None, "no note");
    }

    #[tokio::test]
    async fn a_pick_that_is_not_in_the_list_changes_nothing() {
        let project = after_one_edit().await;
        let surface = Surface::choosing(Some(7));
        run(&project, &surface, "").await;
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
        assert!(
            surface.text().contains("not in the list"),
            "{}",
            surface.text()
        );
    }

    #[tokio::test]
    async fn an_undo_that_changes_no_file_says_so_and_leaves_the_model_no_note() {
        let project = after_one_edit().await;
        run(&project, &Surface::choosing(Some(0)), "").await;
        let _ = project.turn("clear the note").await;
        // The files already match before the edit: picking the same row again.
        let surface = Surface::choosing(Some(1));
        run(&project, &surface, "").await;
        assert!(
            surface.text().contains("nothing was changed"),
            "{}",
            surface.text()
        );
        assert_eq!(Notes::shared().take(&project.plugin_dir()), None, "no note");
    }

    #[tokio::test]
    async fn a_running_turn_refuses_the_undo() {
        let project = after_one_edit().await;
        project.handle.busy.store(true, Ordering::SeqCst);
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert!(
            surface.text().contains("running a turn"),
            "{}",
            surface.text()
        );
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
        assert!(
            surface.offered.lock().unwrap().is_empty(),
            "no picker was shown"
        );
    }

    #[tokio::test]
    async fn a_session_whose_checkpoint_hooks_are_off_refuses_the_undo_and_changes_nothing() {
        let project = after_one_edit().await;
        *project.handle.hooks_off.lock().unwrap() = Some(ID.to_owned());
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;

        let said = surface.text();
        assert!(
            said.contains("One or more checkpoint hooks are switched off"),
            "{said}"
        );
        assert!(said.contains("Nothing was changed"), "{said}");
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
        assert_eq!(project.read("new.txt").as_deref(), Some("made\n"));
        assert!(
            surface.offered.lock().unwrap().is_empty(),
            "no picker was shown"
        );
        assert_eq!(
            Notes::shared().take(&project.plugin_dir()),
            None,
            "no note the model could not be given"
        );
    }

    #[tokio::test]
    async fn another_plugins_hooks_being_off_does_not_stop_the_undo() {
        let project = after_one_edit().await;
        *project.handle.hooks_off.lock().unwrap() = Some("jobs".to_owned());
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert!(surface.text().contains("Restored"), "{}", surface.text());
        assert_eq!(project.read("README").as_deref(), Some("hello\n"));
    }

    #[tokio::test]
    async fn arguments_are_refused() {
        let project = after_one_edit().await;
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "3").await;
        assert!(
            surface.text().contains("takes no arguments"),
            "{}",
            surface.text()
        );
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    }

    #[tokio::test]
    async fn before_any_call_there_is_nothing_to_undo_and_no_repository_is_made() {
        let project = Project::new();
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert!(
            surface.text().contains("Nothing to undo yet"),
            "{}",
            surface.text()
        );
        assert!(!project.plugin_dir().join("repo").exists());
    }

    #[tokio::test]
    async fn changes_from_an_interrupted_first_call_can_be_picked_and_undone() {
        let project = Project::new();
        project.turn("go").await;
        project
            .interrupted_call("Edit the readme", |p| {
                p.write("README", "half done\n");
                p.write("new.txt", "made\n");
            })
            .await;
        // No hook ran after the call, so there is no row of its own yet.
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;

        let offered = surface.offered.lock().unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].label, "Changes since the last checkpoint");
        drop(offered);
        assert_eq!(project.read("README").as_deref(), Some("hello\n"));
        assert_eq!(project.read("new.txt"), None);
        assert!(surface.text().contains("Restored"), "{}", surface.text());
    }

    #[tokio::test]
    async fn a_session_that_only_looked_has_nothing_to_undo() {
        let project = Project::new();
        project.turn("look").await;
        project.call("List", "ls", |_| {}).await;
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert!(
            surface.text().contains("Nothing to undo yet"),
            "{}",
            surface.text()
        );
    }

    #[tokio::test]
    async fn a_session_with_no_directory_keeps_no_checkpoints() {
        let project = Project::shaped(Shape {
            dir: false,
            ..Shape::default()
        });
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert!(
            surface.text().contains("keeps no checkpoints"),
            "{}",
            surface.text()
        );
    }

    #[tokio::test]
    async fn a_directory_that_is_not_a_checkout_is_named() {
        let project = Project::shaped(Shape {
            checkout: false,
            ..Shape::default()
        });
        let surface = Surface::choosing(Some(0));
        run(&project, &surface, "").await;
        assert!(
            surface.text().contains("is not a git checkout"),
            "{}",
            surface.text()
        );
    }

    #[tokio::test]
    async fn a_repository_that_cannot_be_opened_is_reported_not_raised() {
        let project = after_one_edit().await;
        // Not a repository any longer: git refuses, and the command says what it said.
        std::fs::remove_dir_all(project.plugin_dir().join("repo/objects")).expect("removed");
        let surface = Surface::choosing(Some(0));
        let handle: Arc<dyn SessionHandle> = project.handle.clone();
        let result = Undo.run("", &surface, handle).await;
        assert!(result.is_ok(), "{result:?}");
        assert!(!surface.text().is_empty());
        assert_eq!(project.read("README").as_deref(), Some("changed\n"));
    }

    #[test]
    fn the_command_is_named_and_described_for_help() {
        let command = Undo;
        assert_eq!(command.name(), "undo");
        assert!(command.aliases().is_empty());
        assert!(!command.summary().is_empty());
        assert!(command.details().contains("git ignores"));
        assert!(
            !command.cancellable(),
            "a restore must not be dropped half-way"
        );
    }
}
