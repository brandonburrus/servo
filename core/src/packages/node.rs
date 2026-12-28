//! The npm and Bun packages that a package lists and does not bring.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use serde_json::{Map, Value};

use super::contents::{Dependencies, object, read_object};
use super::{PackageError, files};

/// The lockfiles that are read, the first that is there.
const LOCKFILES: [&str; 3] = ["bun.lock", "npm-shrinkwrap.json", "package-lock.json"];
/// Those of tools that Servo does not run.
const OTHER_LOCKFILES: [&str; 3] = ["bun.lockb", "yarn.lock", "pnpm-lock.yaml"];

/// What the package at `root` needs, or why it cannot be installed. `None` when it needs
/// nothing, or came with it.
pub(super) fn needed(root: &Path) -> Result<Option<Dependencies>, String> {
    let Some(manifest) = read_object(root, "package.json")? else {
        return Ok(None);
    };
    let direct = runtime(&manifest)?;
    if direct.is_empty() || root.join("node_modules").is_dir() {
        return Ok(None);
    }
    let Some(lockfile) = LOCKFILES.into_iter().find(|name| root.join(name).is_file()) else {
        let other = OTHER_LOCKFILES
            .into_iter()
            .find(|name| root.join(name).exists());
        return Err(match other {
            Some(other) => format!("Servo cannot read {other}, which pins their versions"),
            None => "no lockfile pins their versions".to_owned(),
        });
    };
    let text =
        files::read_text(root, lockfile).map_err(|problem| format!("{lockfile}: {problem}"))?;
    let text = text.unwrap_or_default();
    let checked = match lockfile {
        "bun.lock" => check_bun(&manifest, &text),
        _ => check_npm(&manifest, &text),
    };
    checked.map_err(|problem| format!("{lockfile}: {problem}"))?;
    Ok(Some(Dependencies {
        lockfile: lockfile.to_owned(),
        direct,
    }))
}

/// The names of the packages that `manifest` needs while it runs, sorted.
fn runtime(manifest: &Map<String, Value>) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for key in ["dependencies", "optionalDependencies"] {
        match manifest.get(key) {
            None => {}
            Some(Value::Object(entries)) => names.extend(entries.keys().cloned()),
            Some(_) => return Err(format!("{key} is not an object")),
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Whether a version is one that a registry has, and not a folder or a repository.
fn check_wanted(name: &str, version: &Value) -> Result<(), String> {
    let version = version.as_str().unwrap_or_default();
    let elsewhere = version.contains(':') || version.contains('/') || version.is_empty();
    match elsewhere {
        true => Err(format!("{name} does not come from a registry")),
        false => Ok(()),
    }
}

fn check_all_wanted(manifest: &Map<String, Value>) -> Result<(), String> {
    for key in ["dependencies", "optionalDependencies", "peerDependencies"] {
        let entries = manifest.get(key).and_then(Value::as_object);
        for (name, version) in entries.into_iter().flatten() {
            check_wanted(name, version)?;
        }
    }
    match manifest.contains_key("workspaces") {
        true => Err("it has workspaces".to_owned()),
        false => Ok(()),
    }
}

/// Whether two manifests need the same packages at the same versions.
fn same_wanted(one: &Map<String, Value>, other: &Map<String, Value>) -> bool {
    ["dependencies", "optionalDependencies"].iter().all(|key| {
        let of = |map: &Map<String, Value>| match map.get(*key) {
            Some(Value::Object(entries)) => entries.clone().into_iter().collect(),
            _ => BTreeMap::new(),
        };
        of(one) == of(other)
    })
}

/// Refuse an npm lockfile with anything but registry packages at exact versions.
fn check_npm(manifest: &Map<String, Value>, text: &str) -> Result<(), String> {
    check_all_wanted(manifest)?;
    if manifest.contains_key("overrides") {
        return Err("package.json has overrides".to_owned());
    }
    let lock = object(text)?;
    if !matches!(
        lock.get("lockfileVersion").and_then(Value::as_u64),
        Some(2 | 3)
    ) {
        return Err("Servo reads lockfileVersion 2 and 3".to_owned());
    }
    let packages = lock.get("packages").and_then(Value::as_object);
    let packages = packages.ok_or("it has no packages")?;
    let root = packages.get("").and_then(Value::as_object);
    if !root.is_some_and(|root| same_wanted(root, manifest)) {
        return Err("it does not have what package.json lists".to_owned());
    }
    for (path, package) in packages.iter().filter(|(path, _)| !path.is_empty()) {
        let safe = path.starts_with("node_modules/")
            && !path.split('/').any(|name| matches!(name, "" | "." | ".."));
        let linked = package.get("link").is_some();
        let resolved = package.get("resolved").and_then(Value::as_str);
        let exact = package.get("version").and_then(Value::as_str);
        let hashed = package.get("integrity").and_then(Value::as_str);
        let bundled = package.get("inBundle") == Some(&Value::Bool(true));
        if !safe || linked || exact.is_none_or(|version| version.contains(['/', ':'])) {
            return Err(format!("{path} does not come from a registry"));
        }
        if !bundled && (!resolved.is_some_and(is_https) || hashed.is_none()) {
            return Err(format!("{path} has no https address with a checksum"));
        }
    }
    Ok(())
}

fn is_https(address: &str) -> bool {
    reqwest::Url::parse(address)
        .is_ok_and(|url| url.scheme() == "https" && url.username().is_empty())
}

/// Refuse a Bun lockfile with anything but registry packages at exact versions.
fn check_bun(manifest: &Map<String, Value>, text: &str) -> Result<(), String> {
    check_all_wanted(manifest)?;
    for key in ["patchedDependencies", "overrides", "resolutions"] {
        if manifest.contains_key(key) {
            return Err(format!("package.json has {key}"));
        }
    }
    let lock = object(&without_trailing_commas(text))?;
    if !matches!(
        lock.get("lockfileVersion").and_then(Value::as_u64),
        Some(0..=2)
    ) {
        return Err("Servo reads lockfileVersion 0 to 2".to_owned());
    }
    for key in ["patchedDependencies", "overrides"] {
        if lock.contains_key(key) {
            return Err(format!("it has {key}"));
        }
    }
    let workspaces = lock.get("workspaces").and_then(Value::as_object);
    let root = workspaces
        .filter(|workspaces| workspaces.len() == 1)
        .and_then(|workspaces| workspaces.get(""))
        .and_then(Value::as_object);
    if !root.is_some_and(|root| same_wanted(root, manifest)) {
        return Err("it does not have what package.json lists".to_owned());
    }
    let packages = lock.get("packages").and_then(Value::as_object);
    for (name, package) in packages.into_iter().flatten() {
        // A registry package is [name@version, registry, details, checksum], and one from
        // anywhere else has fewer or a version that is an address.
        let entry = package.as_array().map(Vec::as_slice).unwrap_or_default();
        let [spec, registry, _, checksum] = entry else {
            return Err(format!("{name} does not come from a registry"));
        };
        let version = spec.as_str().and_then(|spec| spec.rsplit_once('@'));
        let exact = version.is_some_and(|(_, version)| {
            version.starts_with(|c: char| c.is_ascii_digit()) && !version.contains([':', '/'])
        });
        let registry = registry.as_str();
        let checked = checksum.as_str().is_some_and(|it| it.starts_with("sha"));
        if !exact || !checked || !registry.is_some_and(|it| it.is_empty() || is_https(it)) {
            return Err(format!("{name} does not come from a registry"));
        }
    }
    Ok(())
}

/// Whether the package at `new` needs exactly the packages that the one at `old` does. The
/// version of the package itself, which npm repeats in its lockfile, says nothing about that.
pub(super) fn needs_the_same(old: &Path, new: &Path, needed: &Dependencies) -> bool {
    let of = |root: &Path| {
        let mut manifest = wanted(read_object(root, "package.json").ok()??);
        let text = files::read_text(root, &needed.lockfile).ok()??;
        let mut lock = object(&without_trailing_commas(&text)).ok()?;
        let its_own = |map: &mut Map<String, Value>| {
            map.remove("name");
            map.remove("version");
        };
        its_own(&mut manifest);
        its_own(&mut lock);
        let roots = ["packages", "workspaces"];
        for root in roots {
            let entry = lock.get_mut(root).and_then(|entries| entries.get_mut(""));
            if let Some(Value::Object(entry)) = entry {
                its_own(entry);
            }
        }
        Some((manifest, lock))
    };
    of(old).is_some_and(|old| of(new) == Some(old))
}

/// The fields of `manifest` that have a say in what is installed.
fn wanted(manifest: Map<String, Value>) -> Map<String, Value> {
    let kept = manifest.into_iter().filter(|(key, _)| {
        let key = key.as_str();
        matches!(key, "name" | "version" | "engines")
            || key.ends_with("ependencies")
            || key == "peerDependenciesMeta"
    });
    kept.collect()
}

/// The programs that can install the packages, by the lockfile, and how they take exactly
/// what it pins and run nothing of it.
fn installer(lockfile: &str) -> (&'static str, &'static [&'static str]) {
    match lockfile {
        "bun.lock" => (
            "bun",
            &[
                "install",
                "--frozen-lockfile",
                "--ignore-scripts",
                "--production",
                "--no-progress",
                "--linker=hoisted",
            ],
        ),
        _ => (
            "npm",
            &[
                "ci",
                "--ignore-scripts",
                "--omit=dev",
                "--no-audit",
                "--no-fund",
                "--no-update-notifier",
            ],
        ),
    }
}

/// How long an install may take.
const PATIENCE: Duration = Duration::from_secs(60);

/// Install what `needed` lists into the package at `copy`, by way of `folder`, which must not
/// exist. The program that does it has the variables in `env` and no others.
///
/// It runs in a folder that holds the list and its lockfile alone, so that no settings of the
/// package, such as an `.npmrc` that names another registry, have a say.
pub(super) fn install(
    copy: &Path,
    folder: &Path,
    needed: &Dependencies,
    env: &BTreeMap<String, String>,
) -> Result<(), PackageError> {
    install_within(copy, folder, needed, env, PATIENCE)
}

fn install_within(
    copy: &Path,
    folder: &Path,
    needed: &Dependencies,
    env: &BTreeMap<String, String>,
    patience: Duration,
) -> Result<(), PackageError> {
    let (program, args) = installer(&needed.lockfile);
    let failed = |problem: String| {
        PackageError::new(
            format!("the packages it needs could not be installed: {problem}"),
            "add the plugin without them, or try again",
        )
    };
    let written = |error: std::io::Error| failed(format!("a file could not be written: {error}"));
    let manifest = read_object(copy, "package.json").map_err(failed)?;
    let manifest = wanted(manifest.unwrap_or_default());
    files::private_dir(folder).map_err(written)?;
    fs::write(
        folder.join("package.json"),
        Value::Object(manifest).to_string(),
    )
    .map_err(written)?;
    fs::copy(copy.join(&needed.lockfile), folder.join(&needed.lockfile)).map_err(written)?;

    let mut child = Command::new(program)
        .args(args)
        .current_dir(folder)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        // A group of its own, so that what it starts ends with it.
        .process_group(0)
        .spawn()
        .map_err(|error| failed(format!("{program} could not be run: {error}")))?;
    let errors = child.stderr.take();
    let errors = thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut errors) = errors {
            let _ = (&mut errors).take(64 * 1024).read_to_end(&mut kept);
            let _ = std::io::copy(&mut errors, &mut std::io::sink());
        }
        String::from_utf8_lossy(&kept).into_owned()
    });
    let deadline = Instant::now() + patience;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            waited => {
                if let Ok(group) = i32::try_from(child.id()) {
                    let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
                }
                let _ = child.wait();
                return Err(failed(match waited {
                    Err(error) => format!("{program} could not be waited for: {error}"),
                    Ok(_) => format!("{program} took longer than {} seconds", patience.as_secs()),
                }));
            }
        }
    };
    let errors = errors.join().unwrap_or_default();
    if !status.success() {
        let line = errors
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("it did not say why");
        let line: String = line.chars().filter(|c| !c.is_control()).take(300).collect();
        return Err(failed(format!("{program} failed: {line}")));
    }
    let installed = folder.join("node_modules");
    if !installed.is_dir() {
        return Err(failed(format!("{program} installed nothing")));
    }
    fs::rename(installed, copy.join("node_modules")).map_err(written)
}

/// `text` without the comma that Bun writes after the last entry of a list or an object.
fn without_trailing_commas(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    // Where the last comma went, while only white space followed it.
    let mut comma = None;
    for c in text.chars() {
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else {
            match c {
                ',' => comma = Some(kept.len()),
                ']' | '}' => {
                    if let Some(at) = comma.take() {
                        kept.remove(at);
                    }
                }
                c if c.is_whitespace() => {}
                _ => {
                    in_string = c == '"';
                    comma = None;
                }
            }
        }
        kept.push(c);
    }
    kept
}

#[cfg(test)]
mod tests;
