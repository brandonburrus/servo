//! A run gets another version of its workflow, and a workflow is written down for good.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::WorkflowNews;
use servo_agent_plugin_sdk::{
    CallId, CancellationToken, Error, Result, SESSION_TMP_DIR, SessionOps, SessionRef, StartRequest,
};

use crate::file::Workflow;
use crate::flows::beside;
use crate::folder::{self, Closed, FILE, Place, Scope, copy};
use crate::live::{self, Live};
use crate::prepare::Preparing;
use crate::run::Changes;
use crate::start::{Workflows, interrupted, limits, none_runs, read, told, trusts};
use crate::store::{self, Stored};
use crate::{ID, command};

/// The most files that a change names.
const NAMED: usize = 8;

/// The call that the model asks by.
pub(crate) struct Call<'a> {
    pub(crate) id: Option<&'a CallId>,
    pub(crate) cancel: &'a CancellationToken,
}

/// The run that a session has, whether it works or waits to go on.
enum Current {
    Live(Arc<Live>),
    /// One of another process, with its folder.
    Stored(Box<live::Moment>, PathBuf),
}

impl Current {
    fn of(session: &dyn SessionOps) -> Option<Self> {
        let live = live::of(session).filter(|live| live.has_session());
        if let Some(live) = live {
            return (!live.is_over()).then_some(Self::Live(live));
        }
        let (moment, dir) = interrupted(session)?;
        Some(Self::Stored(Box::new(moment), dir))
    }

    fn moment(&self) -> live::Moment {
        match self {
            Self::Live(live) => live.moment(),
            Self::Stored(moment, _) => (**moment).clone(),
        }
    }

    /// The folder of the run in the state of the plugin.
    fn dir(&self) -> &Path {
        match self {
            Self::Live(live) => live.dir(),
            Self::Stored(_, dir) => dir,
        }
    }
}

/// The copy that a run is to go on by.
struct To<'a> {
    folder: &'a Path,
    number: u32,
    /// The workflows that it uses and that are new in the project.
    unknown: Vec<String>,
}

/// Where the session edits the workflow of its run `number`, which is called `name`.
pub(crate) fn editable(
    session: &(impl SessionRef + ?Sized),
    number: u32,
    name: &str,
) -> Option<Place> {
    let tmp = session.dir()?.join(SESSION_TMP_DIR);
    let tmp = std::fs::canonicalize(tmp).ok()?;
    let below = Path::new("runs").join(number.to_string()).join(name);
    Some(Place::new(tmp, below))
}

/// Put the workflow that a run goes by where its session can edit it, unless it is there.
pub(crate) fn lay_out(
    session: &(impl SessionRef + ?Sized),
    stored: &Stored,
    name: &str,
    dir: &Path,
) -> Option<PathBuf> {
    let to = editable(session, stored.number, name)?;
    let at = to.path();
    if at.join(FILE).symlink_metadata().is_err() {
        let from = Place::of_run(&store::folder(dir, stored.copy)).ok()?;
        copy(&from, &to, &Closed::default()).ok()?;
    }
    Some(at)
}

impl Workflows {
    /// Have the run of `session` go on by its workflow as the session has edited it, and say
    /// what differs.
    ///
    /// # Errors
    ///
    /// Everything that is wrong with it. The run goes on as it was then.
    pub(crate) async fn change(
        &self,
        session: &Arc<dyn SessionOps>,
        call: &Call<'_>,
    ) -> Result<String> {
        let invalid = |text: String| Error::Invalid(text);
        if session.read_only() {
            return Err(invalid(
                "a read-only session cannot change a workflow".to_owned(),
            ));
        }
        let _starting = self.is_alone()?;
        let current = Current::of(session.as_ref()).ok_or_else(none_runs)?;
        let moment = current.moment();
        let old = moment.run.workflow();
        let name = &old.name;
        let place = editable(session.as_ref(), moment.stored.number, name).ok_or_else(|| {
            invalid("this session has no folder to edit a workflow in".to_owned())
        })?;
        if place.path().join(FILE).symlink_metadata().is_err() {
            let at = lay_out(session.as_ref(), &moment.stored, name, current.dir());
            let at = at.unwrap_or_else(|| place.path());
            return Err(invalid(format!(
                "there was no edited workflow; the one of this run is in {} now, so edit it there \
                 and run `workflow change` again",
                at.display()
            )));
        }
        // From here on by a copy, so what is checked and shown is what runs.
        let closed = Closed::of(session.as_ref());
        let number = next_copy(current.dir(), moment.stored.copy);
        let folder = store::folder(current.dir(), number);
        copy(&place, &Place::of_new(&folder), &closed).map_err(invalid)?;
        let before = store::folder(current.dir(), moment.stored.copy);
        let done = match self.bring(&folder, Some(&before), &closed, self.host()?) {
            Ok(unknown) => {
                let to = To {
                    folder: &folder,
                    number,
                    unknown,
                };
                self.change_to(session, call, &current, to).await
            }
            Err(error) => Err(error),
        };
        if done.is_err() || done.as_ref().is_ok_and(|(_, is_used)| !is_used) {
            // Only this change has put anything there.
            let _ = std::fs::remove_dir_all(&folder);
            let _ = std::fs::remove_dir_all(beside(&folder));
        }
        done.map(|(said, _)| said)
    }

    async fn change_to(
        &self,
        session: &Arc<dyn SessionOps>,
        call: &Call<'_>,
        current: &Current,
        to: To<'_>,
    ) -> Result<(String, bool)> {
        let To {
            folder,
            number,
            unknown,
        } = to;
        let moment = current.moment();
        let old = moment.run.workflow();
        let name = &old.name;
        let new = read(folder)?.map_err(|wrong| Error::Invalid(told(name, &wrong)))?;
        let wrong = self.problems(&new, folder).await;
        if !wrong.is_empty() {
            return Err(Error::Invalid(told(name, &wrong)));
        }
        let refused = |wrong: Vec<String>| Error::Invalid(wrong.join("\n"));
        moment.run.changed(&new).map_err(refused)?;
        let changes = Changes::between(old, &new);
        let before = store::folder(current.dir(), moment.stored.copy);
        let mut files = files_changed(&before, folder);
        files.extend(files_changed(&beside(&before), &beside(folder)));
        if changes.is_empty() && files.is_empty() {
            return Ok((
                "Nothing differs from what the run goes by.".to_owned(),
                false,
            ));
        }
        if changes.raises || !unknown.is_empty() {
            let words = ["workflow", "change"].map(str::to_owned).to_vec();
            let title = match changes.raises {
                true => format!("Raise the limits of the workflow {name}?"),
                false => format!("Have the workflow {name} use a new one?"),
            };
            let mut about: Vec<String> = trusts(name, &unknown).into_iter().collect();
            if changes.raises {
                about.push(format!("Limits: {}", limits(&new.limits)));
                about.push(format!("Before: {}", limits(&old.limits)));
            }
            let request = StartRequest::new(words, title).with_about(about);
            session.allow_start(request, call.id, call.cancel).await?;
            for name in &unknown {
                self.host()?.trust(name)?;
            }
        }
        let mut prepared = BTreeMap::new();
        if let Current::Live(_) = current {
            let on = Preparing {
                session: session.as_ref(),
                home: self.shelves().home.as_deref(),
                cancel: call.cancel,
            };
            // Before anything changes: the run goes on as it was when this fails.
            prepared = on.all(&new, folder).await.map_err(|failed| {
                let said = failed.said.map(|said| format!("\n\n{said}"));
                Error::Invalid(format!("{}{}", failed.why, said.unwrap_or_default()))
            })?;
        }
        let news = WorkflowNews::changed(name, moment.stored.number, named(&changes, &files));
        match current {
            Current::Live(live) => {
                live.goes_by(&new, number, prepared).map_err(refused)?;
                live.log(&news);
            }
            Current::Stored(moment, dir) => {
                let run = moment.run.changed(&new).map_err(refused)?;
                let mut stored = moment.stored.clone();
                stored.goes_by(&run, number);
                store::save(dir, &stored).map_err(|error| {
                    Error::Other(format!("the run could not be written: {error}"))
                })?;
                let (kind, data) = news.event();
                session.log_event(ID, &kind, data)?;
            }
        }
        let mut said = vec![format!("{name} goes on with these changes:")];
        said.extend(lines(&changes, &files, old, &new));
        if moment.run.state().is_paused() {
            said.push("It is still interrupted; `workflow resume` goes on with it.".to_owned());
        }
        Ok((said.join("\n"), true))
    }

    /// Write the workflow of the current or the last run down as `name`, for the project or for
    /// its owner, and get where it is. With a `call` the owner is asked first.
    ///
    /// # Errors
    ///
    /// Why it is not written down. What was there is still there then.
    pub(crate) async fn save(
        &self,
        session: &dyn SessionOps,
        name: Option<&str>,
        scope: Scope,
        call: Option<&Call<'_>>,
    ) -> Result<PathBuf> {
        let invalid = |text: String| Error::Invalid(text);
        if session.read_only() {
            return Err(invalid(
                "a read-only session cannot save a workflow".to_owned(),
            ));
        }
        let host = self.host()?;
        let moment = command::moment(session, None)?;
        let workflow = moment.run.workflow();
        let name = name.unwrap_or(&workflow.name);
        if !crate::file::is_workflow_name(name) {
            return Err(invalid(format!(
                "`{name}` cannot be the name of a workflow; it takes small letters, digits, and \
                 `-`, up to 32"
            )));
        }
        let shelves = self.shelves();
        let to = shelves.place(scope, name).ok_or_else(|| {
            invalid("this project is not trusted, so nothing is saved in it".to_owned())
        })?;
        let runs = command::runs_of(session).ok_or_else(none_runs)?;
        let dir = runs.join(moment.stored.number.to_string());
        let is_there = to.path().symlink_metadata().is_ok();
        if is_there && moment.stored.from.as_deref() != Some(&*to.path()) {
            return Err(invalid(format!(
                "there is a workflow called {name} already, and this run did not come from it; \
                 save it under another name"
            )));
        }
        let shown = shelves.called(&to.path());
        if let Some(call) = call {
            let words = ["workflow", "save", name].map(str::to_owned).to_vec();
            let mut about = vec![workflow.description.clone(), format!("It goes to {shown}")];
            if is_there {
                about.push("It takes the place of the one that is there.".to_owned());
            }
            about.push("A yes also trusts it in this project, by its name.".to_owned());
            about.push(String::new());
            crate::start::outline(&workflow.steps, 0, &mut about);
            let title = format!("Save the workflow of this run as {name}?");
            let request = StartRequest::new(words, title).with_about(about);
            session.allow_start(request, call.id, call.cancel).await?;
        }
        let from = Place::of_run(&store::folder(&dir, moment.stored.copy));
        let from = from.map_err(|error| Error::Other(error.to_string()))?;
        if let Some(home) = shelves.home.as_ref().filter(|_| scope == Scope::User) {
            std::fs::create_dir_all(home).map_err(|error| Error::Other(error.to_string()))?;
        }
        folder::save(&from, &to, name).map_err(Error::Other)?;
        if scope == Scope::Project {
            host.trust(name)?;
        }
        Ok(PathBuf::from(shown))
    }
}

/// The number of the next copy of a workflow in the folder of a run.
fn next_copy(dir: &Path, now: u32) -> u32 {
    let mut number = now + 1;
    // One can be left of a change that Servo did not get to finish.
    while store::folder(dir, number).exists() {
        number += 1;
    }
    number
}

/// The files besides `WORKFLOW.md` that are not the same in both folders.
fn files_changed(old: &Path, new: &Path) -> Vec<String> {
    let of = |folder: &Path| -> BTreeMap<String, u64> {
        let place = Place::of_run(folder);
        let files = place.and_then(|place| folder::marks(&place));
        files.unwrap_or_default()
    };
    let (old, new) = (of(old), of(new));
    let mut names: Vec<String> = new
        .iter()
        .filter(|(name, mark)| old.get(*name) != Some(mark))
        .map(|(name, _)| name.clone())
        .collect();
    names.extend(old.into_keys().filter(|name| !new.contains_key(name)));
    names.retain(|name| {
        let mut parts = Path::new(name).components();
        parts.next() != Some(Component::Normal(FILE.as_ref())) || parts.next().is_some()
    });
    names.sort();
    names
}

/// What changed, for one line in the conversation.
fn named(changes: &Changes, files: &[String]) -> Vec<String> {
    let mut named: Vec<String> = changes.changed.iter().map(|it| it.0.clone()).collect();
    named.extend(changes.added.iter().map(|name| format!("{name} (new)")));
    named.extend(changes.removed.iter().map(|name| format!("without {name}")));
    named.extend(changes.front.iter().map(|name| (*name).to_owned()));
    if named.is_empty() {
        named.extend(some(files));
    }
    named
}

fn some(files: &[String]) -> Vec<String> {
    let (first, more) = files.split_at(files.len().min(NAMED));
    let mut names = first.to_vec();
    if !more.is_empty() {
        names.push(format!("{} more files", more.len()));
    }
    names
}

/// What changed, a line each.
fn lines(changes: &Changes, files: &[String], old: &Workflow, new: &Workflow) -> Vec<String> {
    let mut lines = Vec::new();
    for (step, settings) in &changes.changed {
        lines.push(format!("- {step}: {}", settings.join(", ")));
    }
    lines.extend(changes.added.iter().map(|step| format!("- {step} is new")));
    lines.extend(
        changes
            .removed
            .iter()
            .map(|step| format!("- {step} is gone")),
    );
    for part in &changes.front {
        lines.push(match *part {
            "limits" => format!(
                "- limits: {}, before {}",
                limits(&new.limits),
                limits(&old.limits)
            ),
            part => format!("- {part}"),
        });
    }
    if !files.is_empty() {
        lines.push(format!("- files: {}", some(files).join(", ")));
    }
    lines
}

#[cfg(test)]
mod tests;
