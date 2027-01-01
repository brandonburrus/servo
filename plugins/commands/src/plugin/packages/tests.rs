use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;
use servo_agent_plugin_sdk::packages::{
    ListedPackage, PackageAdmin, PackageAnswers, PackageDifference, PackageFound, PackageInside,
    PackageNews, PackageOffer, PackageSetting, PackageShelf, PackageSkipped, PackageUpdate,
};
use servo_agent_plugin_sdk::packages::{PackageFile, PackageRun};
use servo_agent_plugin_sdk::protocol::plugins::{Adds, Uses};
use servo_agent_plugin_sdk::protocol::rpc::DescribedHook;
use servo_agent_plugin_sdk::{
    ChangeStatus, ChangedFile, Error, Page, PageAnswer, PageContent, PriceTable, Result,
};

use super::*;
use crate::plugin::tests::PluginManager;
use crate::testing::{Fake, Said, named, shown};

/// What was done to the packages, a line each.
type Done = std::sync::Arc<Mutex<Vec<String>>>;

/// `tools` is on and has an update, and `notes` was changed.
#[derive(Default)]
struct Owned {
    done: Done,
    /// The newer version is known for too short a time.
    young: bool,
    empty: bool,
}

struct Offer(PackageAbout, Done);

#[async_trait]
impl PackageOffer for Offer {
    fn about(&self) -> &PackageAbout {
        &self.0
    }

    async fn install(self: Box<Self>, answers: PackageAnswers) -> Result<()> {
        let done = format!(
            "install {} with {:?}, npm {}",
            self.0.name, answers.variables, answers.npm
        );
        self.1.lock().unwrap().push(done);
        Ok(())
    }
}

struct Shelf(Vec<ListedPackage>, Done);

#[async_trait]
impl PackageShelf for Shelf {
    fn packages(&self) -> &[ListedPackage] {
        &self.0
    }

    async fn open(&self, name: &str) -> Result<Box<dyn PackageOffer>> {
        match name {
            "away" => Err(Error::Other("it could not be fetched".into())),
            _ => Ok(Box::new(Offer(offered(), Done::clone(&self.1)))),
        }
    }
}

fn part(name: &str, does: &str) -> PackagePart {
    PackagePart::new(name, Some(does.to_owned()))
}

fn offered() -> PackageAbout {
    let server = PackageRun::new(
        "node server.js",
        vec!["with K=${DATABASE_URL}".to_owned()],
        Some("mcp-db-tools".to_owned()),
    );
    let set = PackageVariable::new("DATABASE_URL", None).with_in_environment(true);
    PackageAbout::new("db-tools")
        .with_version(Some("0.9.2".to_owned()))
        .with_author(Some("Dana Reyes".to_owned()))
        .with_description(Some("Looks at your database.".to_owned()))
        .with_from("github.com/acme/db-tools".to_owned())
        .with_at("branch main, commit c02f9e41".to_owned())
        .with_runs(vec![server])
        .with_commands(vec![part("db-tools:migrate", "Writes a migration")])
        .with_skills(vec![part("db-tools:review", "Checks a schema")])
        .with_programs(vec!["dbq".to_owned()])
        .with_variables(vec![set, PackageVariable::new("OTHER", None)])
        .with_npm(vec!["pg".to_owned(), "zod".to_owned()])
        .with_skipped(vec![PackageSkipped::new("a theme", "Servo has none")])
}

fn tools() -> PackageAbout {
    let run = PackageRun::new("npx tracker@2.1", Vec::new(), Some("mcp-tools".to_owned()));
    PackageAbout::new("tools")
        .with_version(Some("1.2.0".to_owned()))
        .with_author(Some("Acme".to_owned()))
        .with_description(Some("Our review skill.".to_owned()))
        .with_from("github.com/acme/tools".to_owned())
        .with_at("branch main, commit 3f6c1f0e".to_owned())
        .with_runs(vec![run])
        .with_skills(vec![part("tools:review", "Reviews")])
        .with_variables(vec![PackageVariable::new("TOKEN", None)])
}

#[async_trait]
impl PackageAdmin for Owned {
    async fn packages(&self) -> Result<Vec<PackageListing>> {
        if self.empty {
            return Ok(Vec::new());
        }
        let news = PackageNews::new(Some("1.3.0".to_owned()), "2026-12-20", true);
        let on = PackageListing::new(tools(), PackageState::On)
            .with_update(Some(news))
            .with_missing(vec!["TOKEN".to_owned()])
            .with_saved(2048)
            .with_follows(true)
            .with_wait_days(7);
        let notes = PackageAbout::new("notes").with_from("/home/me/notes".to_owned());
        Ok(vec![on, PackageListing::new(notes, PackageState::Changed)])
    }

    async fn find_package(
        &self,
        source: &str,
        name: Option<&str>,
        _: &Path,
    ) -> Result<PackageFound> {
        self.did(format!("find {source} {name:?}"));
        Ok(match source {
            "acme/plugins" => {
                let refused = PackageInside::Refused("Servo has no such source".to_owned());
                let away = PackageAbout::new("away").with_from("github.com/x/away".to_owned());
                PackageFound::Several(Box::new(Shelf(
                    vec![
                        ListedPackage::new(offered(), PackageInside::Read),
                        ListedPackage::new(away, PackageInside::Unread),
                        ListedPackage::new(PackageAbout::new("npm"), refused),
                        ListedPackage::new(tools(), PackageInside::Read),
                    ],
                    Done::clone(&self.done),
                )))
            }
            "acme/db-tools" => {
                PackageFound::One(Box::new(Offer(offered(), Done::clone(&self.done))))
            }
            _ => return Err(Error::Other("there is no such repository".into())),
        })
    }

    async fn find_update(&self, name: &str, latest: bool) -> Result<PackageUpdate> {
        self.did(format!("look at {name}, latest {latest}"));
        if name == "notes" {
            let about = PackageAbout::new("notes");
            let before = PackageAbout::new("notes");
            let difference = PackageDifference::new(before, Vec::new()).with_restores(true);
            let offer = Offer(about, Done::clone(&self.done));
            return Ok(PackageUpdate::Ready(Box::new(offer), Box::new(difference)));
        }
        if self.young && !latest {
            return Ok(PackageUpdate::TooYoung("2027-01-03".to_owned()));
        }
        let run = PackageRun::new("npx tracker@2.4", Vec::new(), Some("mcp-tools".to_owned()));
        let new = tools()
            .with_version(Some("1.3.0".to_owned()))
            .with_runs(vec![run])
            .with_skills(vec![
                part("tools:review", "Reviews"),
                part("tools:new", "x"),
            ]);
        let file = ChangedFile::new("skills/new/SKILL.md", ChangeStatus::Added).with_counts(9, 0);
        let difference = PackageDifference::new(tools(), vec![PackageFile::new(file, None)]);
        let offer = Offer(new, Done::clone(&self.done));
        Ok(PackageUpdate::Ready(Box::new(offer), Box::new(difference)))
    }

    async fn change_package(&self, name: &str, setting: PackageSetting) -> Result<()> {
        self.did(format!("change {name}: {setting:?}"));
        Ok(())
    }

    async fn remove_package(&self, name: &str, saved: bool) -> Result<()> {
        self.did(format!("remove {name}, saved files too {saved}"));
        Ok(())
    }
}

impl Owned {
    fn did(&self, what: String) {
        self.done.lock().unwrap().push(what);
    }
}

/// Run `/plugin args` over `owned`, with a person who does `acts` and gives `answers`.
async fn over(
    owned: Owned,
    args: &str,
    acts: &[Option<(&str, &str)>],
    answers: Vec<PageAnswer>,
) -> (Said, Vec<String>) {
    let done = Done::clone(&owned.done);
    let manager = PluginManager {
        rows: Vec::new(),
        packages: Some(std::sync::Arc::new(owned)),
    };
    let surface = Said::plugins(std::sync::Arc::new(manager));
    let surface = surface.acting(acts).answering(answers);
    let commands = crate::builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    let run = plugin.run(args, &surface, Fake::ready()).await;
    run.expect("the page opens");
    let done = done.lock().unwrap().clone();
    (surface, done)
}

/// The text of a page that has no rows, a line for each part.
fn text(page: &Page) -> Vec<String> {
    let PageContent::Browser { browser, .. } = &page.content else {
        panic!("no such page: {}", page.title);
    };
    browser.empty.iter().map(crate::testing::line).collect()
}

fn titles(surface: &Said) -> Vec<String> {
    surface.shown().into_iter().map(|page| page.title).collect()
}

fn typed(text: &str) -> PageAnswer {
    PageAnswer::Typed(text.to_owned())
}

#[tokio::test]
async fn the_list_has_the_agent_plugins_first_with_how_each_stands() {
    let (surface, _) = over(Owned::default(), "", &[], Vec::new()).await;

    let (_, rows, read) = shown(&surface.shown()[0]);
    assert_eq!(
        rows,
        [
            "Agent Plugins",
            "✓ | tools             Our review skill. | update",
            "▲ | notes             ",
            "Built in",
        ]
    );
    let tools = read[1].join("\n");
    for says in [
        "▲: A server of it needs TOKEN. Press s to give it.",
        "State: on",
        "From: github.com/acme/tools",
        "Update: 1.3.0, first seen 2026-12-20, waits for your yes",
        "For you: /tools:review",
        "For the model: 1 skill\nthe mcp-tools command",
        "Runs outside the sandbox\nnpx tracker@2.1\nThe model calls it as mcp-tools.",
    ] {
        assert!(tools.contains(says), "{says}: {tools}");
    }
    assert!(
        read[2][0].contains("not the ones you agreed to"),
        "{read:?}"
    );
}

#[tokio::test]
async fn without_any_the_list_is_as_before_and_offers_to_add_one() {
    let owned = Owned {
        empty: true,
        ..Owned::default()
    };
    let (surface, _) = over(owned, "", &[], Vec::new()).await;
    let page = &surface.shown()[0];
    assert_eq!(shown(page).1, ["Built in"]);
    let PageContent::Browser { browser, .. } = &page.content else {
        panic!("it is a list");
    };
    assert_eq!(browser.actions[0].id, ADD);
}

#[tokio::test]
async fn one_is_shown_before_it_is_installed_and_asks_about_each_thing() {
    let acts = [Some((ADD, "")), Some(("install", "")), None];
    let answers = vec![
        typed(" "),
        typed("acme/nothing"),
        typed(" acme/db-tools "),
        PageAnswer::Chosen(1),
        PageAnswer::Chosen(0),
    ];
    let (surface, done) = over(Owned::default(), "", &acts, answers).await;

    assert_eq!(
        done,
        [
            "find acme/nothing None",
            "find acme/db-tools None",
            "install db-tools with [\"DATABASE_URL\"], npm false",
        ]
    );
    let asked = surface.asked();
    let errors: Vec<_> = asked.iter().map(|asked| asked.error.as_deref()).collect();
    assert_eq!(errors[1], Some("Write where it is, such as acme/db-tools"));
    assert_eq!(errors[2], Some("there is no such repository"));
    let titles: Vec<&str> = asked[3..].iter().map(|asked| &*asked.title).collect();
    assert_eq!(
        titles,
        ["Let db-tools read DATABASE_URL?", "Fetch 2 npm packages?"],
        "a variable that is not set is not asked about"
    );
    assert!(asked[3..].iter().all(|asked| asked.start == 0));
    let page = surface.shown();
    let page = page.iter().find(|page| page.title == "Add db-tools");
    let page = text(page.expect("it is shown")).join("\n");
    for says in [
        "db-tools\nLooks at your database.",
        "Runs outside the sandbox\nnode server.js",
        "What you get\nCommands\n/db-tools:migrate: Writes a migration",
        "Asks for\nVariables: DATABASE_URL, set in your environment",
        "npm packages: pg, zod",
        "Not loaded\n: a theme: Servo has none",
    ] {
        assert!(page.contains(says), "{says}: {page}");
    }
    assert_eq!(surface.told(), ["Installed db-tools"]);
}

#[tokio::test]
async fn going_back_from_a_question_installs_nothing() {
    let acts = [Some(("install", "")), None, None];
    let (surface, done) = over(Owned::default(), "add acme/db-tools", &acts, Vec::new()).await;
    assert_eq!(done, ["find acme/db-tools None"]);
    assert_eq!(surface.asked().len(), 1);
    assert!(surface.told().is_empty());
}

#[tokio::test]
async fn one_of_a_list_is_opened_and_what_fails_is_said_there() {
    let acts = [
        Some(("open", "away")),
        Some(("open", "db-tools")),
        Some(("install", "")),
        None,
    ];
    let answers = vec![PageAnswer::Chosen(0), PageAnswer::Chosen(1)];
    let (surface, done) = over(Owned::default(), "add acme/plugins", &acts, answers).await;

    assert_eq!(done[1..], ["install db-tools with [], npm true"]);
    assert_eq!(
        surface.told(),
        ["it could not be fetched", "Installed db-tools"]
    );
    let pages = surface.shown();
    let list = pages.iter().filter(|page| page.title == "Add").nth(1);
    let (_, rows, read) = shown(list.expect("the list is shown"));
    assert_eq!(rows[0], "In acme/plugins");
    assert!(rows[4].starts_with("✓ | tools"), "{rows:?}");
    assert!(read[1].contains(&"What you get".to_owned()), "{read:?}");
    assert!(read[2].join("").contains("github.com/x/away"), "{read:?}");
    assert!(read[3].join("").contains("no such source"), "{read:?}");
}

#[tokio::test]
async fn an_update_shows_what_it_changes_first() {
    let acts = [
        Some((UPDATE, "package:tools")),
        Some(("changes", "")),
        None,
        Some(("install", "")),
        None,
    ];
    let (surface, done) = over(Owned::default(), "", &acts, Vec::new()).await;

    assert_eq!(
        done,
        [
            "look at tools, latest false",
            "install tools with [], npm false"
        ]
    );
    let pages = surface.shown();
    let mut page = pages.iter().filter(|page| page.title == "Update tools");
    let page = text(page.nth(1).expect("it is shown")).join("\n");
    for says in [
        "What it runs outside the sandbox changes\n-: npx tracker@2.1\n: as mcp-tools\n\
         +: npx tracker@2.4",
        "What you get changes\n+: skill /tools:new",
        "1 file\nNew: skills/new/SKILL.md",
    ] {
        assert!(page.contains(says), "{says}: {page}");
    }
    assert!(
        !page.contains("Asks for"),
        "it asked for TOKEN before: {page}"
    );
    assert!(titles(&surface).contains(&"Changes".to_owned()));
    assert_eq!(surface.told(), ["tools is at 1.3.0"]);
}

#[tokio::test]
async fn a_version_that_is_too_new_is_looked_at_only_when_the_person_says_so() {
    let young = || Owned {
        young: true,
        ..Owned::default()
    };
    let (_, done) = over(young(), "update tools", &[], vec![PageAnswer::Chosen(0)]).await;
    assert_eq!(done, ["look at tools, latest false"]);
    let (_, done) = over(young(), "update tools", &[], vec![PageAnswer::Chosen(1)]).await;
    assert_eq!(done[1], "look at tools, latest true");
}

#[tokio::test]
async fn changed_files_are_put_back_after_one_yes() {
    let acts = [Some((TURN, "package:notes")), None];
    let answers = vec![PageAnswer::Chosen(1)];
    let (surface, done) = over(Owned::default(), "", &acts, answers).await;
    assert_eq!(done[1], "install notes with [], npm false");
    assert_eq!(surface.told(), ["notes has its files back"]);
}

#[tokio::test]
async fn one_is_turned_off_and_removed_only_after_a_yes() {
    let acts = [
        Some((TURN, "package:tools")),
        Some((TURN, "package:tools")),
        Some((REMOVE, "package:tools")),
        Some((REMOVE, "package:tools")),
        None,
    ];
    let answers = [0, 1, 0, 2].map(PageAnswer::Chosen).to_vec();
    let (surface, done) = over(Owned::default(), "", &acts, answers).await;
    assert_eq!(
        done,
        [
            "change tools: Enabled(false)",
            "remove tools, saved files too true"
        ]
    );
    let asked = surface.asked();
    assert!(crate::testing::line(&asked[2].text[0]).contains("(2.0 KiB)"));
    assert_eq!(surface.told(), ["tools is off", "Removed tools"]);
}

#[tokio::test]
async fn each_setting_is_changed_on_a_page_of_its_own() {
    let change = |row| Some(("change", row));
    let acts = [
        Some((SETTINGS, "package:tools")),
        change("Update by itself"),
        change("Wait first"),
        change("TOKEN"),
        change("TOKEN"),
        None,
        None,
    ];
    let answers = vec![
        typed("many"),
        typed("3"),
        PageAnswer::Chosen(1),
        PageAnswer::Chosen(2),
        typed(" tracker "),
    ];
    let (surface, done) = over(Owned::default(), "", &acts, answers).await;
    assert_eq!(
        done,
        [
            "change tools: UpdatesByItself(true)",
            "change tools: WaitDays(3)",
            "change tools: Variable { name: \"TOKEN\", from: Some(Environment(\"TOKEN\")) }",
            "change tools: Variable { name: \"TOKEN\", from: Some(Secret(\"tracker\")) }",
        ]
    );
    let error = surface.asked()[1].error.clone();
    assert_eq!(
        error.as_deref(),
        Some("Write a number of days from 0 to 365")
    );
    let page = surface.shown().swap_remove(1);
    let (title, rows, _) = shown(&page);
    assert_eq!(title, "Settings of tools");
    assert_eq!(
        rows,
        [
            "Updates",
            "Update by itself | no",
            "Wait first | 7 days",
            "What its programs may read",
            "TOKEN | not given",
        ]
    );
}

#[tokio::test]
async fn the_words_after_the_command_do_the_same() {
    let answers = vec![PageAnswer::Chosen(1)];
    let (_, done) = over(Owned::default(), "rm tools", &[], answers).await;
    assert_eq!(done, ["remove tools, saved files too false"]);
    let (surface, done) = over(Owned::default(), "disable tools", &[], Vec::new()).await;
    assert_eq!(done, ["change tools: Enabled(false)"]);
    assert_eq!(surface.said(), ["tools is off"]);
    let (surface, _) = over(Owned::default(), "rm nothing", &[], Vec::new()).await;
    assert_eq!(
        surface.told(),
        ["No Agent Plugin called nothing is installed"]
    );
    let (surface, _) = over(Owned::default(), "ls", &[], Vec::new()).await;
    let said = surface.said().remove(0);
    assert!(
        said.contains("| `tools` 1.2.0 | enabled | github.com/acme/tools |"),
        "{said}"
    );
    assert!(said.contains("off, its files changed"), "{said}");
}

/// What a plugin for Servo itself brings.
fn harness(hooks: &[DescribedHook], uses: &[Uses]) -> PackageHarness {
    let mut adds = Adds::default();
    adds.tools = vec!["deploys".to_owned()];
    adds.commands = vec!["deploy".to_owned()];
    adds.canvases = vec!["Deployments".to_owned()];
    adds.hooks = hooks.to_vec();
    adds.prompt = Some("Deploy on Fridays.".to_owned());
    PackageHarness::new("node plugin.ts", adds, uses)
}

fn page_text(parts: &[PagePart]) -> String {
    let lines: Vec<String> = parts.iter().map(crate::testing::line).collect();
    lines.join("\n")
}

#[test]
fn a_plugin_for_servo_itself_says_what_it_can_do_before_it_is_added() {
    let harness = harness(&[DescribedHook::ToolBefore], &[Uses::Turns]);
    let can: Vec<&str> = harness.can.iter().map(|it| it.as_str()).collect();
    assert_eq!(can.len(), 2, "{can:?}");
    let about = PackageAbout::new("deploys").with_harness(Some(harness.clone()));
    let page = page_text(&inside(&about));
    let powers = format!("What it can do in your sessions\n{}", can.join("\n"));
    for says in [
        "Runs outside the sandbox\nnode plugin.ts\nA plugin for Servo itself",
        "It runs as you",
        powers.as_str(),
        "Commands for the model\ndeploys",
        "Slash commands\n/deploy",
        "Canvases\nDeployments",
        "Deploy on Fridays.",
    ] {
        assert!(page.contains(says), "{says}: {page}");
    }
    assert!(says(&about, "deployments"));
}

#[tokio::test]
async fn an_update_that_can_do_more_says_so() {
    let before = PackageAbout::new("deploys").with_harness(Some(harness(&[], &[Uses::Turns])));
    let more = harness(&[DescribedHook::ToolBefore], &[Uses::Turns]);
    let after = PackageAbout::new("deploys").with_harness(Some(more));
    let page = page_text(&update::differs(
        &after,
        &PackageDifference::new(before, Vec::new()),
    ));
    assert!(
        page.contains("What it can do in your sessions changes\n+: "),
        "{page}"
    );
    assert!(!page.contains("It runs as you"), "it ran before: {page}");
}
