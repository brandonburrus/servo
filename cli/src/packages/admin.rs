//! The owner's Agent Plugins for a session's `/plugin`: what `servo plugin` does, asked and
//! answered on a page.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_core::packages::{
    self, At, Candidate, Contents, Found, Grant, Inside, Installed, Newer, Offer, Origin,
    PackageError, Shelf, Source, State, Status, Transport, Update,
};
use servo_agent_core::{Sources, change_package, forget_package};
use servo_agent_sdk::packages::{
    ListedPackage, PackageAbout, PackageAdmin, PackageAnswers, PackageDifference, PackageFile,
    PackageFound, PackageGrant, PackageInside, PackageListing, PackageNews, PackageOffer,
    PackagePart, PackageRun, PackageSetting, PackageShelf, PackageSkipped, PackageState,
    PackageUpdate, PackageVariable,
};
use servo_agent_sdk::{Error, Result};

use super::update::held_to;
use super::{Context, day, hook_line, installer_env, server_line};
use crate::args::Fail;
use crate::{app, plugins, style};

/// The Agent Plugins that `sources` name the servo home and the settings of.
pub(crate) struct Owned {
    sources: Sources,
}

impl Owned {
    pub(crate) fn new(sources: Sources) -> Self {
        Self { sources }
    }
}

/// Do `work` where it may wait for git and for files.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, Fail> + Send + 'static,
) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done.map_err(|fail| Error::Other(said(&fail))),
        Err(error) => Err(Error::Other(format!("it ended early: {error}"))),
    }
}

/// `fail` for a page, which has keys for what a hint would have the person type.
fn said(fail: &Fail) -> String {
    match fail.hint().contains("servo plugin") {
        true => fail.problem().to_owned(),
        false => fail.message(),
    }
}

fn failed(error: PackageError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

#[async_trait]
impl PackageAdmin for Owned {
    async fn packages(&self) -> Result<Vec<PackageListing>> {
        let sources = self.sources.clone();
        blocking(move || {
            let context = Context::of(sources)?;
            let states = packages::states(&context.home, &context.config).map_err(failed)?;
            Ok(states.iter().map(|it| listing(&context, it)).collect())
        })
        .await
    }

    async fn find_package(
        &self,
        source: &str,
        name: Option<&str>,
        cwd: &Path,
    ) -> Result<PackageFound> {
        let sources = self.sources.clone();
        let (source, cwd) = (source.to_owned(), cwd.to_path_buf());
        let name = name.map(str::to_owned);
        blocking(move || {
            let context = Context::of(sources)?;
            let home = app::user_home(&context.sources.env);
            let source = Source::parse(&source, &cwd, home.as_deref()).map_err(failed)?;
            match packages::find(&context.home, &source, name.as_deref()).map_err(failed)? {
                Found::Package(candidate) => {
                    let offer = offer(context, *candidate)?;
                    Ok(PackageFound::One(Box::new(offer)))
                }
                Found::List(shelf) => {
                    let listed = shelf.offers().iter().map(listed).collect();
                    Ok(PackageFound::Several(Box::new(Shelved {
                        sources: context.sources,
                        shelf: Arc::from(shelf),
                        listed,
                    })))
                }
            }
        })
        .await
    }

    async fn find_update(&self, name: &str, latest: bool) -> Result<PackageUpdate> {
        let sources = self.sources.clone();
        let name = name.to_owned();
        blocking(move || {
            let context = Context::of(sources)?;
            let installed = installed(&context, &name)?;
            let now = jiff::Timestamp::now();
            let (home, config) = (&context.home, &context.config);
            let update = packages::look(home, config, &installed, latest, now);
            Ok(match update.map_err(failed)? {
                Update::Current => PackageUpdate::Current,
                Update::Pinned => PackageUpdate::Held(held_to(&installed)),
                Update::TooYoung(from) => PackageUpdate::TooYoung(day(from)),
                Update::Ready(newer) => {
                    let difference = difference(&newer);
                    let mut about = about(Some(&context), newer.candidate().contents());
                    place(&mut about, newer.candidate());
                    if !newer.needs_packages() {
                        about.npm.clear();
                    }
                    let offer = Offered {
                        about,
                        held: Arc::new(Mutex::new(Some((context, Fetched::Newer(newer))))),
                    };
                    PackageUpdate::Ready(Box::new(offer), Box::new(difference))
                }
            })
        })
        .await
    }

    async fn change_package(&self, name: &str, setting: PackageSetting) -> Result<()> {
        let sources = self.sources.clone();
        let name = name.to_owned();
        blocking(move || {
            let context = Context::of(sources)?;
            installed(&context, &name)?;
            let grant;
            let (below, value) = match &setting {
                // On is what a package is without a setting.
                PackageSetting::Enabled(on) => {
                    (vec!["disabled"], (!on).then_some(serde_json::json!(true)))
                }
                PackageSetting::UpdatesByItself(on) => {
                    (vec!["auto_update"], Some(serde_json::json!(on)))
                }
                PackageSetting::WaitDays(days) => {
                    (vec!["min_age_days"], Some(serde_json::json!(days)))
                }
                PackageSetting::Variable {
                    name: variable,
                    from: given,
                } => {
                    grant = variable.clone();
                    let value = match given {
                        None => None,
                        Some(PackageGrant::Environment(from)) => {
                            Some(serde_json::json!({ "env": from }))
                        }
                        Some(PackageGrant::Secret(secret)) => {
                            Some(serde_json::json!({ "secret": secret }))
                        }
                        Some(_) => {
                            return Err(Fail::new(
                                "a value is written into the settings by hand",
                                "name a variable of the environment or a stored secret",
                            ));
                        }
                    };
                    (vec!["env", grant.as_str()], value)
                }
                _ => {
                    return Err(Fail::new(
                        "Servo does not know that setting",
                        "update Servo",
                    ));
                }
            };
            change_package(&context.sources, &name, &below, value.as_ref())
                .map(drop)
                .map_err(app::fail_from)
        })
        .await
    }

    async fn remove_package(&self, name: &str, saved: bool) -> Result<()> {
        let sources = self.sources.clone();
        let name = name.to_owned();
        blocking(move || {
            let context = Context::of(sources)?;
            installed(&context, &name)?;
            // First, for the reason that `servo plugin rm` has.
            forget_package(&context.sources, &name).map_err(app::fail_from)?;
            packages::remove(&context.home, &name, saved).map_err(failed)?;
            Ok(())
        })
        .await
    }
}

fn installed(context: &Context, name: &str) -> std::result::Result<Installed, Fail> {
    let installed = packages::installed(&context.home).map_err(failed)?;
    let mut installed = installed.into_iter();
    installed.find(|it| it.name == name).ok_or_else(|| {
        Fail::new(
            format!("no Agent Plugin called {name} is installed"),
            "list them with servo plugin ls",
        )
    })
}

/// A package that was fetched, held until the person said yes or no.
struct Offered {
    about: PackageAbout,
    held: Arc<Mutex<Option<(Context, Fetched)>>>,
}

enum Fetched {
    New(Box<Candidate>),
    Newer(Box<Newer>),
}

#[async_trait]
impl PackageOffer for Offered {
    fn about(&self) -> &PackageAbout {
        &self.about
    }

    async fn install(self: Box<Self>, answers: PackageAnswers) -> Result<()> {
        let held = self.held;
        blocking(move || {
            let held = held
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
            let Some((context, mut fetched)) = held else {
                return Ok(());
            };
            let env = installer_env(&context.sources.env);
            if answers.npm {
                match &mut fetched {
                    Fetched::New(candidate) => candidate.install_dependencies(&env),
                    Fetched::Newer(newer) => newer.install_dependencies(&env),
                }
                .map_err(failed)?;
            }
            let installed = match fetched {
                Fetched::New(candidate) => candidate.install(),
                Fetched::Newer(newer) => newer.install(),
            };
            let name = installed.map_err(failed)?.name;
            for variable in &answers.variables {
                servo_agent_core::grant_to_package(&context.sources, &name, variable)
                    .map_err(app::fail_from)?;
            }
            Ok(())
        })
        .await
    }
}

/// What the owner is shown of `candidate`, unless nothing can be installed under its name.
fn offer(context: Context, candidate: Candidate) -> std::result::Result<Offered, Fail> {
    let name = &candidate.contents().name;
    if plugins::is_builtin(name) {
        return Err(Fail::new(
            format!("{name} is the name of a plugin that is part of Servo"),
            "a plugin cannot be installed under that name",
        ));
    }
    candidate.check_name().map_err(failed)?;
    let mut about = about(Some(&context), candidate.contents());
    place(&mut about, &candidate);
    let held = (context, Fetched::New(Box::new(candidate)));
    Ok(Offered {
        about,
        held: Arc::new(Mutex::new(Some(held))),
    })
}

/// The packages of a list, held while the person looks through them.
struct Shelved {
    sources: Sources,
    shelf: Arc<Shelf>,
    listed: Vec<ListedPackage>,
}

#[async_trait]
impl PackageShelf for Shelved {
    fn packages(&self) -> &[ListedPackage] {
        &self.listed
    }

    async fn open(&self, name: &str) -> Result<Box<dyn PackageOffer>> {
        let (sources, shelf) = (self.sources.clone(), Arc::clone(&self.shelf));
        let name = name.to_owned();
        blocking(move || {
            let context = Context::of(sources)?;
            let candidate = shelf.open(&name).map_err(failed)?;
            Ok(Box::new(offer(context, candidate)?) as Box<dyn PackageOffer>)
        })
        .await
    }
}

fn listed(offer: &Offer) -> ListedPackage {
    let mut from = String::new();
    let (inside, contents) = match &offer.inside {
        Inside::Read(contents) => (PackageInside::Read, Some(contents)),
        Inside::Elsewhere(address) => {
            from = short(address);
            (PackageInside::Unread, None)
        }
        Inside::Unread => (PackageInside::Unread, None),
        Inside::Refused(why) => (PackageInside::Refused(why.clone()), None),
    };
    let about = match contents {
        Some(contents) => about(None, contents),
        None => PackageAbout::new(&offer.name),
    };
    // It is opened by the name that the list has for it.
    let mut about = about
        .with_version(offer.version.clone())
        .with_author(offer.author.clone())
        .with_description(offer.description.clone())
        .with_from(from);
    about.name.clone_from(&offer.name);
    ListedPackage::new(about, inside)
}

fn listing(context: &Context, status: &Status) -> PackageListing {
    let installed = &status.installed;
    let mut about = match &status.contents {
        Some(contents) => about(Some(context), contents),
        None => PackageAbout::new(&installed.name),
    };
    about.version.clone_from(&installed.version);
    about.author = (about.author.take()).or_else(|| installed.origin.owner().map(str::to_owned));
    (about.from, about.at) = whence(&installed.origin, None);
    if installed.dependencies_installed != Some(false) {
        about.npm.clear();
    }
    let state = match status.state {
        State::On => PackageState::On,
        State::Off => PackageState::Off,
        State::Changed => PackageState::Changed,
        State::PartlyApproved(count) => PackageState::PartlyApproved(count),
    };
    let news = installed.newest().map(|(version, since)| {
        PackageNews::new(version.map(str::to_owned), day(since), installed.waits())
    });
    let follows = matches!(
        &installed.origin,
        Origin::Repository {
            at: At::Default(_) | At::Branch(_),
            ..
        }
    );
    let data = packages::data_folder(&context.home, &installed.name);
    PackageListing::new(about, state)
        .with_update(news)
        .with_missing(status.missing.iter().cloned().collect())
        .with_saved(data.map_or(0, |folder| size(&folder)))
        .with_follows(follows)
        .with_updates_by_itself(context.config.updates_by_itself(&installed.name))
        .with_wait_days(context.config.min_age_days(&installed.name))
}

/// The bytes of the files in `folder`.
fn size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let sizes = entries.map(|entry| match entry.metadata() {
        Ok(meta) if meta.is_dir() => size(&entry.path()),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    });
    sizes.sum()
}

fn difference(newer: &Newer) -> PackageDifference {
    let installed = newer.installed();
    let mut before = match newer.before() {
        Some(contents) => about(None, contents),
        None => PackageAbout::new(&installed.name),
    };
    before.version.clone_from(&installed.version);
    let place = |origin| super::place_lines(origin);
    let old = place(&installed.origin);
    let moved = old != place(newer.candidate().origin());
    let moved_from = moved.then(|| {
        let values: Vec<String> = old.into_iter().map(|(_, value)| value).collect();
        values.join(", ")
    });
    // Without git, as for a folder, the page still says everything else.
    let files = newer.compare().unwrap_or_default().into_iter();
    let files = files.map(|compared| PackageFile::new(compared.file, compared.diff));
    PackageDifference::new(before, files.collect())
        .with_restores(newer.restores())
        .with_moved_from(moved_from)
}

/// Say where `candidate` is from, who made it, and what of it was not fetched.
fn place(about: &mut PackageAbout, candidate: &Candidate) {
    (about.from, about.at) = whence(candidate.origin(), candidate.date());
    about.author = candidate.author();
    let findings = candidate.findings();
    let submodules = findings.submodules.iter().map(|path| {
        let why = "it is another repository, which is not fetched";
        PackageSkipped::new(path, why)
    });
    let large = findings.lfs_files.iter().map(|path| {
        let why = "its content is in Git LFS, which is not fetched";
        PackageSkipped::new(path, why)
    });
    about.skipped.extend(submodules.chain(large));
}

fn short(address: &str) -> String {
    let bare = address.strip_prefix("https://").unwrap_or(address);
    bare.strip_suffix(".git").unwrap_or(bare).to_owned()
}

/// Where a package is from, and which version of that in words.
fn whence(origin: &Origin, date: Option<jiff::Timestamp>) -> (String, String) {
    let (address, at, commit, listed) = match origin {
        Origin::Folder(folder) => {
            let folder = folder.display().to_string();
            return (style::paths(&folder).into_owned(), String::new());
        }
        Origin::Repository {
            address,
            at,
            commit,
            listed,
        } => (address, at, commit, listed),
    };
    let elsewhere = listed.as_ref().and_then(|listed| listed.elsewhere.as_ref());
    let mut words = Vec::new();
    match (at, elsewhere) {
        (_, Some(_)) => words.push(format!("listed in {}", short(address))),
        (At::Default(name) | At::Branch(name), _) => words.push(format!("branch {name}")),
        (At::Tag(name), _) => words.push(format!("tag {name}")),
        (At::Commit, _) => {}
    }
    if let Some(listed) = listed
        && !listed.folder.is_empty()
    {
        words.push(format!("folder {}", listed.folder));
    }
    let commit = elsewhere.map_or(commit, |elsewhere| &elsewhere.commit);
    let commit: String = commit.chars().take(12).collect();
    // Whoever made the commit chose its date.
    let date = date.map_or_else(String::new, |date| format!(" of {}", day(date)));
    words.push(format!("commit {commit}{date}"));
    let address = elsewhere.map_or(address, |elsewhere| &elsewhere.address);
    (short(address), words.join(", "))
}

/// What is in a package. Its variables say what they have only with the `context`.
fn about(context: Option<&Context>, contents: &Contents) -> PackageAbout {
    let servers = contents.servers.iter().map(|server| {
        let (line, mut notes) = server_line(&server.transport);
        if let Transport::Http(_) = server.transport {
            notes.insert(0, "It is on another computer.".to_owned());
        }
        PackageRun::new(line, notes, Some(server.command.clone()))
    });
    let hooks = contents.hooks.iter().map(|hook| {
        let (line, mut notes) = hook_line(hook);
        notes.insert(0, format!("a hook at {}", hook.event.as_str()));
        PackageRun::new(line, notes, None)
    });
    let part = |name: &str, description: &Option<String>| {
        PackagePart::new(name.to_owned(), description.clone())
    };
    let given = context.and_then(|context| context.config.overrides.get(&contents.name));
    let variables = contents.variables.iter().map(|(name, has_default)| {
        let given = given.and_then(|given| given.env.get(name));
        let given = given.map(|grant| match grant {
            Grant::Env(from) => PackageGrant::Environment(from.clone()),
            Grant::Secret(secret) => PackageGrant::Secret(secret.clone()),
            Grant::Value(_) => PackageGrant::Settings,
        });
        let known = |context: &Context| context.sources.env.contains_key(name);
        PackageVariable::new(name, given)
            .with_in_environment(context.is_some_and(known))
            .with_has_default(*has_default)
    });
    let commands = contents.commands.iter();
    let skills = contents.skills.iter();
    let agents = contents.agents.iter();
    let skipped = contents.skipped.iter();
    let npm = contents.dependencies.as_ref();
    PackageAbout::new(&contents.name)
        .with_version(contents.version.clone())
        .with_author(contents.author.clone())
        .with_description(contents.description.clone())
        .with_runs(servers.chain(hooks).collect())
        .with_commands(commands.map(|it| part(&it.name, &it.description)).collect())
        .with_skills(skills.map(|it| part(&it.name, &it.description)).collect())
        .with_agents(agents.map(|it| part(&it.name, &it.description)).collect())
        .with_programs(contents.programs.clone())
        .with_variables(variables.collect())
        .with_npm(npm.map(|npm| npm.direct.clone()).unwrap_or_default())
        .with_skipped(
            skipped
                .map(|it| PackageSkipped::new(&it.what, &it.why))
                .collect(),
        )
}

#[cfg(test)]
mod tests;
