//! Runs a check script: with nothing of the owner's but what its automation names, in a
//! sandbox made for it where there is one, and for a minute at most.

use std::fs;
use std::net::ToSocketAddrs as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "linux"))]
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use servo_agent_core::{LocalExecutor, PluginSet, ProjectConfigPolicy, SandboxConfig};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{
    AUTOMATIONS_DIR, CheckScript, Checked, Executor, ExecutorFactory, HostPort, NetworkMode,
    NetworkPolicy, ReadScope, Runner, SESSION_TMP_DIR, Signal, SpawnSpec, check_variable,
};
use tokio::io::AsyncReadExt as _;

use super::host::{apart, owners};
use super::runner::{self, Needs};
use crate::app::{self, Given};
use crate::args::Fail;
use crate::sandbox::{self, SandboxPaths};
use crate::secrets;
use crate::verbs::Load;

/// How long a script has.
const TIME: Duration = Duration::from_secs(60);

/// How much a script can print.
const PRINTED: usize = 16 * 1024 * 1024;

/// How much of the end of what it says on standard error is kept.
const SAID: usize = 4 * 1024;

/// How long the certificates of the system are good for, once they are written out.
const ROOTS_LAST: Duration = Duration::from_secs(24 * 60 * 60);

/// How old the folder of a trial is that was cut off.
const TRIALS_LAST: Duration = Duration::from_secs(24 * 60 * 60);

const CHECKS_DIR: &str = "checks";
const ROOTS_FILE: &str = "roots.pem";
const SAID_FILE: &str = "error";
const GUARD_FILE: &str = "process";

/// The owner's variables that a script gets.
const THEIRS: [&str; 4] = ["PATH", "HOME", "LANG", "TZ"];

/// What a stored value reads as wherever a script prints it.
const HIDDEN: &str = "[secret]";

/// The owner's settings that a script or a widget runs under. No project has a say in it.
pub(crate) struct Setup {
    plugins: PluginSet,
    pub(crate) sandbox: SandboxConfig,
    pub(crate) paths: SandboxPaths,
}

impl Setup {
    pub(crate) fn read() -> Result<Self, Fail> {
        let loaded = owners()?;
        let setup = loaded.sandbox_setup();
        let (sources, _, plugins) = app::load_at(
            None,
            ProjectConfigPolicy::UserOnly,
            Load::Listing,
            &Given::default(),
        )?;
        Ok(Self {
            plugins,
            sandbox: setup.sandbox,
            paths: SandboxPaths::of(&sources)?,
        })
    }

    /// What makes the sandbox of a script, when the owner's own sandbox can.
    pub(crate) fn closes(&self) -> Option<&dyn ExecutorFactory> {
        let factory = self.plugins.executor(&self.sandbox.mode)?.item();
        (factory.availability().is_ok() && factory.enforces_read_scope()).then_some(factory)
    }

    /// The network of a program that reaches only `hosts`, over HTTPS.
    pub(crate) fn reaches(&self, hosts: &[String]) -> NetworkPolicy {
        if hosts.is_empty() {
            return NetworkPolicy::default().with_mode(NetworkMode::Off);
        }
        let hosts = hosts.iter().filter_map(|host| HostPort::parse(host));
        let hosts = hosts.map(|mut host| {
            host.port = Some(443);
            host
        });
        NetworkPolicy::default()
            .with_mode(NetworkMode::Allowlist)
            .with_allow(hosts.collect())
            // What the owner denies stays denied.
            .with_deny(self.sandbox.network.deny.clone())
    }

    pub(crate) fn servo_home(&self) -> Result<&Path, Fail> {
        let home = self.paths.servo_home.as_deref();
        home.ok_or_else(|| Fail::new("the home folder is not known", "set HOME"))
    }
}

/// The program that the first line of a script names, for work in `cwd`.
pub(super) fn runner(line: &str, cwd: &Path) -> Result<Runner, Fail> {
    let setup = Setup::read()?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = runner::find(line, cwd, setup.servo_home()?, &path);
    let found = found.map_err(|why| Fail::new(why, "change the first line of the script"))?;
    Ok(found.with_confined(setup.closes().is_some()))
}

/// Run `check` once.
pub(super) async fn check(check: CheckScript) -> Result<Checked, Fail> {
    let hosts = check.hosts.clone();
    let failed =
        |error: servo_agent_plugin_sdk::Error| Fail::new(error.to_string(), "try it again");
    let ready = apart(move || Ready::new(&check)).await.map_err(failed)?;
    let ready = match ready {
        Ok(ready) => ready,
        Err(outcome) => return Ok(outcome),
    };
    let trial = ready.trial.clone();
    let checked = ready.run().await;
    if let Some(folder) = trial {
        let _ = fs::remove_dir_all(folder);
    }
    let checked = checked.map_err(failed)?;
    if hosts.is_empty() || !matches!(checked, Checked::Failed { .. }) {
        return Ok(checked);
    }
    let offline = apart(move || Ok(!hosts.iter().any(|host| is_known(host)))).await;
    match offline.map_err(failed)? {
        true => Ok(Checked::Offline),
        false => Ok(checked),
    }
}

/// Whether there is an address for `host`, and so a network.
fn is_known(host: &str) -> bool {
    let host = HostPort::parse(host)
        .map(|host| host.host)
        .unwrap_or_default();
    let name = host.strip_prefix("*.").unwrap_or(&host);
    (name, 443)
        .to_socket_addrs()
        .is_ok_and(|mut found| found.next().is_some())
}

/// A script that only has to be started.
struct Ready {
    executor: Arc<dyn Executor>,
    spec: SpawnSpec,
    guard: PathBuf,
    said: PathBuf,
    hidden: Vec<String>,
    /// Its folder, when that is to go again.
    trial: Option<PathBuf>,
}

impl Ready {
    fn new(check: &CheckScript) -> Result<Result<Self, Checked>, Fail> {
        let program = match runner::current(&check.runner) {
            Ok(program) => program,
            Err(why) => return Ok(Err(Checked::Changed(why))),
        };
        let setup = Setup::read()?;
        let factory = setup.closes();
        if check.runner.confined && factory.is_none() {
            let how = "did not run, because the sandbox that you approved it with is off";
            return Ok(Err(Checked::Failed {
                how: how.to_owned(),
                said: String::new(),
            }));
        }
        let folder = Folder::of(setup.servo_home()?, check)?;

        let mut hidden = Vec::new();
        let mut env = theirs();
        for name in &check.secrets {
            let store = secrets::store_of(&setup.plugins)?;
            let value = store.get(name).map_err(secrets::store_error)?;
            let Some(value) = value else {
                return Ok(Err(Checked::Failed {
                    how: format!("did not run, because there is no secret {name}"),
                    said: String::new(),
                }));
            };
            let value = value.expose_secret().to_owned();
            env.push((check_variable(name), value.clone()));
            hidden.push(value);
        }
        let mut give = |name: &str, value: &Path| {
            env.push((name.to_owned(), value.display().to_string()));
        };
        give("SERVO_AUTOMATION_STATE", &folder.notes);
        give("TMPDIR", &folder.temporary);
        let has_hosts = !check.hosts.is_empty();
        if has_hosts {
            // Without it Node does not look for a proxy.
            give("NODE_USE_ENV_PROXY", Path::new("1"));
        }

        let executor = match factory.filter(|_| check.runner.confined) {
            Some(factory) => {
                give("OPENSSL_CONF", Path::new("/dev/null"));
                if has_hosts {
                    let roots = roots(&folder.whole)?;
                    give("SSL_CERT_FILE", &roots);
                    give("NODE_EXTRA_CA_CERTS", &roots);
                }
                let needs = runner::needs(&program)
                    .map_err(|why| Fail::new(why, "run the script yourself to see why"))?;
                let context = context(&setup, check, &folder, needs);
                factory.create(&context)
            }
            // As any program of the owner's, which the page that they approved says.
            None => Ok(Arc::new(LocalExecutor::new()) as Arc<dyn Executor>),
        };
        let failed = |error: servo_agent_plugin_sdk::Error| {
            Fail::new(error.to_string(), "servo sandbox status says more")
        };
        let executor = executor.map_err(failed)?;
        // One that Servo left behind as it was stopped.
        let guard = folder.whole.join(GUARD_FILE);
        let _ = executor.reap(&guard);
        let said = folder.whole.join(SAID_FILE);
        let mut args = check.runner.args.clone();
        args.push(folder.script.display().to_string());
        let spec = SpawnSpec::new(program.display().to_string(), &folder.notes)
            .with_args(args)
            .with_env(env)
            .with_stderr(Some(said.clone()));
        Ok(Ok(Self {
            executor,
            spec,
            guard,
            said,
            hidden,
            trial: check.trial.then_some(folder.whole),
        }))
    }

    async fn run(self) -> servo_agent_plugin_sdk::Result<Checked> {
        self.executor.prepare().await;
        let mut child = self.executor.spawn(self.spec)?;
        let _ = child.guard(&self.guard);
        let mut output = child.output();
        let mut printed = Vec::new();
        let most = PRINTED as u64 + 1;
        let ended = tokio::time::timeout(TIME, async {
            // The end of what it prints comes first: one that goes on in the background
            // has the output too.
            let read = (&mut output).take(most).read_to_end(&mut printed).await;
            match read {
                Ok(_) if printed.len() > PRINTED => None,
                _ => Some(child.wait().await),
            }
        })
        .await;
        // Whatever it left behind goes with it.
        let _ = child.signal_group(Signal::Kill);
        let is_over = matches!(ended, Ok(Some(_)));
        let how = match ended {
            Ok(Some(status)) if status.as_ref().is_ok_and(|status| status.success()) => None,
            Ok(Some(Ok(status))) => Some(match (status.code, status.signal) {
                (Some(code), _) => format!("failed with exit code {code}"),
                (None, Some(signal)) => format!("was ended by signal {signal}"),
                (None, None) => "failed".to_owned(),
            }),
            Ok(Some(Err(error))) => return Err(error),
            Ok(None) => Some(format!("printed more than {} MiB", PRINTED / 1024 / 1024)),
            Err(_) => Some(format!("took longer than {} seconds", TIME.as_secs())),
        };
        if !is_over {
            let _ = child.wait().await;
        }
        let _ = fs::remove_file(&self.guard);
        let hide = |mut text: String| {
            for value in self.hidden.iter().filter(|value| !value.is_empty()) {
                text = text.replace(value, HIDDEN);
            }
            text
        };
        Ok(match how {
            None => Checked::Printed(hide(String::from_utf8_lossy(&printed).into_owned())),
            Some(how) => {
                let said = fs::read(&self.said).unwrap_or_default();
                // Hidden before it is cut, which could leave half of a value.
                let said = hide(String::from_utf8_lossy(&said).into_owned());
                let from = said.ceil_char_boundary(said.len().saturating_sub(SAID));
                Checked::Failed {
                    how,
                    said: said[from..].trim().to_owned(),
                }
            }
        })
    }
}

/// Where a check has what is its own. No command of a session can reach it.
struct Folder {
    whole: PathBuf,
    script: PathBuf,
    /// The only part that the script can write.
    notes: PathBuf,
    temporary: PathBuf,
}

impl Folder {
    /// The folder of `check`, with the approved text of its script in it.
    fn of(servo_home: &Path, check: &CheckScript) -> Result<Self, Fail> {
        let whole = servo_home.join(AUTOMATIONS_DIR).join(CHECKS_DIR);
        let kept = whole.join(&check.automation);
        // No automation can have such a name. It is apart, because the service can run the same
        // check meanwhile, and what a trial notes is not to count.
        let whole = match check.trial {
            true => trial(&whole, &check.automation).map_err(|error| no_folder(&whole, &error))?,
            false => kept.clone(),
        };
        let notes = whole.join(SESSION_TMP_DIR);
        let folder = Self {
            script: whole.join(&check.file),
            temporary: notes.join("tmp"),
            notes,
            whole,
        };
        let made = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder.temporary);
        let made = made.and_then(|()| match check.trial {
            true => copy(&kept.join(SESSION_TMP_DIR), &folder.notes),
            false => Ok(()),
        });
        made.and_then(|()| files::replace(&folder.script, check.text.as_bytes()))
            .map_err(|error| no_folder(&folder.whole, &error))?;
        Ok(folder)
    }
}

/// A folder in `checks` for one trial of a check of `automation`, which no other has. Those that
/// a trial left behind which was cut off are taken away.
fn trial(checks: &Path, automation: &str) -> std::io::Result<PathBuf> {
    let name = format!("{automation}.test.");
    files::private_dir(checks)?;
    for old in fs::read_dir(checks)?.flatten() {
        let is_one = old.file_name().to_string_lossy().starts_with(&name);
        let at = old.metadata().and_then(|meta| meta.modified()).ok();
        let age = at.and_then(|at| at.elapsed().ok());
        if is_one && age.is_some_and(|age| age > TRIALS_LAST) {
            let _ = fs::remove_dir_all(old.path());
        }
    }
    let folder = tempfile::Builder::new().prefix(&name).tempdir_in(checks)?;
    Ok(folder.keep())
}

/// The variables of the owner that a script or a widget gets.
pub(crate) fn theirs() -> Vec<(String, String)> {
    THEIRS
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), std::env::var(name).ok()?)))
        .collect()
}

/// The certificates that the system trusts, in a file in `folder`. A program in the sandbox
/// cannot ask the keychain of macOS for them, or read the folder where Linux has them.
pub(crate) fn roots(folder: &Path) -> Result<PathBuf, Fail> {
    let file = folder.join(ROOTS_FILE);
    let written = fs::metadata(&file).and_then(|meta| meta.modified());
    let age = written
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok());
    if age.is_some_and(|age| age < ROOTS_LAST) {
        return Ok(file);
    }
    let trusted = trusted().map_err(|error| no_folder(&file, &error))?;
    files::replace(&file, &trusted).map_err(|error| no_folder(&file, &error))?;
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
fn trusted() -> std::io::Result<Vec<u8>> {
    const KEYCHAIN: &str = "/System/Library/Keychains/SystemRootCertificates.keychain";
    let asked = Command::new("/usr/bin/security")
        .args(["find-certificate", "-a", "-p", KEYCHAIN])
        .stdin(Stdio::null())
        .output()?;
    Ok(asked.stdout)
}

#[cfg(target_os = "linux")]
fn trusted() -> std::io::Result<Vec<u8>> {
    // Debian and Arch, Fedora, openSUSE, and Alpine.
    const FILES: [&str; 4] = [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem",
        "/etc/ssl/cert.pem",
    ];
    let file = FILES.into_iter().find(|file| Path::new(file).is_file());
    fs::read(file.unwrap_or(FILES[0]))
}

/// Copy the files and folders of `from` into `to`, without links.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let (kind, to) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&to)?;
            copy(&entry.path(), &to)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

fn no_folder(path: &Path, error: &std::io::Error) -> Fail {
    Fail::new(
        format!("{} could not be written: {error}", path.display()),
        "check that there is space on the disk",
    )
}

/// What the sandbox of `check` is made from.
fn context(
    setup: &Setup,
    check: &CheckScript,
    folder: &Folder,
    needs: Needs,
) -> servo_agent_plugin_sdk::ExecutorContext {
    let policy = setup.reaches(&check.hosts);
    let paths = SandboxPaths {
        cwd: folder.notes.clone(),
        ..setup.paths.clone()
    };
    let mut context = sandbox::context(&setup.sandbox, &paths);
    context.read_deny.extend(needs.closed);
    context.temp_dir = folder.notes.clone();
    let reads = needs.reads.into_iter().chain(check.reads.iter().cloned());
    context
        .with_session_dir(Some(folder.whole.clone()))
        .with_policy(policy)
        .with_reads_denials(false)
        .with_reads(ReadScope::Only(reads.collect()))
}

#[cfg(test)]
mod tests;
