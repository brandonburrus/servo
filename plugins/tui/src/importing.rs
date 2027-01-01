//! The list of what there is to bring from other tools, with a tick before each row that can
//! be.

use std::sync::Arc;

use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{
    Error, FrontendServices as _, ImportAdmin, ImportOffer, ImportReport, ImportState, ImportWhole,
    Page, PagePart, Result, joined,
};

use crate::form::{Answer, Choice, Tick};
use crate::setup::{Gone, Step, text_of};
use crate::surface::Shared;

const TITLE: &str = "Import";

/// The rows that a person left ticked, which nothing has brought yet.
pub(crate) struct Chosen {
    offer: Arc<dyn ImportOffer>,
    rows: Vec<usize>,
}

fn choice(row: &servo_agent_plugin_sdk::ImportRow, first: bool, tick: Tick) -> Choice {
    let mut choice = Choice::new(&row.name)
        .note(&row.note)
        .tick(tick)
        .one_of(row.one_of.clone());
    if first {
        choice = choice.under(&row.under);
    }
    if let Some(warning) = &row.warning {
        choice = choice.detail("", format!("▲ {warning}"), Role::Warn);
    }
    for said in &row.details {
        choice = choice.detail("", said, Role::Dim);
    }
    match &row.whole {
        Some(ImportWhole::Changes(_)) => choice.reads("See the changes"),
        Some(_) => choice.reads("Read all"),
        None => choice,
    }
}

/// Why nothing can be brought here.
pub(crate) fn refused() -> Error {
    Error::Invalid("this surface cannot bring a setup from other tools".to_owned())
}

/// What the look at the other tools came to.
enum Look {
    /// There is nothing to choose, and this is what to say of it.
    Nothing(String),
    Chosen(Chosen),
}

impl Shared {
    /// Let the person tick what `offer` has. Nothing is written.
    async fn ticked(&self, path: &[&str], offer: &Arc<dyn ImportOffer>) -> Step<Vec<usize>> {
        let mut ticked: Vec<usize> = offer
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, row)| row.state == ImportState::Ticked)
            .map(|(at, _)| at)
            .collect();
        let mut at = 0;
        loop {
            let mut under = None;
            let rows = offer.rows().iter().enumerate().map(|(index, row)| {
                let tick = match row.state {
                    ImportState::Works => Tick::Done,
                    ImportState::Ticked | ImportState::Unticked => match ticked.contains(&index) {
                        true => Tick::On,
                        false => Tick::Off,
                    },
                    _ => Tick::Never,
                };
                let first = under.replace(&row.under) != Some(&row.under);
                choice(row, first, tick)
            });
            let rows = rows.collect();
            let mut form = self.form(path);
            if let Some(said) = offer.said() {
                form = form.say(said);
            }
            form = form
                .hint("Nothing is written before you press Enter, and their files never change.")
                .rows(rows)
                .at(at)
                .verb("Bring");
            let asked = Arc::clone(offer);
            form = form.warns(Arc::new(move |rows| asked.warning(rows)));
            match self.step(form).await? {
                Answer::Ticked(rows) => return Ok(rows),
                Answer::Read(row, on) => {
                    (at, ticked) = (row, on);
                    let row = &offer.rows()[row];
                    let part = match &row.whole {
                        Some(ImportWhole::Changes(diff)) => PagePart::code(diff, "diff"),
                        Some(ImportWhole::Text(text)) => PagePart::Text {
                            text: text.clone(),
                            marker: None,
                            language: None,
                        },
                        _ => continue,
                    };
                    let title = format!("{} of {}", row.name, row.under);
                    // A page that cannot be shown leaves the list as it was.
                    let _ = self.page(Page::parts(title, vec![part])).await;
                }
                _ => {}
            }
        }
    }

    /// Look at what there is, and let the person choose.
    async fn choosing(
        &self,
        path: &[&str],
        admin: &dyn ImportAdmin,
        only: Option<&str>,
    ) -> Step<Result<Look>> {
        let looking = "Looking at what your other tools have…";
        let offer = match self.while_working(path, looking, admin.look(only)).await? {
            Ok(offer) => offer,
            Err(error) => return Ok(Err(error)),
        };
        if offer.rows().is_empty() {
            let said = offer.said();
            let said = said.unwrap_or_else(|| "There is nothing to bring.".to_owned());
            return Ok(Ok(Look::Nothing(said)));
        }
        let rows = self.ticked(path, &offer).await?;
        Ok(Ok(Look::Chosen(Chosen { offer, rows })))
    }

    /// The whole of `/import`. `None` when the person left it, and a text when there was
    /// nothing to choose.
    pub(crate) async fn import(
        &self,
        admin: &dyn ImportAdmin,
        only: Option<&str>,
    ) -> Result<Option<std::result::Result<ImportReport, String>>> {
        let chosen = match self.choosing(&[TITLE], admin, only).await {
            Ok(chosen) => chosen?,
            Err(_) => return Ok(None),
        };
        match chosen {
            Look::Nothing(said) => Ok(Some(Err(said))),
            Look::Chosen(chosen) => {
                let report = self.brought(&[TITLE], &chosen).await?;
                Ok(Some(Ok(report)))
            }
        }
    }

    /// The whole of `servo import`, which has no session to say anything in: what came of it
    /// is printed once the terminal is the person's again.
    pub(crate) async fn import_alone(&self, only: Option<&str>) -> Result<()> {
        let admin = self.imports().ok_or_else(refused)?;
        let said = match self.import(&*admin, only).await? {
            Some(Ok(report)) => Some(report.text()),
            Some(Err(nothing)) => Some(nothing),
            None => None,
        };
        self.app().last_words = said;
        Ok(())
    }

    /// Write what was chosen. It is seen through even when the person has enough of it.
    pub(crate) async fn brought(&self, path: &[&str], chosen: &Chosen) -> Result<ImportReport> {
        let writes = chosen.offer.bring(&chosen.rows);
        self.seen_through(path, "Copying what you chose…", writes)
            .await
    }

    /// Offer the setups of `tools` in the first setup of Servo. `None` is not now.
    pub(crate) async fn offered(
        &self,
        path: &[&str],
        admin: &dyn ImportAdmin,
        tools: &[String],
    ) -> Step<Option<Chosen>> {
        let mut problem = None;
        loop {
            let which = match tools {
                [one, two, rest @ ..] if rest.len() > 1 => {
                    format!("{one}, {two} and {} more", rest.len())
                }
                tools => joined(tools),
            };
            let (folders, them, files) = match tools.len() {
                1 => ("the folder", "it", "its"),
                _ => ("the folders", "them", "their"),
            };
            let mut form = self
                .form(path)
                .say(format!("Bring your setup from {which}?"))
                .hint(format!(
                    "Servo found {folders} of {}, and has not read {them}. You choose what is \
                     copied, and {files} files stay as they are.",
                    joined(tools)
                ));
            if let Some(problem) = problem.take() {
                form = form.alert(problem);
            }
            let form = form
                .rows(vec![
                    Choice::new("Choose what to bring"),
                    Choice::new("Not now").note("/import does it later"),
                ])
                .verb("Choose")
                .leaves("Not now");
            match self.step(form).await {
                Ok(Answer::Row(0)) => {}
                Ok(_) | Err(Gone::Back) => return Ok(None),
                Err(Gone::Leave) => return Err(Gone::Leave),
            }
            let list = [path, &[TITLE]].concat();
            match self.choosing(&list, admin, None).await {
                Ok(Ok(Look::Chosen(chosen))) => return Ok(Some(chosen)),
                // The folders have nothing in them that Servo knows.
                Ok(Ok(Look::Nothing(said))) => problem = Some(said),
                Ok(Err(error)) => problem = Some(text_of(&error)),
                Err(Gone::Back) => {}
                Err(Gone::Leave) => return Err(Gone::Leave),
            }
        }
    }
}

#[cfg(test)]
mod tests;
