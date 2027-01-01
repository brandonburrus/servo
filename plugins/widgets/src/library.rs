//! The owner's widgets outside of any session, for the settings of an app.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::rpc::{
    OwnWidget, OwnWidgetState, OwnWidgets, SetWidget, TurnOnWidget, WidgetOffer,
};
use servo_agent_plugin_sdk::{Error, Result, WidgetHost};

use crate::ask::{Wants, facts};
use crate::check::{Place, attempt};
use crate::folder::Folder;
use crate::hub::{Hub, apart};
use crate::manifest::{Reads, check_name};
use crate::store::{Stands, Store, Widget};

/// Lists the owner's widgets and changes them. Sessions that run see that within seconds.
#[derive(Clone)]
pub struct Library(Arc<Hub>);

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library").finish_non_exhaustive()
    }
}

impl Library {
    /// `host` starts the widgets that are tried.
    #[must_use]
    pub fn new(host: Arc<dyn WidgetHost>) -> Self {
        Self(Arc::new(Hub::new(host)))
    }

    /// Do `work` with what is on disk.
    async fn stored<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> std::result::Result<T, String> + Send + 'static,
    ) -> Result<T> {
        let store = self.0.store().map_err(Error::Invalid)?;
        apart(move || work(&store)).await.map_err(Error::Invalid)
    }

    /// Every widget that the owner has.
    ///
    /// # Errors
    ///
    /// They can't be read.
    pub async fn list(&self) -> Result<OwnWidgets> {
        let widgets = self.stored(Store::all).await?;
        let widgets = widgets.iter().map(told).collect();
        let holds = self.0.holds().await;
        Ok(OwnWidgets::new(widgets).with_unavailable(holds.err()))
    }

    /// Try `name`, and give back what the owner is asked before it is on.
    ///
    /// # Errors
    ///
    /// There is no such widget, it can't run, or as many are on as can be.
    pub async fn look(&self, name: &str) -> Result<WidgetOffer> {
        let no_sandbox = |why| Error::Invalid(format!("Widgets run only in a sandbox: {why}"));
        self.0.holds().await.map_err(no_sandbox)?;
        let named = name.to_owned();
        let (widget, before) = self
            .stored(move |store| {
                check_name(&named)?;
                let all = store.all()?;
                let widget = all.into_iter().find(|widget| widget.name == named);
                let widget = widget.ok_or_else(|| format!("There is no widget {named}"))?;
                store.has_room(&named)?;
                Ok((widget, store.before(&named)))
            })
            .await?;
        let files = widget.folder.clone().map_err(Error::Invalid)?;
        let tried = attempt(&self.0, name, &files, Place::default());
        let tried = tried.await.map_err(Error::Invalid)?;
        // Here is no project, and one that lives on that can't show what it does.
        let misses = files.manifest.reads.contains(&Reads::Project);
        if tried.broke && !misses {
            let why = tried.problems.first().cloned().unwrap_or_default();
            return Err(Error::Invalid(format!("{name} can't be turned on: {why}")));
        }
        let digest = files.digest();
        let before = before.map(|(_, before)| before);
        let before = before.filter(|before| before.digest() != digest);
        let wants = Wants {
            name,
            files: &files,
            before: before.as_ref(),
            place: widget.place(),
            preview: tried.preview(),
            is_wished: false,
        };
        let lines = wants.question().look.lines;
        Ok(
            WidgetOffer::new(digest, wants.title(), lines, wants.sections())
                .with_is_changed(before.is_some())
                .with_is_private(files.manifest.is_private()),
        )
    }

    /// Turn a widget on with the files that the owner saw.
    ///
    /// # Errors
    ///
    /// Its files are others by now, or it can't be on.
    pub async fn turn_on(&self, asked: TurnOnWidget) -> Result<()> {
        self.stored(move |store| {
            check_name(&asked.name)?;
            let files = Folder::read(&store.folder(&asked.name))?;
            if files.digest() != asked.digest {
                return Err(format!(
                    "The files of {} changed since you looked at them. Look at them again",
                    asked.name
                ));
            }
            store.turn_on(&asked.name, &files, asked.without_messages)
        })
        .await
    }

    /// Turn a widget that the owner said yes to on or off, or move its line.
    ///
    /// # Errors
    ///
    /// It was never on, or its files are others.
    pub async fn set(&self, asked: SetWidget) -> Result<()> {
        self.stored(move |store| {
            let name = &asked.name;
            match asked.on {
                Some(true) => {
                    let all = store.all()?;
                    let widget = all.iter().find(|widget| widget.name == *name);
                    match widget.map(Widget::stands) {
                        Some(Stands::On | Stands::Off) => store.turn_on_again(name)?,
                        Some(_) => return Err(format!("Look at the files of {name} first")),
                        None => return Err(format!("There is no widget {name}")),
                    }
                }
                Some(false) => store.turn_off(name)?,
                None => {}
            }
            match asked.place {
                Some(place) => store.move_to(name, place),
                None => Ok(()),
            }
        })
        .await
    }

    /// Delete `name` with everything that it saved.
    ///
    /// # Errors
    ///
    /// It can't be deleted.
    pub async fn remove(&self, name: String) -> Result<()> {
        self.stored(move |store| store.remove(&name)).await
    }
}

fn told(widget: &Widget) -> OwnWidget {
    let folder = match &widget.folder {
        Ok(folder) => folder,
        Err(why) => {
            return OwnWidget::new(&widget.name, OwnWidgetState::Broken)
                .with_problem(Some(why.clone()));
        }
    };
    let state = match widget.stands() {
        Stands::On => OwnWidgetState::On,
        Stands::Off => OwnWidgetState::Off,
        Stands::Changed => OwnWidgetState::Changed,
        Stands::New => OwnWidgetState::New,
    };
    let manifest = &folder.manifest;
    let place = manifest.line.and(widget.kept.as_ref());
    let kept = widget.kept.as_ref();
    OwnWidget::new(&widget.name, state)
        .with_about(manifest.about.clone())
        .with_place(place.map(|kept| kept.place))
        .with_facts(facts(manifest, widget.place()))
        .with_without_messages(kept.is_some_and(|kept| kept.without_messages))
}

#[cfg(test)]
mod tests;
