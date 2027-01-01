//! The page that a widget shows, and the list of all widgets.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use servo_agent_plugin_sdk::protocol::QuestionLine;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserSource, BrowserView, FrontendServices, NoticeKind,
    OpenPage, Page, PageAct, PageAction, PageAnswer, PageChoice, PageKey, PagePart, PageQuestion,
    PromptAdornmentSpan, Result, Role, SessionHandle, SessionId, Sheet as Behind, WidgetPiece,
    WidgetPlace, WidgetPress, WidgetRow,
};
use tokio::time::MissedTickBehavior;

use crate::ask::{facts, runs};
use crate::hub::{Failed, Hub, apart};
use crate::rows::Sheet;
use crate::store::{Stands, Widget};

/// How often a page is drawn again while it is up.
const REFRESH: Duration = Duration::from_millis(250);

const PRESS: &str = "press";
const TOGGLE: &str = "toggle";
const MOVE: &str = "move";
const REMOVE: &str = "remove";

type Clean = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// A row of a widget in colors, for a page.
fn spans(row: &WidgetRow, clean: &Clean) -> Vec<PromptAdornmentSpan> {
    let spans = row.iter().map(|piece| {
        let (text, role) = drawn(piece);
        PromptAdornmentSpan::new(clean(&text), role)
    });
    spans.collect()
}

fn drawn(piece: &WidgetPiece) -> (String, Role) {
    let role = |color: &Option<servo_agent_plugin_sdk::WidgetColor>| {
        color.map_or(Role::Prose, servo_agent_plugin_sdk::WidgetColor::role)
    };
    match piece {
        WidgetPiece::Text { text, color } => (text.clone(), role(color)),
        WidgetPiece::Bar {
            permille,
            width,
            color,
        } => {
            let full = usize::from(*width) * usize::from(*permille) / 1000;
            let left = usize::from(*width) - full;
            let bar = format!("{}{}", "█".repeat(full), "░".repeat(left));
            (bar, role(color))
        }
        WidgetPiece::Spinner { color } => ("◌".to_owned(), role(color)),
        WidgetPiece::Button { label, .. } => (format!("[{label}]"), Role::Accent),
        _ => (String::new(), Role::Prose),
    }
}

/// What is behind the rows of a widget's page.
struct Behinds {
    rows: Vec<(String, Vec<PagePart>)>,
}

impl BrowserSource for Behinds {
    fn read(&self, row: usize, _: Behind) -> Vec<PagePart> {
        self.rows
            .get(row)
            .map_or_else(Vec::new, |row| row.1.clone())
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let rows = self.rows.iter().enumerate();
        let has = rows.filter(|(_, row)| row.0.to_lowercase().contains(&text));
        has.map(|(at, _)| at).collect()
    }
}

/// The page `title` of `widget` with `sheet` on it.
fn sheet_page(widget: &str, title: &str, sheet: &Sheet, clean: &Clean) -> Page {
    let mut behinds = Vec::new();
    let rows = sheet.rows.iter().map(|row| {
        let mut pieces = row.row.iter().map(drawn);
        let (text, role) = pieces.next().unwrap_or((String::new(), Role::Prose));
        let cells = pieces.map(|(text, role)| BrowserCell::new(clean(text.trim()), role));
        let mut actions = Vec::new();
        if let Some((label, _)) = &row.button {
            actions.push(PageAction::new(PRESS, Some(PageKey::Enter), clean(label)));
        }
        let said = crate::rows::plain(&row.row);
        let detail = row
            .detail
            .iter()
            .map(|row| PagePart::spans(spans(row, clean)));
        behinds.push((said, detail.collect()));
        BrowserRow::new(clean(text.trim()), BrowserCell::default(), vec![0])
            .with_id(row.id.clone())
            .with_tone((role != Role::Prose).then_some(role))
            .with_cells(cells.filter(|cell| !cell.text.is_empty()).collect())
            .with_actions(actions)
    });
    let rows: Vec<BrowserRow> = rows.collect();
    let empty = vec![PagePart::note(match sheet.summary.is_empty() {
        true => "Nothing to show yet.".to_owned(),
        false => clean(&sheet.summary),
    })];
    // Whose it is, always in the same place.
    let mut told = format!("{widget}, a widget");
    if !sheet.summary.is_empty() && !rows.is_empty() {
        told = format!("{} · {told}", clean(&sheet.summary));
    }
    let facts = vec![BrowserCell::new(told, Role::Dim)];
    let browser = Browser::new(vec![BrowserView::new("", vec![0])], Vec::new(), rows)
        .with_empty(empty)
        .with_facts(facts);
    Page::browser(clean(title), browser, Behinds { rows: behinds })
}

/// Have the page of `widget` up until the owner closes it or takes a button that fills the
/// message field.
pub(crate) async fn show(
    hub: &Arc<Hub>,
    widget: &str,
    title: &str,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
) -> Result<()> {
    let id = session.id();
    let clean: Clean = {
        let session = Arc::clone(session);
        Arc::new(move |text: &str| session.redact_text(text))
    };
    let now = || hub.shows(&id, widget).unwrap_or_default().page;
    let mut sheet = now();
    let page = services.open_page(sheet_page(widget, title, &sheet, &clean));
    let page = page.await?;
    let mut tick = tokio::time::interval(REFRESH);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let act = tokio::select! {
            act = page.next() => act,
            _ = tick.tick() => {
                let new = now();
                if new != sheet {
                    sheet = new;
                    page.show(sheet_page(widget, title, &sheet, &clean));
                }
                continue;
            }
        };
        let Some(act) = act else { return Ok(()) };
        let row = sheet
            .rows
            .iter()
            .find(|row| Some(row.id.as_str()) == act.row());
        let fill = match row.and_then(|row| row.button.as_ref()) {
            Some((_, WidgetPress::Fill { text })) => Some(text.clone()),
            Some((_, WidgetPress::Press { id: button })) => {
                let asked = hub.ask(&id, widget, "press", json!({"id": button})).await;
                match asked {
                    Ok(answer) => {
                        if let Some(text) = answer.text {
                            page.say(&clean(&text));
                        }
                        answer.fill
                    }
                    Err(why) => {
                        page.say(&clean(&why));
                        None
                    }
                }
            }
            _ => None,
        };
        if let Some(fill) = fill {
            drop(page);
            return services.paste_prompt(&clean(&fill));
        }
    }
}

/// The list as it is now.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    widgets: Vec<Widget>,
    failed: std::collections::HashMap<String, Failed>,
}

impl Look {
    async fn read(hub: &Arc<Hub>, session: &SessionId) -> std::result::Result<Self, String> {
        let store = hub.store()?;
        let widgets = apart(move || store.all()).await?;
        Ok(Self {
            widgets,
            failed: hub.failed(session),
        })
    }

    fn fails(&self, widget: &Widget) -> Option<&Failed> {
        let failed = self.failed.get(&widget.name)?;
        (widget.stands() == Stands::On && failed.is_off()).then_some(failed)
    }

    fn row(&self, widget: &Widget) -> BrowserRow {
        let about = widget.folder.as_ref().ok();
        let about = about.map(|folder| folder.manifest.about.clone());
        let stands = widget.stands();
        let (mark, says) = match (&widget.folder, stands.clone(), self.fails(widget)) {
            (Err(_), ..) => (("✕", Role::Alert), ("Its files can't be used", Role::Alert)),
            (_, _, Some(_)) => (("✕", Role::Alert), ("Off, it failed 3 times", Role::Alert)),
            (_, Stands::On, _) => (("●", Role::User), ("", Role::Dim)),
            (_, Stands::Changed, _) => (("▲", Role::Warn), ("Off, its files changed", Role::Warn)),
            _ => (("○", Role::Dim), ("Off", Role::Dim)),
        };
        let says = match says.0 {
            "" => BrowserCell::new(about.unwrap_or_default(), Role::Dim),
            text => BrowserCell::new(text, says.1),
        };
        let mut actions = Vec::new();
        if widget.folder.is_ok() {
            let toggle = match stands {
                Stands::On => "Turn off",
                _ => "Turn on",
            };
            actions.push(PageAction::new(TOGGLE, Some(PageKey::Letter(' ')), toggle));
            let has_line = widget
                .folder
                .as_ref()
                .is_ok_and(|it| it.manifest.line.is_some());
            if has_line && widget.kept.is_some() {
                actions.push(PageAction::new(MOVE, Some(PageKey::Letter('m')), "Move"));
            }
        }
        actions.push(PageAction::new(
            REMOVE,
            Some(PageKey::Letter('x')),
            "Remove",
        ));
        BrowserRow::new(&widget.name, BrowserCell::new(mark.0, mark.1), vec![0])
            .with_id(widget.name.clone())
            .with_cells(vec![says])
            .with_actions(actions)
    }

    fn behind(&self, widget: &Widget) -> Vec<PagePart> {
        let folder = match &widget.folder {
            Ok(folder) => folder,
            Err(why) => return vec![PagePart::text(why.clone())],
        };
        let manifest = &folder.manifest;
        let mut parts = vec![PagePart::text(match widget.stands() {
            Stands::Changed => format!(
                "{}. Its files changed after you turned it on.",
                manifest.about.trim_end_matches('.')
            ),
            _ => format!("{}.", manifest.about.trim_end_matches('.')),
        })];
        if let Some(failed) = self.fails(widget) {
            let why = PromptAdornmentSpan::new(format!("It {}", failed.why), Role::Alert);
            parts.push(PagePart::text(""));
            parts.push(PagePart::spans(vec![why]));
        }
        parts.push(PagePart::text(""));
        for line in facts(manifest, widget.place()) {
            if let QuestionLine::Field { name, value, .. } = line {
                parts.push(PagePart::field(name, value));
            }
        }
        if widget
            .kept
            .as_ref()
            .is_some_and(|kept| kept.without_messages)
        {
            parts.push(PagePart::text(""));
            parts.push(PagePart::note(
                "You turned it on without your messages and what commands print.",
            ));
        }
        parts
    }

    fn page(&self) -> Page {
        let on = self.widgets.iter();
        let on = on.filter(|it| it.stands() == Stands::On && self.fails(it).is_none());
        let count = match self.widgets.len() {
            0 => Vec::new(),
            all => vec![BrowserCell::new(
                format!("{} on, {all} in all", on.count()),
                Role::Dim,
            )],
        };
        let rows = self.widgets.iter().map(|widget| self.row(widget));
        let browser = Browser::new(
            vec![BrowserView::new("", vec![0])],
            Vec::new(),
            rows.collect(),
        );
        let new = |what: &str| {
            PagePart::spans(vec![
                PromptAdornmentSpan::new("  /widgets new ", Role::Accent),
                PromptAdornmentSpan::new(what, Role::Prose),
            ])
        };
        let empty = vec![
            PagePart::text("You have no widgets yet."),
            PagePart::text(""),
            PagePart::note(
                "A widget adds something small of your own to Servo. Say what you want to see:",
            ),
            PagePart::text(""),
            new("what this week cost"),
            new("the checks of my pull request, above the message field"),
            new("a page with what the last turn changed"),
        ];
        let source = Behinds {
            rows: self
                .widgets
                .iter()
                .map(|widget| {
                    let runs = widget.folder.as_ref().ok().map(|it| runs(&it.manifest));
                    let said = format!("{} {}", widget.name, runs.unwrap_or_default());
                    (said, self.behind(widget))
                })
                .collect(),
        };
        Page::browser(
            "Widgets",
            browser.with_empty(empty).with_facts(count),
            source,
        )
    }

    /// The list in words, for a surface without pages.
    fn text(&self) -> String {
        if self.widgets.is_empty() {
            return "You have no widgets yet. `/widgets new` makes one".to_owned();
        }
        let lines = self.widgets.iter().map(|widget| {
            let row = self.row(widget);
            format!("- `{}` {}", widget.name, row.cells[0].text)
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

/// Have the list up until the owner closes it. Gives back the widget that they want on and
/// have to be asked about first.
pub(crate) async fn list(
    hub: &Arc<Hub>,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
) -> Result<Option<Widget>> {
    let id = session.id();
    let mut look = match Look::read(hub, &id).await {
        Ok(look) => look,
        Err(why) => {
            services.notice(NoticeKind::Feedback, &session.redact_text(&why));
            return Ok(None);
        }
    };
    let Ok(page) = services.open_page(look.page()).await else {
        services.print(&look.text());
        return Ok(None);
    };
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.reset();
    loop {
        let act = tokio::select! {
            act = page.next() => act,
            _ = tick.tick() => {
                refresh(hub, &id, &*page, &mut look).await;
                continue;
            }
        };
        let Some(act) = act else { return Ok(None) };
        let widget = look
            .widgets
            .iter()
            .find(|it| Some(it.name.as_str()) == act.row());
        let Some(widget) = widget.cloned() else {
            continue;
        };
        let said = match do_act(hub, &*page, &act, &widget).await {
            Done::Ask => return Ok(Some(widget)),
            Done::Said(said) => Some(said),
            Done::Nothing => None,
        };
        hub.look_again();
        refresh(hub, &id, &*page, &mut look).await;
        if let Some(said) = said {
            page.say(&session.redact_text(&said));
        }
    }
}

async fn refresh(hub: &Arc<Hub>, session: &SessionId, page: &dyn OpenPage, look: &mut Look) {
    // What is up stays when it cannot be read.
    if let Ok(now) = Look::read(hub, session).await
        && now != *look
    {
        page.show(now.page());
        *look = now;
    }
}

enum Done {
    /// The owner has to say yes to its files first.
    Ask,
    Said(String),
    Nothing,
}

async fn do_act(hub: &Arc<Hub>, page: &dyn OpenPage, act: &PageAct, widget: &Widget) -> Done {
    let store = match hub.store() {
        Ok(store) => store,
        Err(why) => return Done::Said(why),
    };
    let name = widget.name.clone();
    let done = match act.action.as_str() {
        TOGGLE => match widget.stands() {
            Stands::On => apart(move || store.turn_off(&name)).await,
            Stands::Off => apart(move || store.turn_on_again(&name)).await,
            Stands::New | Stands::Changed => match store.has_room(&name) {
                Ok(()) => return Done::Ask,
                Err(why) => Err(why),
            },
        },
        MOVE => {
            let now = widget.place();
            let choices = WidgetPlace::ALL.map(|place| {
                let note = if place == now { "now" } else { "" };
                PageChoice::new(place.label()).with_note(note.to_owned())
            });
            let start = WidgetPlace::ALL.iter().position(|place| *place == now);
            let question = PageQuestion::new(format!("Where should {name} stand?"))
                .with_choices(choices.to_vec())
                .with_start(start.unwrap_or(0));
            let Some(PageAnswer::Chosen(at)) = page.ask(question).await else {
                return Done::Nothing;
            };
            let Some(place) = WidgetPlace::ALL.get(at).copied() else {
                return Done::Nothing;
            };
            apart(move || store.move_to(&name, place)).await
        }
        REMOVE => {
            let question = PageQuestion::new(format!("Remove {name} and what it saved?"))
                .with_choices(vec![PageChoice::new("Keep"), PageChoice::new("Remove")]);
            match page.ask(question).await {
                Some(PageAnswer::Chosen(1)) => apart(move || store.remove(&name)).await,
                _ => return Done::Nothing,
            }
        }
        _ => return Done::Nothing,
    };
    match done {
        Ok(()) => Done::Nothing,
        Err(why) => Done::Said(why),
    }
}
