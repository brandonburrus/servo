//! Which widgets the owner has, which of them are on, and the files that they said yes to.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{SESSION_TMP_DIR, WIDGET_STATE_DIR, WIDGETS_DIR, WidgetPlace};

use crate::folder::{self, Folder};
use crate::manifest::{Manifest, check_name};

/// The most widgets that are on, and the most of them with a line on the screen.
pub(crate) const ON_MOST: usize = 8;
pub(crate) const LINES_MOST: usize = 5;

/// Which ones are on, in the folder that no command can read or write.
const FILE: &str = "on.json";
const LOCK: &str = "on.lock";

/// What the owner decided about one widget.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub(crate) name: String,
    /// The files that they said yes to.
    pub(crate) digest: String,
    pub(crate) place: WidgetPlace,
    /// They said yes to all but their messages and what commands print.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) without_messages: bool,
    pub(crate) on: bool,
}

/// How a widget stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stands {
    On,
    Off,
    /// Its files are not those that the owner said yes to.
    Changed,
    /// It never was on.
    New,
}

/// One folder of the owner's widgets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Widget {
    pub(crate) name: String,
    /// Its files, or why they can't be used.
    pub(crate) folder: Result<Folder, String>,
    pub(crate) kept: Option<Kept>,
}

impl Widget {
    pub(crate) fn stands(&self) -> Stands {
        let digest = self.folder.as_ref().ok().map(Folder::digest);
        match &self.kept {
            None => Stands::New,
            Some(kept) if digest.as_ref() != Some(&kept.digest) => Stands::Changed,
            Some(kept) if kept.on => Stands::On,
            Some(_) => Stands::Off,
        }
    }

    pub(crate) fn place(&self) -> WidgetPlace {
        let manifest = self.folder.as_ref().ok().map(|folder| &folder.manifest);
        let wished = manifest.and_then(|manifest| manifest.line);
        let kept = self.kept.as_ref().map(|kept| kept.place);
        kept.or(wished).unwrap_or(WidgetPlace::AboveField)
    }
}

/// A widget that is on, with what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct On {
    pub(crate) kept: Kept,
    pub(crate) manifest: Manifest,
}

/// The widgets of one Servo home.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    home: PathBuf,
}

impl Store {
    pub(crate) fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// Where the owner's own files of `name` are.
    pub(crate) fn folder(&self, name: &str) -> PathBuf {
        self.home.join(WIDGETS_DIR).join(name)
    }

    fn state(&self) -> PathBuf {
        self.home.join(WIDGET_STATE_DIR)
    }

    /// Where everything is that Servo keeps for `name`.
    pub(crate) fn whole(&self, name: &str) -> PathBuf {
        self.state().join(name)
    }

    /// The files that run for a widget: what the owner said yes to, out of reach of every
    /// command.
    pub(crate) fn approved(&self, name: &str, digest: &str) -> PathBuf {
        let short = digest.get(..16).unwrap_or(digest);
        self.whole(name).join(format!("files-{short}"))
    }

    /// The only folder that a widget can write.
    pub(crate) fn writable(&self, name: &str) -> PathBuf {
        self.whole(name).join(SESSION_TMP_DIR)
    }

    pub(crate) fn kept(&self) -> Result<Vec<Kept>, String> {
        let file = self.state().join(FILE);
        let cannot = |error: String| format!("{} could not be read: {error}", file.display());
        let text = match fs::read(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(cannot(error.to_string())),
        };
        serde_json::from_slice(&text).map_err(|error| cannot(error.to_string()))
    }

    /// Change what is kept, while nobody else does.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut Vec<Kept>) -> Result<T, String>,
    ) -> Result<T, String> {
        let state = self.state();
        let cannot =
            |error: io::Error| format!("{} could not be written: {error}", state.display());
        folder::make(&state).map_err(cannot)?;
        let mut options = File::options();
        let options = options.create(true).write(true).truncate(false).mode(0o600);
        let lock = options.open(state.join(LOCK)).map_err(cannot)?;
        lock.lock().map_err(cannot)?;
        let before = self.kept()?;
        let mut kept = before.clone();
        let done = change(&mut kept)?;
        if kept != before {
            let text = serde_json::to_vec_pretty(&kept).unwrap_or_default();
            let new = state.join(format!("{FILE}.new"));
            let mut options = File::options();
            let options = options.create(true).write(true).truncate(true).mode(0o600);
            let mut file = options.open(&new).map_err(cannot)?;
            file.write_all(&text).map_err(cannot)?;
            fs::rename(&new, state.join(FILE)).map_err(cannot)?;
        }
        Ok(done)
    }

    /// Every widget the owner has: those they turned on once, in that order, and then the
    /// others by name.
    pub(crate) fn all(&self) -> Result<Vec<Widget>, String> {
        let kept = self.kept()?;
        let at = self.home.join(WIDGETS_DIR);
        let mut names: Vec<String> = match fs::read_dir(&at) {
            Ok(entries) => entries
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| check_name(name).is_ok())
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("{} could not be read: {error}", at.display())),
        };
        names.sort_by_key(|name| {
            let at = kept.iter().position(|kept| kept.name == *name);
            (at.unwrap_or(usize::MAX), name.clone())
        });
        let widgets = names.into_iter().map(|name| Widget {
            folder: Folder::read(&at.join(&name)),
            kept: kept.iter().find(|kept| kept.name == name).cloned(),
            name,
        });
        Ok(widgets.collect())
    }

    /// Those that are on and whose files are the ones the owner said yes to.
    pub(crate) fn on(&self) -> Result<Vec<On>, String> {
        let kept = self.kept()?.into_iter().filter(|kept| kept.on);
        let on = kept.filter_map(|kept| {
            let folder = Folder::read(&self.folder(&kept.name)).ok()?;
            let is_same = folder.digest() == kept.digest;
            is_same.then_some(On {
                manifest: folder.manifest,
                kept,
            })
        });
        Ok(on.take(ON_MOST).collect())
    }

    /// The files of `name` that the owner said yes to last.
    pub(crate) fn before(&self, name: &str) -> Option<(Kept, Folder)> {
        let kept = self.kept().ok()?;
        let kept = kept.into_iter().find(|kept| kept.name == name)?;
        let folder = Folder::read(&self.approved(name, &kept.digest)).ok()?;
        Some((kept, folder))
    }

    /// Refuse one more widget than can be on.
    pub(crate) fn has_room(&self, name: &str) -> Result<(), String> {
        self.kept().and_then(|kept| room(&kept, name))
    }

    /// Turn `name` on with the files `folder`, which the owner said yes to.
    pub(crate) fn turn_on(
        &self,
        name: &str,
        files: &Folder,
        without_messages: bool,
    ) -> Result<(), String> {
        check_name(name)?;
        let digest = files.digest();
        let cannot = |error: io::Error| format!("its files could not be saved: {error}");
        self.change(|all| {
            room(all, name)?;
            let own = self.folder(name);
            if Folder::read(&own).map(|own| own.digest()) != Ok(digest.clone()) {
                files.write(&own).map_err(cannot)?;
            }
            let approved = self.approved(name, &digest);
            files.write(&approved).map_err(cannot)?;
            folder::make(&self.writable(name)).map_err(cannot)?;
            let place = files.manifest.line.unwrap_or(WidgetPlace::AboveField);
            match all.iter_mut().find(|kept| kept.name == name) {
                Some(kept) => {
                    // Where the owner has it stays.
                    let before = self.approved(name, &kept.digest);
                    kept.digest = digest;
                    kept.without_messages = without_messages;
                    kept.on = true;
                    if before != approved {
                        folder::gone(&before).map_err(cannot)?;
                    }
                }
                None => all.push(Kept {
                    name: name.to_owned(),
                    digest,
                    place,
                    without_messages,
                    on: true,
                }),
            }
            Ok(())
        })
    }

    /// Turn on one again whose files are still those that the owner said yes to.
    pub(crate) fn turn_on_again(&self, name: &str) -> Result<(), String> {
        self.change(|all| {
            room(all, name)?;
            one(all, name)?.on = true;
            Ok(())
        })
    }

    pub(crate) fn turn_off(&self, name: &str) -> Result<(), String> {
        self.change(|all| {
            one(all, name)?.on = false;
            Ok(())
        })
    }

    pub(crate) fn move_to(&self, name: &str, place: WidgetPlace) -> Result<(), String> {
        self.change(|all| {
            one(all, name)?.place = place;
            Ok(())
        })
    }

    /// Delete `name` with everything that it saved.
    pub(crate) fn remove(&self, name: &str) -> Result<(), String> {
        check_name(name)?;
        let cannot = |error: io::Error| format!("{name} could not be removed: {error}");
        self.change(|all| {
            all.retain(|kept| kept.name != name);
            folder::gone(&self.folder(name)).map_err(cannot)?;
            folder::gone(&self.whole(name)).map_err(cannot)
        })
    }

    /// Folders of its own for a widget that is only tried.
    pub(crate) fn trial(&self, name: &str) -> Trial {
        let number = TRIALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // No widget can have such a name.
        let whole = format!(".{name}.trial-{}-{number}", std::process::id());
        Trial(self.state().join(whole))
    }
}

static TRIALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The folders of a widget that is only tried. They go with this.
#[derive(Debug)]
pub(crate) struct Trial(pub(crate) PathBuf);

impl Trial {
    pub(crate) fn files(&self) -> PathBuf {
        self.0.join("files")
    }

    pub(crate) fn writable(&self) -> PathBuf {
        self.0.join(SESSION_TMP_DIR)
    }

    pub(crate) fn guard(&self) -> PathBuf {
        self.0.join("process")
    }

    fn whole(&self) -> &Path {
        &self.0
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _ = folder::gone(self.whole());
    }
}

fn one<'a>(all: &'a mut [Kept], name: &str) -> Result<&'a mut Kept, String> {
    all.iter_mut()
        .find(|kept| kept.name == name)
        .ok_or_else(|| format!("{name} was never on"))
}

fn room(all: &[Kept], name: &str) -> Result<(), String> {
    let on = all.iter().filter(|kept| kept.on && kept.name != name);
    match on.count() < ON_MOST {
        true => Ok(()),
        false => Err(format!(
            "{ON_MOST} widgets are on, which is the limit. Turn one off in /widgets first"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{BARE, folder};

    fn store() -> (tempfile::TempDir, Store, Folder) {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let from = home.path().join("from");
        folder(&from, BARE, "print(1)");
        (home, store, Folder::read(&from).unwrap())
    }

    #[test]
    fn a_widget_is_on_for_the_files_that_the_owner_saw() {
        let (_home, store, files) = store();
        store.turn_on("clock", &files, false).unwrap();
        let on = store.on().unwrap();
        assert_eq!(on.len(), 1);
        assert_eq!(on[0].manifest, files.manifest);
        assert_eq!(store.all().unwrap()[0].stands(), Stands::On);

        fs::write(store.folder("clock").join("main.py"), "print(2)").unwrap();
        assert_eq!(store.on().unwrap(), []);
        assert_eq!(store.all().unwrap()[0].stands(), Stands::Changed);
        // What it was is still there to compare with.
        assert_eq!(store.before("clock").unwrap().1, files);

        store.move_to("clock", WidgetPlace::Top).unwrap();
        let changed = Folder::read(&store.folder("clock")).unwrap();
        store.turn_on("clock", &changed, true).unwrap();
        let on = store.on().unwrap();
        assert_eq!(on[0].kept.place, WidgetPlace::Top);
        assert!(on[0].kept.without_messages);
        assert_eq!(store.before("clock").unwrap().1, changed);
        let approved = fs::read_dir(store.whole("clock")).unwrap().flatten();
        let approved = approved.filter(|it| it.file_name().to_string_lossy().starts_with("files-"));
        assert_eq!(approved.count(), 1);
    }

    #[test]
    fn a_widget_is_turned_off_and_on_and_removed_whole() {
        let (_home, store, files) = store();
        store.turn_on("clock", &files, false).unwrap();
        store.turn_off("clock").unwrap();
        assert_eq!(store.all().unwrap()[0].stands(), Stands::Off);
        store.turn_on_again("clock").unwrap();
        assert_eq!(store.all().unwrap()[0].stands(), Stands::On);
        store.remove("clock").unwrap();
        assert_eq!(store.all().unwrap(), []);
        assert!(!store.whole("clock").exists());
        assert!(store.turn_on_again("clock").is_err());
    }

    #[test]
    fn a_ninth_widget_finds_no_room() {
        let (_home, store, files) = store();
        for number in 0..ON_MOST {
            store.turn_on(&format!("w{number}"), &files, false).unwrap();
        }
        let why = store.turn_on("one-more", &files, false).unwrap_err();
        assert!(why.contains("8 widgets are on"), "{why}");
        // One that is on already can change.
        store.turn_on("w3", &files, false).unwrap();
        store.turn_off("w3").unwrap();
        store.turn_on("one-more", &files, false).unwrap();
        assert!(store.turn_on_again("w3").is_err());
    }

    #[test]
    fn the_folders_of_a_trial_go_with_it() {
        let (_home, store, _) = store();
        let trial = store.trial("clock");
        folder::make(&trial.writable()).unwrap();
        let whole = trial.0.clone();
        assert!(whole.exists());
        drop(trial);
        assert!(!whole.exists());
    }
}
