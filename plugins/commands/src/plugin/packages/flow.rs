//! Adding, turning on and off, and removing Agent Plugins, one page or question after the
//! other.

use std::future::Future;
use std::sync::Arc;

use servo_agent_sdk::packages::{
    ListedPackage, PackageAdmin, PackageAnswers, PackageFound, PackageInside, PackageListing,
    PackageOffer, PackageSetting, PackageShelf, PackageState, PackageVariable,
};
use servo_agent_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, BrowserView, ConfigApply,
    Error, FrontendServices, OpenPage, Page, PageAction, PageAnswer, PageChoice, PageField,
    PageKey, PagePart, PageQuestion, Result, Role, SessionHandle, Sheet,
};

use super::{asked, inside, named, proposed, says};
use crate::apply::{apply, kept, why};
use crate::plugin::page::WIDE;
use crate::text::{many, padded, plain};

const INSTALL: &str = "install";
const OPEN: &str = "open";

/// What the pages of Agent Plugins work with.
pub(in crate::plugin) struct Flow<'a> {
    pub(in crate::plugin) services: &'a dyn FrontendServices,
    pub(in crate::plugin) admin: Arc<dyn PackageAdmin>,
    pub(in crate::plugin) session: &'a Arc<dyn SessionHandle>,
}

/// A page of text, with what can be done on it.
pub(super) fn text_page(title: &str, parts: Vec<PagePart>, actions: Vec<PageAction>) -> Page {
    struct Nothing;
    impl BrowserSource for Nothing {
        fn read(&self, _: usize, _: Sheet) -> Vec<PagePart> {
            Vec::new()
        }
        fn find(&self, _: &str) -> Vec<usize> {
            Vec::new()
        }
    }
    let views = vec![BrowserView::new(title, Vec::new())];
    let browser = Browser::new(views, Vec::new(), Vec::new())
        .with_actions(actions)
        .with_empty(parts);
    Page::browser(title, browser, Nothing)
}

/// The page while something is fetched.
pub(super) fn fetching(title: &str, what: &str) -> Page {
    let parts = vec![
        PagePart::text(format!("Fetching {}", plain(what))),
        PagePart::note("Nothing in it runs."),
    ];
    text_page(title, parts, Vec::new())
}

/// Wait for `work`, unless the person closes the page first.
pub(super) async fn unless_closed<T>(
    up: &dyn OpenPage,
    work: impl Future<Output = Result<T>>,
) -> Result<Option<T>> {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done.map(Some),
            act = up.next() => if act.is_none() {
                return Ok(None);
            },
        }
    }
}

impl Flow<'_> {
    /// Bring what was written to the session, and answer what there is to say of `did`.
    pub(super) async fn reach(&self, did: &str) -> String {
        match apply(self.services, self.session, ConfigApply::Reload).await {
            Ok(reached) => format!("{did}{}", reached.tail()),
            Err(error) => kept(did, &error),
        }
    }

    pub(super) async fn set(&self, name: &str, setting: PackageSetting, did: &str) -> String {
        match self.write(name, setting, did).await {
            Ok(said) => said,
            Err(error) => why(&error),
        }
    }

    async fn write(&self, name: &str, setting: PackageSetting, did: &str) -> Result<String> {
        self.admin.change_package(name, setting).await?;
        Ok(self.reach(did).await)
    }

    /// Turn one on, or off after asking, or put back its files. `None` when nothing came of
    /// it.
    pub(in crate::plugin) async fn turn(
        &self,
        up: &dyn OpenPage,
        package: &PackageListing,
    ) -> Option<String> {
        let name = &package.about.name;
        match package.state {
            PackageState::Changed => {
                let question = PageQuestion::new(format!("Put back the files of {name}?"))
                    .with_text(vec![PagePart::note(
                        "Servo gets the version you agreed to. What was changed in its folder \
                         is lost.",
                    )])
                    .with_choices(vec![
                        PageChoice::new("Leave it off"),
                        PageChoice::new("Put them back"),
                    ]);
                if up.ask(question).await != Some(PageAnswer::Chosen(1)) {
                    return None;
                }
                self.update(name, true).await
            }
            PackageState::Off => Some(self.enable(name, true).await.unwrap_or_else(|e| why(&e))),
            _ => {
                let question = PageQuestion::new(format!("Turn off {name}?"))
                    .with_text(vec![PagePart::note(
                        "Its commands and skills go away and its programs stop. It stays \
                         installed.",
                    )])
                    .with_choices(vec![
                        PageChoice::new("Keep it on"),
                        PageChoice::new("Turn off"),
                    ]);
                if up.ask(question).await != Some(PageAnswer::Chosen(1)) {
                    return None;
                }
                Some(self.enable(name, false).await.unwrap_or_else(|e| why(&e)))
            }
        }
    }

    /// Turn the one called `name` on or off without a question.
    pub(in crate::plugin) async fn enable(&self, name: &str, on: bool) -> Result<String> {
        let did = format!("{name} is {}", if on { "on" } else { "off" });
        self.write(name, PackageSetting::Enabled(on), &did).await
    }

    /// Remove one after asking.
    pub(in crate::plugin) async fn remove(
        &self,
        up: &dyn OpenPage,
        package: &PackageListing,
    ) -> Option<String> {
        let name = &package.about.name;
        let (text, choices) = match package.saved {
            0 => (
                "It goes away with its settings. You can add it again.".to_owned(),
                vec![PageChoice::new("Keep it"), PageChoice::new("Remove it")],
            ),
            bytes => (
                format!(
                    "Its programs stop, and its settings go. The files they saved ({}), such as \
                     logins, can go too.",
                    size(bytes)
                ),
                vec![
                    PageChoice::new("Keep it"),
                    PageChoice::new("Remove it, keep the saved files"),
                    PageChoice::new("Remove everything"),
                ],
            ),
        };
        let question = PageQuestion::new(format!("Remove {name}?"))
            .with_text(vec![PagePart::note(text)])
            .with_choices(choices);
        let saved = match up.ask(question).await? {
            PageAnswer::Chosen(1) => false,
            PageAnswer::Chosen(2) => true,
            _ => return None,
        };
        Some(match self.admin.remove_package(name, saved).await {
            Ok(()) => self.reach(&format!("Removed {name}")).await,
            Err(error) => why(&error),
        })
    }

    /// Ask where one is, and install it.
    pub(in crate::plugin) async fn add(&self, up: &dyn OpenPage) -> Result<Option<String>> {
        let mut typed = String::new();
        let mut error = None;
        loop {
            let field = PageField::new(typed.clone()).with_hint("acme/db-tools".to_owned());
            let question = PageQuestion::new("Add an Agent Plugin")
                .with_text(vec![PagePart::note(
                    "A repository on GitHub, any https address, or a folder.",
                )])
                .with_field(Some(field))
                .with_verb(Some("Next".to_owned()))
                .with_error(error.take());
            let Some(PageAnswer::Typed(text)) = up.ask(question).await else {
                return Ok(None);
            };
            typed = text.trim().to_owned();
            if typed.is_empty() {
                error = Some("Write where it is, such as acme/db-tools".to_owned());
                continue;
            }
            match self.add_from(&typed, None).await {
                Err(refused) => error = Some(why(&refused)),
                said => return said,
            }
        }
    }

    /// Fetch what is at `source`, show it, and install it when the person says so.
    pub(in crate::plugin) async fn add_from(
        &self,
        source: &str,
        name: Option<&str>,
    ) -> Result<Option<String>> {
        let up = self.services.open_page(fetching("Add", source)).await?;
        let cwd = match self.session.cwd() {
            Some(cwd) => cwd,
            None => std::env::current_dir().map_err(|error| Error::Other(error.to_string()))?,
        };
        let found = self.admin.find_package(source, name, &cwd);
        match unless_closed(up.as_ref(), found).await? {
            None => Ok(None),
            Some(PackageFound::One(offer)) => self.propose(up.as_ref(), offer, "Add").await,
            Some(PackageFound::Several(shelf)) => {
                self.choose(up.as_ref(), source, shelf.as_ref()).await
            }
            Some(_) => Err(Error::Other("this version of Servo cannot add it".into())),
        }
    }

    /// Let the person look through the packages of a list, and install one of them.
    async fn choose(
        &self,
        up: &dyn OpenPage,
        source: &str,
        shelf: &dyn PackageShelf,
    ) -> Result<Option<String>> {
        let installed = self.admin.packages().await.unwrap_or_default();
        let installed = installed.into_iter().map(|package| package.about.name);
        let shown = Shown {
            source: source.to_owned(),
            packages: shelf.packages().to_vec(),
            installed: installed.collect(),
        };
        up.show(Page::browser("Add", shown.browser(), shown.clone()));
        while let Some(act) = up.next().await {
            let packages = shown.packages.iter();
            let picked = act.row().filter(|_| act.action == OPEN);
            let Some(picked) =
                picked.and_then(|row| packages.into_iter().find(|it| it.about.name == row))
            else {
                continue;
            };
            let name = &picked.about.name;
            let from = match picked.about.from.as_str() {
                "" => name,
                from => from,
            };
            let page = self.services.open_page(fetching(name, from)).await?;
            let done = match unless_closed(page.as_ref(), shelf.open(name)).await {
                Ok(None) => continue,
                Ok(Some(offer)) => self.propose(page.as_ref(), offer, name).await,
                Err(error) => Err(error),
            };
            drop(page);
            match done {
                Ok(None) => {}
                Ok(said) => return Ok(said),
                Err(error) => up.say(&why(&error)),
            }
        }
        Ok(None)
    }

    /// Show what `offer` holds on the page `up`, and install it when the person says so.
    async fn propose(
        &self,
        up: &dyn OpenPage,
        offer: Box<dyn PackageOffer>,
        title: &str,
    ) -> Result<Option<String>> {
        let about = offer.about();
        let mut parts = proposed(about);
        let install = PageAction::new(INSTALL, Some(PageKey::Letter('i')), "Install");
        let mut actions = vec![install.with_key_only(true)];
        if about.is_empty() {
            actions.clear();
            parts.push(PagePart::text(""));
            parts.push(PagePart::text(
                "Nothing in it is something that Servo loads, so there is nothing to install.",
            ));
        }
        let title = match title {
            "Add" => format!("Add {}", about.name),
            title => title.to_owned(),
        };
        up.show(text_page(&title, parts, actions));
        while let Some(act) = up.next().await {
            if act.action != INSTALL {
                continue;
            }
            let variables: Vec<PackageVariable> = offer.about().variables.clone();
            let name = offer.about().name.clone();
            let Some(answers) = questions(up, offer.as_ref(), &variables).await else {
                continue;
            };
            let did = format!("Installed {name}");
            return self.install(up, offer, answers, &title, &did).await;
        }
        Ok(None)
    }

    /// Put `offer` in place and have the session use it.
    pub(super) async fn install(
        &self,
        up: &dyn OpenPage,
        offer: Box<dyn PackageOffer>,
        answers: PackageAnswers,
        title: &str,
        did: &str,
    ) -> Result<Option<String>> {
        let doing = match answers.npm {
            true => "Fetching the npm packages",
            false => "Installing",
        };
        up.show(text_page(title, vec![PagePart::text(doing)], Vec::new()));
        // It runs to its end also when the page is closed, so that is waited for.
        offer.install(answers).await?;
        Ok(Some(self.reach(did).await))
    }
}

/// Ask about each of `variables` that the environment has, and about the npm packages.
/// `None` when the person went back.
pub(super) async fn questions(
    up: &dyn OpenPage,
    offer: &dyn PackageOffer,
    variables: &[PackageVariable],
) -> Option<PackageAnswers> {
    let about = offer.about();
    let mut granted = Vec::new();
    for variable in variables.iter().filter(|variable| asked(variable)) {
        let variable = &variable.name;
        let question = PageQuestion::new(format!("Let {} read {variable}?", about.name))
            .with_text(vec![PagePart::note(
                "It is set in your environment. A server of this plugin asks for it, and it may \
                 hold a password.",
            )])
            .with_choices(vec![
                PageChoice::new("Don't give it"),
                PageChoice::new(format!("Let it read {variable}")),
            ]);
        if up.ask(question).await? == PageAnswer::Chosen(1) {
            granted.push(variable.clone());
        }
    }
    let mut npm = false;
    if !about.npm.is_empty() {
        let question = PageQuestion::new(format!(
            "Fetch {}?",
            many(about.npm.len(), "npm package")
        ))
        .with_text(vec![
            PagePart::note(format!(
                "{}, and what they depend on. The versions are fixed by its lockfile, and no \
                 install script runs.",
                about.npm.join(", ")
            )),
            PagePart::text(""),
            PagePart::note("Without them its programs may not work."),
        ])
        .with_choices(vec![
            PageChoice::new("Install without them"),
            PageChoice::new("Fetch them"),
        ]);
        npm = up.ask(question).await? == PageAnswer::Chosen(1);
    }
    Some(PackageAnswers::new(granted, npm))
}

/// `bytes` as a person reads a size.
fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{} MB", bytes.div_ceil(1_048_576)),
    }
}

/// The packages of a list, as its page shows them.
#[derive(Clone)]
struct Shown {
    source: String,
    packages: Vec<ListedPackage>,
    installed: Vec<String>,
}

impl Shown {
    fn has(&self, package: &ListedPackage) -> bool {
        self.installed.contains(&package.about.name)
    }

    fn browser(&self) -> Browser {
        let head = format!("In {}", plain(&self.source));
        let head = BrowserRow::new(head, BrowserCell::default(), vec![0])
            .with_kind(BrowserRowKind::Label)
            .with_sheets(Vec::new());
        let rows = self.packages.iter().map(|package| {
            let about = &package.about;
            let refused = matches!(package.inside, PackageInside::Refused(_));
            let mark = match self.has(package) {
                true => BrowserCell::new("✓", Role::User),
                false => BrowserCell::default(),
            };
            let does = plain(about.description.as_deref().unwrap_or_default());
            let open = PageAction::new(OPEN, Some(PageKey::Enter), "Open");
            BrowserRow::new(
                format!("{}{does}", padded(&about.name, WIDE)),
                mark,
                vec![0],
            )
            .with_id(about.name.clone())
            .with_name(Some(about.name.clone()))
            .with_title(Some(about.name.clone()))
            .with_at(super::version(about))
            .with_quiet(refused)
            .with_actions(match refused || self.has(package) {
                true => Vec::new(),
                false => vec![open],
            })
            .with_under(Some(0))
        });
        Browser::new(
            vec![BrowserView::new("Plugins", Vec::new())],
            Vec::new(),
            std::iter::once(head).chain(rows).collect(),
        )
        .with_start(1)
    }
}

impl BrowserSource for Shown {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some(package) = row.checked_sub(1).and_then(|at| self.packages.get(at)) else {
            return Vec::new();
        };
        let about = &package.about;
        // The first says its name, which is over the page already.
        let mut parts: Vec<PagePart> = named(about).into_iter().skip(1).collect();
        if self.has(package) {
            parts.push(PagePart::Field {
                name: "✓".to_owned(),
                value: "Installed".to_owned(),
                tone: Role::User,
            });
        }
        match &package.inside {
            PackageInside::Read => parts.extend(inside(about)),
            PackageInside::Refused(why) => {
                parts.extend([PagePart::text(""), PagePart::note(plain(why))]);
            }
            _ => {
                let note = match about.from.as_str() {
                    "" => "Open it to see what is in it.".to_owned(),
                    from => format!(
                        "It is kept in {}. Open it to fetch it and see what is in it.",
                        plain(from)
                    ),
                };
                parts.extend([PagePart::text(""), PagePart::note(note)]);
            }
        }
        parts
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let packages = self.packages.iter().enumerate();
        let packages = packages.filter(|(_, package)| says(&package.about, &text));
        packages.map(|(at, _)| at + 1).collect()
    }
}
