//! The owner's Agent Plugins for an app: what `servo plugin` does. What was fetched is held here
//! until the owner has said yes to it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_core::ProjectConfigPolicy;
use servo_agent_plugin_sdk::packages::{
    PackageAdmin as _, PackageAnswers, PackageFound, PackageOffer, PackageUpdate,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    ApprovePackage, ChangePackage, FindPackage, FindPackageUpdate, InstalledPackages, ListPackages,
    PackageFinding, PackageUpdateFinding, RemovePackage, SeenPackage, SeenPackageUpdate,
};
use servo_agent_plugin_sdk::{EmptyResult, Error, ErrorCode, RpcError};

use super::workspaces::{Result, whole};
use super::{App, refusal};
use crate::manager::for_a_person;
use crate::packages::admin::Owned;

/// How many that were found can still be approved. Each is a folder on disk.
const HELD_MOST: usize = 8;

/// What the owner has seen and not yet said yes to, the newest last.
#[derive(Default)]
pub(super) struct Packing(Mutex<Held>);

#[derive(Default)]
struct Held {
    offers: VecDeque<(String, Box<dyn PackageOffer>)>,
    /// How many there were.
    given: u64,
}

impl Packing {
    /// Keep `offer`, and give back what names it, in this process and in no other.
    fn hold(&self, offer: Box<dyn PackageOffer>) -> String {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.given += 1;
        let now = jiff::Timestamp::now().as_nanosecond();
        let seen = format!("{now}-{}", held.given);
        held.offers.push_back((seen.clone(), offer));
        let last = held.offers.len() > HELD_MOST;
        let dropped = last.then(|| held.offers.pop_front());
        drop(held);
        // That deletes its folder.
        drop(dropped);
        seen
    }

    fn take(&self, seen: &str) -> Option<Box<dyn PackageOffer>> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = held.offers.iter().position(|(name, _)| name == seen)?;
        held.offers.remove(at).map(|(_, offer)| offer)
    }
}

impl App {
    /// The owner's Agent Plugins, which no project has a say in.
    fn packages(&self) -> Result<Owned> {
        for_a_person("no Agent Plugin is changed").map_err(refusal)?;
        let sources = self.sources(None, ProjectConfigPolicy::UserOnly)?;
        Ok(Owned::new(sources))
    }
}

pub(super) async fn list(app: Arc<App>, _: ListPackages) -> Result<InstalledPackages> {
    let packages = app.packages()?.packages().await.map_err(refusal)?;
    Ok(InstalledPackages::new(packages))
}

pub(super) async fn find(app: Arc<App>, asked: FindPackage) -> Result<PackageFinding> {
    let cwd = match &asked.cwd {
        Some(cwd) => whole(cwd)?,
        None => app.home.clone(),
    };
    let owned = app.packages()?;
    let found = owned.find_package(&asked.source, asked.name.as_deref(), &cwd);
    match found.await.map_err(refusal)? {
        PackageFound::One(offer) => {
            let about = offer.about().clone();
            let seen = SeenPackage::new(app.packing.hold(offer), about);
            Ok(PackageFinding::One(Box::new(seen)))
        }
        PackageFound::Several(shelf) => Ok(PackageFinding::Several {
            packages: shelf.packages().to_vec(),
        }),
        _ => Err(unknown()),
    }
}

pub(super) async fn find_update(
    app: Arc<App>,
    asked: FindPackageUpdate,
) -> Result<PackageUpdateFinding> {
    let owned = app.packages()?;
    let found = owned.find_update(&asked.name, asked.latest).await;
    Ok(match found.map_err(refusal)? {
        PackageUpdate::Current => PackageUpdateFinding::Current,
        PackageUpdate::Held(at) => PackageUpdateFinding::Held { at },
        PackageUpdate::TooYoung(from) => PackageUpdateFinding::TooYoung { from },
        PackageUpdate::Ready(offer, difference) => {
            let about = offer.about().clone();
            let seen = SeenPackageUpdate::new(app.packing.hold(offer), about, *difference);
            PackageUpdateFinding::Ready(Box::new(seen))
        }
        _ => return Err(unknown()),
    })
}

pub(super) async fn approve(app: Arc<App>, asked: ApprovePackage) -> Result<EmptyResult> {
    for_a_person("no Agent Plugin is approved").map_err(refusal)?;
    let Some(offer) = app.packing.take(&asked.seen) else {
        return Err(RpcError::of(
            ErrorCode::Changed,
            "this version of the Agent Plugin is not at hand any more",
            "find it again and show what is in it now",
        ));
    };
    let named = &offer.about().variables;
    let unknown = |variable: &&String| named.iter().all(|it| it.name != **variable);
    if let Some(variable) = asked.variables.iter().find(unknown) {
        let problem = format!("the Agent Plugin does not name the variable {variable}");
        return Err(refusal(Error::Invalid(problem)));
    }
    let answers = PackageAnswers::new(asked.variables, asked.install_packages);
    offer.install(answers).await.map_err(refusal)?;
    Ok(EmptyResult::new())
}

pub(super) async fn set(app: Arc<App>, asked: ChangePackage) -> Result<EmptyResult> {
    let owned = app.packages()?;
    let changed = owned.change_package(&asked.name, asked.setting).await;
    changed.map_err(refusal)?;
    Ok(EmptyResult::new())
}

pub(super) async fn remove(app: Arc<App>, asked: RemovePackage) -> Result<EmptyResult> {
    let owned = app.packages()?;
    let removed = owned.remove_package(&asked.name, asked.saved).await;
    removed.map_err(refusal)?;
    Ok(EmptyResult::new())
}

fn unknown() -> RpcError {
    refusal(Error::Other("this Servo does not know the answer".into()))
}
