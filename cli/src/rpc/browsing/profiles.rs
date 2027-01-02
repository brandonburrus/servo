//! The profiles of the browser: what each project has in its own, and how it is deleted.
//!
//! Chromium keeps a profile open until the app ends, so one that is cleared gives way to another
//! folder at once, and what may be left of the old one goes before Chromium starts again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use servo_agent_core::{
    GrantedSite, LoadedConfig, ProjectConfigPolicy, ProjectRoot, SessionStore, forget_granted_site,
    granted_sites, sha256_hex,
};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::EmptyResult;
use servo_agent_plugin_sdk::protocol::rpc::{
    BrowserConfigSite, BrowserProject, BrowserProjects, BrowserSite, ClearBrowser,
    ForgetBrowserSite, ReadBrowserProjects,
};
use servo_agent_plugin_sdk::{BROWSER_DIR, ErrorCode, RpcError, SessionId};

use super::invalid;
use super::tabs::has;
use crate::rpc::App;
use crate::rpc::workspaces::{Result, Roots, beside};
use crate::uninstall::is_session;

/// Which profiles were cleared, and how often.
const CLEARED: &str = "cleared.json";
/// The most bytes of it.
const CLEARED_MOST: u64 = 4 * 1024 * 1024;
const OF_PROJECT: &str = "project-";
const OF_SESSION: &str = "session-";
/// Part of every Mac. It is not looked for in `PATH`, where a project could have put another.
const SQLITE: &str = "/usr/bin/sqlite3";

fn folder(home: &Path) -> PathBuf {
    home.join(BROWSER_DIR).join("chromium")
}

fn cleared(home: &Path) -> std::io::Result<BTreeMap<String, u32>> {
    let kept = files::read_json(&home.join(BROWSER_DIR).join(CLEARED), CLEARED_MOST)?;
    Ok(kept.unwrap_or_default())
}

/// The checkout whose sign-ins `project` has: a worktree has those of its project.
pub(super) fn main_checkout(project: &Path) -> Result<PathBuf> {
    let root = ProjectRoot::resolve(project).map_err(|error| invalid(error.to_string()))?;
    Ok(root.main_checkout().as_path().to_path_buf())
}

fn first_name(root: &Path) -> String {
    let root = sha256_hex(root.as_os_str().as_encoded_bytes()).to_string();
    format!("{OF_PROJECT}{}", &root[..32])
}

fn after(name: &str, times: u32) -> String {
    match times {
        0 => name.to_owned(),
        times => format!("{name}-{times}"),
    }
}

/// The profile of the project at `root`.
pub(super) fn name(home: &Path, root: &Path) -> String {
    let name = first_name(root);
    let times = cleared(home).ok();
    let times = times.and_then(|all| all.get(&name).copied());
    let times = times.unwrap_or_default();
    after(&name, times)
}

pub(in crate::rpc) async fn read(
    app: Arc<App>,
    asked: ReadBrowserProjects,
) -> Result<BrowserProjects> {
    beside(move || {
        let granted = granted(&app.home);
        let used = used(&app, &asked.without);
        let projects = asked.projects.iter();
        let found = projects.filter_map(|project| about(&app, project, &granted, &used).ok());
        Ok(BrowserProjects::new(found.collect()))
    })
    .await
}

/// What the owner allowed, each with the root it is for and the main checkout of that. A session in a
/// worktree has its own answers, and here they belong to its project.
fn granted(home: &Path) -> Vec<(PathBuf, PathBuf, Vec<GrantedSite>)> {
    let all = granted_sites(home).into_iter();
    // A worktree that is gone has no project any more.
    all.filter_map(|(root, sites)| Some((main_checkout(&root).ok()?, root, sites)))
        .collect()
}

/// The main checkouts that have a session beside those of `without`, or nothing when that
/// cannot be known.
fn used(app: &App, without: &[SessionId]) -> Option<BTreeSet<PathBuf>> {
    let listed = SessionStore::new(&app.home).list(None).ok()?;
    // One that cannot be read could be anybody's.
    if !listed.skipped.is_empty() {
        return None;
    }
    let mut roots = Roots::default();
    let others = listed.entries.iter();
    let others = others.filter(|it| it.parent_id.is_none() && !without.contains(&it.id));
    Some(others.map(|it| roots.of(Path::new(&it.cwd))).collect())
}

fn about(
    app: &App,
    project: &Path,
    granted: &[(PathBuf, PathBuf, Vec<GrantedSite>)],
    used: &Option<BTreeSet<PathBuf>>,
) -> Result<BrowserProject> {
    let root = main_checkout(project)?;
    let name = name(&app.home, &root);
    let profile = folder(&app.home).join(&name);
    let mut about = BrowserProject::new(project, name);
    about.bytes = size(&profile);
    about.cache_bytes = cache(&profile);
    about.cookies = cookies(&profile);
    about.is_unused = used.as_ref().is_some_and(|used| !used.contains(&root));
    let own = granted.iter().filter(|(main, ..)| *main == root);
    let mut sites = BTreeMap::new();
    for site in own.flat_map(|(.., sites)| sites) {
        let since = sites.entry(&site.site).or_insert(&site.since);
        // The first yes counts, and one without a date is older than any that has one.
        *since = (*since).min(&site.since);
    }
    about.sites = sites
        .into_iter()
        .map(|(site, since)| BrowserSite::new(site, since.clone()))
        .collect();
    // With a config that is broken the rest still shows.
    let sources = app.sources(Some(&root), ProjectConfigPolicy::IgnoreUntrusted);
    let config = sources.ok().and_then(|it| LoadedConfig::read(&it).ok());
    let rules = config.map(|it| it.sites()).unwrap_or_default().into_iter();
    about.config = rules
        .map(|(rule, file)| BrowserConfigSite::new(rule.site, rule.is_allowed, file))
        .collect();
    Ok(about)
}

fn size(path: &Path) -> u64 {
    let Ok(about) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !about.is_dir() {
        return about.len();
    }
    let inside = fs::read_dir(path).into_iter().flatten().flatten();
    inside.map(|entry| size(&entry.path())).sum()
}

/// What pages load again. Chromium keeps it in several folders beside what sites saved.
fn cache(profile: &Path) -> u64 {
    let inside = fs::read_dir(profile).into_iter().flatten().flatten();
    let caches = inside.filter(|entry| entry.file_name().to_string_lossy().ends_with("Cache"));
    caches.map(|entry| size(&entry.path())).sum()
}

/// The hosts with cookies in `profile`. Chromium writes them down within half a minute.
fn cookies(profile: &Path) -> Vec<String> {
    let files = ["Cookies", "Network/Cookies"].map(|name| profile.join(name));
    let Some(file) = files.iter().find(|file| file.is_file()) else {
        return Vec::new();
    };
    // Chromium holds a lock on it, which a file that nobody changes needs none of.
    let file = file.to_string_lossy();
    let file = file
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let said = Command::new(SQLITE)
        .args(["-batch", "-readonly", "-init", "/dev/null"])
        .arg(format!("file:{file}?immutable=1"))
        .arg("select distinct host_key from cookies")
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    said.map(|said| hosts(&String::from_utf8_lossy(&said.stdout)))
        .unwrap_or_default()
}

/// One host for each line, without the dot of a cookie that is for its subdomains too.
fn hosts(said: &str) -> Vec<String> {
    let mut hosts: Vec<String> = said
        .lines()
        .map(|line| line.trim().trim_start_matches('.').to_owned())
        .filter(|host| !host.is_empty())
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    hosts
}

pub(in crate::rpc) async fn forget(app: Arc<App>, asked: ForgetBrowserSite) -> Result<EmptyResult> {
    beside(move || {
        let main = main_checkout(&asked.project)?;
        let own = granted(&app.home).into_iter().filter(|it| it.0 == main);
        for (_, root, _) in own {
            let done = forget_granted_site(&app.home, &root, &asked.site);
            done.map_err(|why| {
                RpcError::of(
                    ErrorCode::Other,
                    why,
                    "free some disk space, then try again",
                )
            })?;
        }
        Ok(EmptyResult::default())
    })
    .await
}

pub(in crate::rpc) async fn clear(app: Arc<App>, asked: ClearBrowser) -> Result<EmptyResult> {
    let home = app.home.clone();
    let old = beside(move || {
        let first = first_name(&main_checkout(&asked.project)?);
        clear_named(&home, &first).map_err(|error| {
            RpcError::of(
                ErrorCode::Other,
                format!("the browser could not be cleared: {error}"),
                "free some disk space, then try again",
            )
        })
    })
    .await?;
    app.browsing.profiles.all().remove(&old);
    Ok(EmptyResult::default())
}

/// Have the profile that began as `first` begin again, and give back what it was called.
fn clear_named(home: &Path, first: &str) -> std::io::Result<String> {
    // One that cannot be read is not written over: a profile that was cleared would be back.
    let mut all = cleared(home)?;
    let times = all.entry(first.to_owned()).or_default();
    let old = after(first, *times);
    *times += 1;
    files::private_dir(&home.join(BROWSER_DIR))?;
    files::replace(
        &home.join(BROWSER_DIR).join(CLEARED),
        &serde_json::to_vec(&all)?,
    )?;
    // What Chromium still writes there goes with the next start.
    let _ = fs::remove_dir_all(folder(home).join(&old));
    Ok(old)
}

/// Delete the profiles that were cleared, and those of the servers of sessions that are gone.
/// Chromium must not run.
pub(super) fn sweep(home: &Path) {
    let cleared = cleared(home).unwrap_or_default();
    for entry in fs::read_dir(folder(home)).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_over = name.to_str().is_some_and(|name| {
            if let Some(rest) = name.strip_prefix(OF_SESSION) {
                let id = rest.split('-').next().unwrap_or_default();
                return is_session(id) && !has(home, &SessionId::from(id));
            }
            let Some(rest) = name.strip_prefix(OF_PROJECT) else {
                return false;
            };
            let root = rest.split('-').next().unwrap_or_default();
            let first = format!("{OF_PROJECT}{root}");
            cleared
                .get(&first)
                .is_some_and(|times| name != after(&first, *times))
        });
        if is_over {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "01K7ZJ4Q8W3N5R6T7V8X9Y0Z1A";

    #[test]
    fn a_cleared_profile_begins_again_and_what_is_left_of_the_old_one_goes() {
        let home = tempfile::tempdir().expect("a folder");
        let home = home.path();
        let root = home.join("project");
        let old = name(home, &root);
        let make = |name: &str| {
            fs::create_dir_all(folder(home).join(name)).expect("made");
            fs::write(folder(home).join(name).join("Cache"), "1234").expect("written");
        };
        make(&old);
        fs::write(folder(home).join(&old).join("Cookies"), "12").expect("written");
        assert_eq!(size(&folder(home).join(&old)), 6);
        assert_eq!(cache(&folder(home).join(&old)), 4);

        assert_eq!(clear_named(home, &old).expect("cleared"), old);
        let next = name(home, &root);
        assert_eq!(next, format!("{old}-1"));
        assert!(!folder(home).join(&old).exists());

        // Chromium wrote there once more before it ended.
        for name in [old.as_str(), next.as_str(), "session-x-1", "Default"] {
            make(name);
        }
        make(&format!("session-{SESSION}-0123456789ab"));
        sweep(home);
        let left = fs::read_dir(folder(home)).expect("read").flatten();
        let mut left: Vec<_> = left
            .map(|it| it.file_name().into_string().expect("a name"))
            .collect();
        left.sort();
        assert_eq!(left, ["Default", next.as_str(), "session-x-1"]);
    }

    #[test]
    fn a_host_with_several_kinds_of_cookies_is_one() {
        assert_eq!(
            hosts(".github.com\ngithub.com\n\nan.example\n"),
            ["an.example", "github.com"]
        );
    }
}
