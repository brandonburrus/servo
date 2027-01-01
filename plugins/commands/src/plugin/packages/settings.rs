//! The settings of one Agent Plugin: when it updates, and what its programs may read.

use servo_agent_plugin_sdk::packages::{
    PackageGrant, PackageListing, PackageSetting, PackageVariable,
};
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    OpenPage, Page, PageAction, PageAnswer, PageChoice, PageField, PageKey, PagePart, PageQuestion,
    Result, Role, Sheet,
};

use super::flow::Flow;
use super::source;
use crate::apply::why;
use crate::text::many;

const CHANGE: &str = "change";
/// The longest wait that the config takes.
const MOST_DAYS: u16 = 365;

/// One row of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Label(&'static str),
    ByItself(bool),
    Wait(u16),
    Variable(PackageVariable),
}

impl Row {
    fn name(&self) -> &str {
        match self {
            Self::Label(name) => name,
            Self::ByItself(_) => "Update by itself",
            Self::Wait(_) => "Wait first",
            Self::Variable(variable) => &variable.name,
        }
    }

    fn value(&self) -> String {
        match self {
            Self::Label(_) => String::new(),
            Self::ByItself(on) => if *on { "yes" } else { "no" }.to_owned(),
            Self::Wait(days) => many(usize::from(*days), "day"),
            Self::Variable(variable) => match &variable.given {
                None => "not given".to_owned(),
                Some(given) => source(given),
            },
        }
    }

    fn about(&self) -> &'static str {
        match self {
            Self::Label(_) => "",
            Self::ByItself(_) => {
                "Servo looks once a day and installs a new version. It still asks you when what \
                 the plugin runs outside the sandbox has changed."
            }
            Self::Wait(_) => {
                "A new version is only taken once Servo has known it this long, so that a bad \
                 one is noticed first."
            }
            Self::Variable(_) => {
                "A server of this plugin asks for it. Your other variables stay hidden from it."
            }
        }
    }
}

#[derive(Clone)]
struct Rows(Vec<Row>);

impl Rows {
    fn new(package: &PackageListing) -> Self {
        let mut rows = Vec::new();
        if package.follows {
            rows.extend([
                Row::Label("Updates"),
                Row::ByItself(package.updates_by_itself),
                Row::Wait(package.wait_days),
            ]);
        }
        let variables = &package.about.variables;
        if !variables.is_empty() {
            rows.push(Row::Label("What its programs may read"));
            rows.extend(variables.iter().cloned().map(Row::Variable));
        }
        Self(rows)
    }

    fn browser(&self, package: &PackageListing) -> Browser {
        let mut label = None;
        let rows = self.0.iter().enumerate().map(|(at, row)| {
            let shown = BrowserRow::new(row.name(), BrowserCell::default(), vec![0]);
            if let Row::Label(_) = row {
                label = Some(at);
                return shown
                    .with_kind(BrowserRowKind::Label)
                    .with_sheets(Vec::new());
            }
            let change = PageAction::new(CHANGE, Some(PageKey::Enter), "Change");
            shown
                .with_id(row.name().to_owned())
                .with_cells(vec![BrowserCell::new(row.value(), Role::Dim)])
                .with_actions(vec![change])
                .with_under(label)
        });
        let rows = rows.collect();
        let why = match package.about.at.is_empty() {
            true => "It was copied from a folder, so it does not update by itself.",
            false => "It is held to one version, so it does not update.",
        };
        Browser::new(
            vec![BrowserView::new("Settings", vec![0])],
            vec![BrowserColumn::new("Value")],
            rows,
        )
        .with_empty(vec![
            PagePart::text("Nothing to set."),
            PagePart::text(""),
            PagePart::note(why),
        ])
    }
}

impl BrowserSource for Rows {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some(row) = self.0.get(row) else {
            return Vec::new();
        };
        vec![
            PagePart::text(row.about()),
            PagePart::text(""),
            PagePart::field("Now", row.value()),
        ]
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let rows = self.0.iter().enumerate();
        let rows = rows.filter(|(_, row)| {
            !matches!(row, Row::Label(_)) && row.name().to_lowercase().contains(&text)
        });
        rows.map(|(at, _)| at).collect()
    }
}

impl Flow<'_> {
    /// Show the settings of `package`, and change them until the person closes the page.
    pub(in crate::plugin) async fn settings(&self, package: &PackageListing) -> Result<()> {
        let mut package = package.clone();
        let name = package.about.name.clone();
        let page = |package: &PackageListing| {
            let rows = Rows::new(package);
            Page::browser(format!("Settings of {name}"), rows.browser(package), rows)
        };
        let up = self.services.open_page(page(&package)).await?;
        while let Some(act) = up.next().await {
            let rows = Rows::new(&package).0;
            let row = rows.iter().find(|row| act.row() == Some(row.name()));
            let Some(setting) = (match row {
                Some(row) => ask(up.as_ref(), row).await,
                None => None,
            }) else {
                continue;
            };
            let says = match setting {
                // Only what a program may read matters to a session that runs.
                PackageSetting::Variable { .. } => self.set(&name, setting, "Saved").await,
                setting => match self.admin.change_package(&name, setting).await {
                    Ok(()) => "Saved".to_owned(),
                    Err(error) => why(&error),
                },
            };
            let packages = self.admin.packages().await?;
            let Some(now) = packages.into_iter().find(|it| it.about.name == name) else {
                return Ok(());
            };
            package = now;
            up.show(page(&package));
            up.say(&says);
        }
        Ok(())
    }
}

/// What `row` is to be, or `None` when the person went back.
async fn ask(up: &dyn OpenPage, row: &Row) -> Option<PackageSetting> {
    match row {
        Row::Label(_) => None,
        Row::ByItself(on) => Some(PackageSetting::UpdatesByItself(!on)),
        Row::Wait(days) => {
            let question = |typed: String, error| {
                PageQuestion::new("Days to wait")
                    .with_text(vec![PagePart::note("0 takes a new version at once.")])
                    .with_field(Some(PageField::new(typed)))
                    .with_error(error)
            };
            let taken = |text: &str| {
                let days = text.trim().parse::<u16>().ok();
                let days = days.filter(|days| *days <= MOST_DAYS);
                days.ok_or_else(|| format!("Write a number of days from 0 to {MOST_DAYS}"))
            };
            let days = typed(up, days.to_string(), question, taken).await?;
            Some(PackageSetting::WaitDays(days))
        }
        Row::Variable(variable) => {
            let name = &variable.name;
            let start = match &variable.given {
                Some(PackageGrant::Environment(_)) => 1,
                Some(PackageGrant::Secret(_)) => 2,
                _ => 0,
            };
            let environment = match variable.in_environment {
                true => "It is set there now",
                false => "It is not set there now",
            };
            let question = PageQuestion::new(name.clone())
                .with_text(vec![PagePart::note("Where does its value come from?")])
                .with_choices(vec![
                    PageChoice::new("Nowhere, keep it hidden"),
                    PageChoice::new("Your environment").with_note(environment.to_owned()),
                    PageChoice::new("A stored secret"),
                ])
                .with_start(start);
            let given = match up.ask(question).await? {
                PageAnswer::Chosen(0) => None,
                PageAnswer::Chosen(1) => Some(PackageGrant::Environment(name.clone())),
                PageAnswer::Chosen(2) => {
                    let question = |typed: String, error| {
                        PageQuestion::new("Name of the secret")
                            .with_text(vec![PagePart::note(
                                "Store one with servo secret set <name>.",
                            )])
                            .with_field(Some(PageField::new(typed)))
                            .with_error(error)
                    };
                    let taken = |text: &str| match text.trim() {
                        "" => Err("Write its name".to_owned()),
                        name => Ok(name.to_owned()),
                    };
                    let known = match &variable.given {
                        Some(PackageGrant::Secret(name)) => name.clone(),
                        _ => String::new(),
                    };
                    Some(PackageGrant::Secret(
                        typed(up, known, question, taken).await?,
                    ))
                }
                _ => return None,
            };
            Some(PackageSetting::Variable {
                name: name.clone(),
                from: given,
            })
        }
    }
}

/// Ask until what was typed is `taken`, or the person goes back.
async fn typed<T>(
    up: &dyn OpenPage,
    mut held: String,
    question: impl Fn(String, Option<String>) -> PageQuestion,
    taken: impl Fn(&str) -> std::result::Result<T, String>,
) -> Option<T> {
    let mut error = None;
    loop {
        let PageAnswer::Typed(text) = up.ask(question(held, error.take())).await? else {
            return None;
        };
        match taken(&text) {
            Ok(taken) => return Some(taken),
            Err(refused) => error = Some(refused),
        }
        held = text;
    }
}
