//! Looking for another version of an Agent Plugin, and what differs in it.

use servo_agent_plugin_sdk::packages::{
    PackageAbout, PackageDifference, PackageFile, PackageOffer, PackagePart, PackageRun,
    PackageUpdate, PackageVariable,
};
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserSource, BrowserView, ChangedFile, Error, FileDiff,
    Page, PageAction, PageAnswer, PageChoice, PageKey, PagePart, PageQuestion, Result, Role, Sheet,
};

use super::flow::{Flow, fetching, questions, text_page, unless_closed};
use super::{heading, left_out, version};
use crate::apply::why;
use crate::fork::files::{became, counted, listed, say, sum};
use crate::text::plain;

const INSTALL: &str = "install";
const CHANGES: &str = "changes";

impl Flow<'_> {
    /// Look for another version of the one called `name`, show what differs, and install it
    /// when the person says so. `agreed` is for the approved version again, which needs no
    /// other yes.
    pub(in crate::plugin) async fn update(&self, name: &str, agreed: bool) -> Option<String> {
        match self.updated(name, agreed).await {
            Ok(said) => said,
            Err(error) => Some(why(&error)),
        }
    }

    async fn updated(&self, name: &str, agreed: bool) -> Result<Option<String>> {
        let title = format!("Update {name}");
        let up = self.services.open_page(fetching(&title, name)).await?;
        let up = up.as_ref();
        let mut latest = false;
        let (offer, difference) = loop {
            let look = self.admin.find_update(name, latest);
            match unless_closed(up, look).await? {
                None => return Ok(None),
                Some(PackageUpdate::Current) => return Ok(Some(format!("{name} is up to date"))),
                Some(PackageUpdate::Held(to)) => {
                    return Ok(Some(format!(
                        "{name} stays at {to}. Remove it and add it again to change that"
                    )));
                }
                Some(PackageUpdate::TooYoung(day)) => {
                    let question = PageQuestion::new("Look at the newer version now?")
                        .with_text(vec![PagePart::note(format!(
                            "Servo waits until {day}, so that a bad version is noticed first."
                        ))])
                        .with_choices(vec![
                            PageChoice::new("Wait"),
                            PageChoice::new("Look at it now"),
                        ]);
                    if up.ask(question).await != Some(PageAnswer::Chosen(1)) {
                        return Ok(None);
                    }
                    latest = true;
                }
                Some(PackageUpdate::Ready(offer, difference)) => break (offer, difference),
                Some(_) => {
                    let problem = "this version of Servo cannot update it";
                    return Err(Error::Other(problem.to_owned()));
                }
            }
        };
        let did = match (difference.restores, &offer.about().version) {
            (true, _) => format!("{name} has its files back"),
            (false, Some(version)) => format!("{name} is at {}", plain(version)),
            (false, None) => format!("Updated {name}"),
        };
        let known = &difference.before.variables;
        let mut new: Vec<PackageVariable> = offer.about().variables.clone();
        new.retain(|variable| !known.iter().any(|known| known.name == variable.name));
        if difference.restores {
            new.clear();
        }
        if !(agreed && difference.restores) {
            up.show(self::page(&title, offer.as_ref(), &difference));
            loop {
                match up.next().await {
                    None => return Ok(None),
                    Some(act) if act.action == INSTALL => break,
                    Some(act) if act.action == CHANGES => self.changes(&difference).await?,
                    Some(_) => {}
                }
            }
        }
        let Some(answers) = questions(up, offer.as_ref(), &new).await else {
            return Ok(None);
        };
        self.install(up, offer, answers, &title, &did).await
    }

    /// Show how each file differs until the person goes back.
    async fn changes(&self, difference: &PackageDifference) -> Result<()> {
        let files = Files(difference.files.clone());
        let page = Page::browser("Changes", files.browser(), files);
        let up = self.services.open_page(page).await?;
        while up.next().await.is_some() {}
        Ok(())
    }
}

fn page(title: &str, offer: &dyn PackageOffer, difference: &PackageDifference) -> Page {
    let install = match difference.restores {
        true => "Put its files back",
        false => "Update",
    };
    let mut actions =
        vec![PageAction::new(INSTALL, Some(PageKey::Letter('i')), install).with_key_only(true)];
    if !difference.files.is_empty() {
        let changes = PageAction::new(CHANGES, Some(PageKey::Letter('d')), "Changes");
        actions.push(changes);
    }
    text_page(title, differs(offer.about(), difference), actions)
}

/// What another version changes, with what runs outside the sandbox first.
pub(super) fn differs(after: &PackageAbout, difference: &PackageDifference) -> Vec<PagePart> {
    let before = &difference.before;
    let was = before.version.as_deref().map(plain);
    let is = after.version.as_deref().map(plain);
    let versions = match (was, is) {
        (Some(was), Some(is)) if was != is => format!("{was} → {is}"),
        _ => version(after),
    };
    let mut parts = vec![
        PagePart::heading_with(after.name.clone(), versions, Role::Prose),
        PagePart::note(format!("{}, {}", after.from, after.at)),
    ];
    if let Some(from) = &difference.moved_from {
        parts.push(heading("It came from another place before", Role::Alert));
        parts.push(PagePart::text(plain(from)));
    }
    let known = !before.is_empty() || difference.restores;
    if !known {
        parts.push(PagePart::text(""));
        parts.push(PagePart::note(
            "The installed files are not the ones you agreed to, so this is all of it.",
        ));
    }
    let own = |about: &PackageAbout| {
        let harness = about.harness.iter();
        harness.map(|it| it.line.clone()).collect::<Vec<_>>()
    };
    let mut runs = changed(&own(before), &own(after), |line: &String| {
        let note = "A plugin for Servo itself, beside each session.";
        (line.clone(), vec![note.to_owned()])
    });
    if before.harness.is_none() && after.harness.is_some() {
        runs.push(super::runs_as_you());
    }
    let others = changed(&before.runs, &after.runs, |run: &PackageRun| {
        let calls = run.command.iter().map(|command| format!("as {command}"));
        let notes: Vec<String> = run.notes.iter().cloned().chain(calls).collect();
        (run.line.clone(), notes)
    });
    runs.extend(others);
    if !runs.is_empty() && !difference.restores {
        parts.push(heading(
            "What it runs outside the sandbox changes",
            Role::Alert,
        ));
        parts.extend(runs);
    } else if known {
        parts.push(heading(
            "What it runs outside the sandbox stays the same",
            Role::Dim,
        ));
    }
    let can = |about: &PackageAbout| {
        let can = about.harness.iter().flat_map(|it| &it.can);
        can.map(|it| it.as_str()).collect::<Vec<_>>()
    };
    let can = changed(&can(before), &can(after), |it| {
        (str::to_owned(it), Vec::new())
    });
    if !can.is_empty() && !difference.restores {
        parts.push(heading(
            "What it can do in your sessions changes",
            Role::Warn,
        ));
        parts.extend(can);
    }
    if !difference.restores {
        let has = |about: &PackageAbout| {
            let named = |kind: &str, before: &str, parts: &[PackagePart]| {
                let names = parts
                    .iter()
                    .map(|part| format!("{kind} {before}{}", part.name));
                names.collect::<Vec<_>>()
            };
            let programs = about.programs.iter().map(|name| format!("program {name}"));
            let own = about.harness.clone().unwrap_or_default();
            let tools = own
                .tools
                .iter()
                .map(|it| format!("command {it} for the model"));
            let mut all: Vec<String> = tools.collect();
            all.extend(own.commands.iter().map(|it| format!("command /{it}")));
            all.extend(own.canvases.iter().map(|it| format!("canvas {it}")));
            let providers = own.providers.iter();
            all.extend(providers.map(|it| format!("provider of models {it}")));
            all.extend(own.sandboxes.iter().map(|it| format!("sandbox {it}")));
            let prompt = own.prompt.iter();
            all.extend(
                prompt.map(|it| format!("a text that the model reads: {}", plain(it.trim()))),
            );
            all.extend(named("command", "/", &about.commands));
            all.extend(named("skill", "/", &about.skills));
            all.extend(named("agent", "", &about.agents));
            all.extend(programs);
            all
        };
        let has = changed(&has(before), &has(after), |it: &String| {
            (it.clone(), Vec::new())
        });
        if !has.is_empty() {
            parts.push(heading("What you get changes", Role::User));
            parts.extend(has);
        }
    }
    let mut asks = after.clone();
    let named = |name: &str| before.variables.iter().any(|known| known.name == name);
    asks.variables.retain(|variable| !named(&variable.name));
    if difference.restores {
        asks.variables.clear();
    }
    if !asks.variables.is_empty() || !asks.npm.is_empty() {
        parts.push(heading("Asks for", Role::Warn));
        for variable in &asks.variables {
            let given = super::given(variable);
            parts.push(PagePart::field(variable.name.clone(), given));
        }
        if !asks.npm.is_empty() {
            parts.push(PagePart::field("npm packages", asks.npm.join(", ")));
        }
    }
    if !difference.files.is_empty() {
        let files: Vec<ChangedFile> = files(&difference.files);
        parts.push(PagePart::heading_of(counted(files.len()), sum(&files)));
        parts.extend(listed(&files, &[]));
    }
    let mut skipped = after.skipped.clone();
    skipped.retain(|skipped| !before.skipped.contains(skipped));
    parts.extend(left_out(&skipped));
    parts
}

fn files(files: &[PackageFile]) -> Vec<ChangedFile> {
    files.iter().map(|file| file.file.clone()).collect()
}

/// The entries of `old` that are gone and those of `new` that came, each with its sign.
fn changed<T: PartialEq>(
    old: &[T],
    new: &[T],
    says: impl Fn(&T) -> (String, Vec<String>),
) -> Vec<PagePart> {
    let only = |sign: &str, tone: Role, these: &[T], others: &[T]| {
        let these = these.iter().filter(|it| !others.contains(it));
        let parts = these.flat_map(|it| {
            let (line, notes) = says(it);
            let line = PagePart::Field {
                name: sign.to_owned(),
                value: line,
                tone,
            };
            let notes = notes.into_iter().map(|note| PagePart::Field {
                name: String::new(),
                value: note,
                tone: Role::Dim,
            });
            std::iter::once(line).chain(notes).collect::<Vec<_>>()
        });
        parts.collect::<Vec<_>>()
    };
    [
        only("-", Role::Alert, old, new),
        only("+", Role::User, new, old),
    ]
    .concat()
}

/// The files that differ, a row each.
struct Files(Vec<PackageFile>);

impl Files {
    fn browser(&self) -> Browser {
        let rows = self.0.iter().map(|file| {
            let (_, sign, tone) = became(file.file.status);
            BrowserRow::new(
                plain(&file.file.path),
                BrowserCell::new(sign, tone),
                vec![0],
            )
            .with_id(file.file.path.clone())
        });
        Browser::new(
            vec![BrowserView::new("Files", Vec::new())],
            Vec::new(),
            rows.collect(),
        )
    }
}

impl BrowserSource for Files {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some(PackageFile { file, diff, .. }) = self.0.get(row) else {
            return Vec::new();
        };
        let (what, _, _) = became(file.status);
        let head = match file.counts {
            Some(counts) => PagePart::heading_of(what, counts),
            None => PagePart::heading(what),
        };
        let lines = match diff {
            None => PagePart::note("Too many files differ to compare the lines of this one."),
            Some(FileDiff::Hunks { hunks }) if hunks.is_empty() => {
                PagePart::note("None of its lines differ.")
            }
            Some(diff) => PagePart::Diff {
                path: file.path.clone(),
                diff: diff.clone(),
                file: None,
            },
        };
        vec![head, lines]
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let rows = self.0.iter().enumerate();
        let rows = rows.filter(|(_, file)| say(std::slice::from_ref(&file.file), &text));
        rows.map(|(at, _)| at).collect()
    }
}
