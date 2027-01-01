//! Files that a step hands on.
//!
//! Each is copied into the folder of the run through the sandbox of the session that names it,
//! so a step can hand on only what it could read. What the next steps get is the path of the
//! copy, which Servo chose.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use servo_agent_plugin_sdk::protocol::AgentWorktree;
use servo_agent_plugin_sdk::{
    Attachment, AttachmentKind, CancellationToken, Invocation, LineFile, LineOutcome,
    MAX_ATTACHMENT_BYTES, PluginLine, SessionOps,
};

use crate::given::Given;
use crate::shell::quote;
use crate::value::{Field, Type};

/// The most bytes of one file.
pub(crate) const FILE_MAX: u64 = 100 * 1024 * 1024;

/// The most bytes that the files of one run have, and those of all runs of a session.
pub(crate) const ALL_MAX: u64 = 1024 * 1024 * 1024;

/// How long one file may take.
const TIME_LIMIT: Duration = Duration::from_secs(120);

/// How much of a file says what kind it is.
const HEAD: u64 = 16;

/// The folder in that of a run where the files are.
const FILES: &str = "files";

/// Who names the files, and where they are looked for.
pub(crate) struct From<'a> {
    pub(crate) session: &'a dyn SessionOps,
    /// A folder of its own in the state of the plugin in that session, by its real path.
    pub(crate) own: &'a Path,
    /// Where a path begins, when that is not the folder of the session.
    pub(crate) dir: Option<PathBuf>,
    /// The worktree that this folder is in, when that is one of the run.
    pub(crate) worktree: Option<AgentWorktree>,
    pub(crate) cancel: &'a CancellationToken,
}

/// A folder for one call that hands files over, which is gone with this.
pub(crate) struct Own(PathBuf);

impl Own {
    /// Make one in the state of the plugin in `session`.
    pub(crate) fn of(session: &dyn SessionOps) -> Result<Self, String> {
        let state = session.plugin_dir(crate::ID);
        let state = state.ok_or("this session has no folder to work in")?;
        let made = || {
            let all = state.join("handing");
            fs::create_dir_all(&all)?;
            // Real, because the sandbox knows a folder by its real path.
            fresh(&fs::canonicalize(all)?)
        };
        made()
            .map(Self)
            .map_err(|error| format!("no file can be handed over: {error}"))
    }

    /// What `call` names in `session`.
    pub(crate) fn from<'a>(
        &'a self,
        session: &'a dyn SessionOps,
        call: &'a Invocation,
    ) -> From<'a> {
        From {
            session,
            own: &self.0,
            dir: Some(call.cwd.clone()),
            // An agent that works in one has the sandbox for it.
            worktree: None,
            cancel: &call.cancel,
        }
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Copy each file that `given` names for one of `fields` into the folder `run`, and put the
/// path of the copy in its place.
///
/// # Errors
///
/// Every one that cannot be handed on. Nothing is kept then.
pub(crate) async fn take(
    fields: &[Field],
    given: &mut Given,
    from: &From<'_>,
    run: &Path,
) -> Result<(), Vec<String>> {
    let fields: Vec<&Field> = fields.iter().filter(|it| it.ty.is_file()).collect();
    if fields.is_empty() {
        return Ok(());
    }
    let files = run.join(FILES);
    let made = fs::create_dir_all(&files).and_then(|()| fresh(&files));
    let into = made.map_err(|error| vec![format!("no file can be kept: {error}")])?;
    let mut wrong = Vec::new();
    for field in fields {
        let Some([path]) = given.get(&field.name).map(Vec::as_slice) else {
            continue;
        };
        match copied(field, path, from, &into).await {
            Ok(copy) => {
                given.insert(field.name.clone(), vec![copy.display().to_string()]);
            }
            Err(why) => wrong.push(format!("{} {why}", field.name)),
        }
    }
    if wrong.is_empty() && size(&files) > ALL_MAX {
        wrong.push("the files of this run would have more than 1 GiB".to_owned());
    }
    if !wrong.is_empty() {
        let _ = fs::remove_dir_all(&into);
        return Err(wrong);
    }
    if let Some(runs) = run.parent() {
        make_room(runs, run, ALL_MAX);
    }
    Ok(())
}

/// Remove the copies that [`take`] made for the run in `run` and whose paths are among
/// `values`, which nothing goes by any more.
pub(crate) fn discard<'a>(run: &Path, values: impl IntoIterator<Item = &'a str>) {
    let files = run.join(FILES);
    for value in values {
        let folder = Path::new(value).parent();
        // Each hand-over has a folder of its own.
        if let Some(folder) = folder.filter(|folder| folder.parent() == Some(&files)) {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

async fn copied(
    field: &Field,
    path: &str,
    from: &From<'_>,
    into: &Path,
) -> Result<PathBuf, String> {
    let copy = into.join(named(&field.name, path));
    read(path, from, &copy).await?;
    if field.ty != Type::Image {
        return Ok(copy);
    }
    let ending = image(&copy).ok_or_else(|| not_an_image(path))?;
    let right = into.join(format!("{}.{ending}", field.name));
    fs::rename(&copy, &right).map_err(|error| format!("cannot be kept: {error}"))?;
    Ok(right)
}

/// Copy the file at `path` to `copy`, as a command of the session reads it.
///
/// # Errors
///
/// Completes "`report` ...".
pub(crate) async fn read(path: &str, from: &From<'_>, copy: &Path) -> Result<(), String> {
    // A path that begins with `-` would be an option, and `-` alone the standard input.
    let spelled = match path.starts_with('/') {
        true => path.to_owned(),
        false => format!("./{path}"),
    };
    let line = PluginLine::new(
        crate::ID,
        format!("cat -- {}", quote(&spelled)),
        "Hand a file on to the next steps of a workflow",
        from.own,
        TIME_LIMIT,
    )
    .with_dir(from.dir.clone())
    .with_worktree(from.worktree.clone())
    .with_file(Some(LineFile::new(copy, FILE_MAX)));
    let cannot = |why: &str| format!("is a file that cannot be read: {path}: {why}");
    match from.session.run_line(line, from.cancel).await {
        Err(error) => Err(cannot(error.message())),
        Ok(LineOutcome::Refused(why)) => Err(cannot(&why)),
        Ok(LineOutcome::Ran(ran)) if ran.cut => {
            Err(format!("is {path}, which has more than 100 MiB"))
        }
        Ok(LineOutcome::Ran(ran)) => match (&ran.stopped, ran.status.success()) {
            (Some(why), _) => Err(cannot(why)),
            (None, true) => Ok(()),
            (None, false) => {
                let said = ran.stderr.trim();
                let why = said.rsplit(": ").next().filter(|why| !why.is_empty());
                Err(cannot(why.unwrap_or("reading it failed")))
            }
        },
        Ok(_) => Err(cannot("it was called off")),
    }
}

/// Which image the file at `path` is by its content, as the ending of a name.
pub(crate) fn image(path: &Path) -> Option<&'static str> {
    let mut head = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(HEAD).read_to_end(&mut head))
        .ok()?;
    match AttachmentKind::sniff(&head)? {
        AttachmentKind::Png => Some("png"),
        AttachmentKind::Jpeg => Some("jpg"),
        AttachmentKind::Gif => Some("gif"),
        AttachmentKind::Webp => Some("webp"),
        _ => None,
    }
}

/// The image at `path` for a model, unless it is more than one takes.
pub(crate) fn attached(path: &Path) -> Option<Attachment> {
    let about = fs::metadata(path).ok()?;
    if about.len() > MAX_ATTACHMENT_BYTES as u64 {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    Some(Attachment::new(name, fs::read(path).ok()?))
}

/// Whether `path` is a copy that Servo made for the run in `run`.
pub(crate) fn is_copy(run: &Path, path: &Path) -> bool {
    path.starts_with(run.join(FILES))
}

pub(crate) fn gone(path: &str) -> String {
    format!(
        "{path} is gone, because the workflows of this session had more than 1 GiB of files; run \
         the step that made it again"
    )
}

pub(crate) fn not_an_image(path: &str) -> String {
    format!("has to be a PNG, JPEG, GIF, or WebP, and {path} is none by its content")
}

/// A name for the copy of `path`, in which only the ending is from whoever named it.
fn named(result: &str, path: &str) -> String {
    let ending = Path::new(path).extension().and_then(|it| it.to_str());
    let ending = ending
        .filter(|it| (1..=10).contains(&it.len()) && it.chars().all(|c| c.is_ascii_alphanumeric()));
    match ending {
        Some(ending) => format!("{result}.{ending}"),
        None => result.to_owned(),
    }
}

/// Make a folder in `all` with a number that none has.
fn fresh(all: &Path) -> io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let folder = all.join(number.to_string());
        match fs::create_dir(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            made => return made.map(|()| folder),
        }
    }
}

/// Remove the oldest files of the runs in `runs` until all have at most `most` bytes. Those of
/// the run `but` stay.
fn make_room(runs: &Path, but: &Path, most: u64) {
    let all = files_in(runs);
    let mut size: u64 = all.iter().map(|file| file.size).sum();
    for file in all {
        if size <= most {
            return;
        }
        if !file.path.starts_with(but) && fs::remove_file(&file.path).is_ok() {
            size -= file.size;
        }
    }
}

struct Kept {
    path: PathBuf,
    size: u64,
    at: SystemTime,
}

/// The files of all runs, the oldest first.
fn files_in(runs: &Path) -> Vec<Kept> {
    let numbers = crate::store::numbers(runs).into_iter();
    let folders = numbers.map(|number| runs.join(number.to_string()).join(FILES));
    let mut files: Vec<Kept> = folders.flat_map(|folder| below(&folder)).collect();
    files.sort_by_key(|file| file.at);
    files
}

fn below(folder: &Path) -> Vec<Kept> {
    let entries = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
    let files = entries(folder).flat_map(|one| entries(&one.path()).collect::<Vec<_>>());
    let kept = files.filter_map(|file| {
        let about = file.metadata().ok()?;
        Some(Kept {
            path: file.path(),
            size: about.len(),
            at: about.modified().ok()?,
        })
    });
    kept.collect()
}

fn size(folder: &Path) -> u64 {
    below(folder).iter().map(|file| file.size).sum()
}

#[cfg(test)]
mod tests;
