//! The files of a project, for an app that shows them and saves what its owner edits.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use servo_agent_core::browse::Stamp;
use servo_agent_plugin_sdk::protocol::rpc::{
    AttachFile, FileContent, FileList, FilePart, FileToAttach, FilesChanged, FindFiles, FoundFiles,
    ListFiles, ReadFile, ReadFilePart, WatchFiles, WriteFile, WrittenFile,
};
use servo_agent_plugin_sdk::{EmptyResult, Error};
use tokio::task::JoinHandle;

use super::workspaces::{Places, Result, beside};
use super::{App, refusal};
use crate::app;

/// How long between two looks at the files that are watched.
const NEXT_LOOK: Duration = Duration::from_millis(500);

/// The most files and folders that can be watched.
const WATCHED_MOST: usize = 200;

/// The files that the app hears of, if any.
#[derive(Default)]
pub(super) struct Watching(Mutex<Watch>);

#[derive(Default)]
struct Watch {
    /// How often the app asked for one.
    asked: u64,
    task: Option<JoinHandle<()>>,
}

impl Watching {
    /// The number of the watch that the app asks for now, after which nothing is told of
    /// the one before.
    fn next(&self) -> u64 {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(before) = held.task.take() {
            before.abort();
        }
        held.asked += 1;
        held.asked
    }

    /// Go on with `task` for the watch of this `number`, unless the app asked for another
    /// since.
    fn begin(&self, number: u64, task: JoinHandle<()>) {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match held.asked == number {
            true => held.task = Some(task),
            false => task.abort(),
        }
    }
}

pub(super) async fn list(app: Arc<App>, asked: ListFiles) -> Result<FileList> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let browse = places.browse(&asked.root)?;
        let (entries, more) = browse.list(&asked.path, asked.after.as_deref())?;
        Ok(FileList::new(entries, more))
    })
    .await
}

pub(super) async fn find(app: Arc<App>, asked: FindFiles) -> Result<FoundFiles> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let browse = places.browse(&asked.root)?;
        let found = browse.find(&asked.text, asked.by_name, asked.ignored);
        Ok(FoundFiles::new(found.paths).with_ignored(found.ignored))
    })
    .await
}

pub(super) async fn read(app: Arc<App>, asked: ReadFile) -> Result<FileContent> {
    let places = Arc::clone(&app.places);
    beside(move || Ok(places.browse(&asked.root)?.read(&asked.path)?)).await
}

pub(super) async fn part(app: Arc<App>, asked: ReadFilePart) -> Result<FilePart> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let limit = asked.limit.unwrap_or(u64::MAX);
        let browse = places.browse(&asked.root)?;
        Ok(browse.part(&asked.path, asked.offset, limit, asked.version.as_deref())?)
    })
    .await
}

pub(super) async fn write(app: Arc<App>, asked: WriteFile) -> Result<WrittenFile> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let browse = places.browse(&asked.root)?;
        let hash = browse.write(&asked.path, &asked.text, asked.sha256.as_deref())?;
        Ok(WrittenFile::new(hash))
    })
    .await
}

pub(super) async fn attach(app: Arc<App>, asked: AttachFile) -> Result<FileToAttach> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let home = app::own_home();
        let browse = places.around(&asked.folder)?;
        Ok(browse.attach(&asked.path, home.as_deref())?)
    })
    .await
}

pub(super) fn watch(
    app: Arc<App>,
    asked: WatchFiles,
) -> impl Future<Output = Result<EmptyResult>> + Send {
    // Taken before the next message is read, so the last one asked for is the one that stays.
    let number = app.watching.next();
    begin(app, asked, number)
}

async fn begin(app: Arc<App>, asked: WatchFiles, number: u64) -> Result<EmptyResult> {
    let WatchFiles { root, paths, .. } = asked;
    if paths.len() > WATCHED_MOST {
        let problem = format!("at most {WATCHED_MOST} files and folders can be watched");
        return Err(refusal(Error::Invalid(problem)));
    }
    if paths.is_empty() {
        return Ok(EmptyResult::new());
    }
    let places = Arc::clone(&app.places);
    let (first, root, paths) = beside(move || {
        let browse = places.browse(&root)?;
        for path in &paths {
            browse.check(path)?;
        }
        Ok((stamps(&places, &root, &paths), root, paths))
    })
    .await?;
    let told = Arc::clone(&app);
    let watch = app.go_on_with(async move { tell_changes(&told, root, paths, first).await });
    app.watching.begin(number, watch);
    Ok(EmptyResult::new())
}

async fn tell_changes(
    app: &App,
    root: PathBuf,
    paths: Vec<String>,
    mut before: Vec<Option<Stamp>>,
) {
    let watched = Arc::new((root, paths));
    loop {
        tokio::time::sleep(NEXT_LOOK).await;
        let (places, asked) = (Arc::clone(&app.places), Arc::clone(&watched));
        let after = beside(move || Ok(stamps(&places, &asked.0, &asked.1))).await;
        let Ok(after) = after else { continue };
        let (root, paths) = &*watched;
        let changed = paths.iter().zip(before.iter().zip(&after));
        let changed: Vec<String> = changed
            .filter(|(_, (before, after))| before != after)
            .map(|(path, _)| path.clone())
            .collect();
        if !changed.is_empty() {
            app.tell(&FilesChanged::new(root.clone(), changed));
        }
        before = after;
    }
}

/// How each of `paths` is now. A project that is gone has none of them.
fn stamps(places: &Places, root: &std::path::Path, paths: &[String]) -> Vec<Option<Stamp>> {
    let browse = places.browse(root).ok();
    let stamp = |path: &String| browse.as_ref()?.stamp(path);
    paths.iter().map(stamp).collect()
}
