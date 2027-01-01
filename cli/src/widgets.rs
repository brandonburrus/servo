//! What the widgets plugin asks of its host: a sandbox for each program that holds it to what
//! the owner said yes to, what all sessions cost, and how much memory a program takes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Error, Executor, ReadScope, Result, SpawnSpec, Stdin, WidgetChild, WidgetCosts, WidgetHost,
    WidgetRun,
};

use crate::args::Fail;
use crate::automation::host::{apart, owners};
use crate::automation::runner::{self, Needs};
use crate::automation::script::{Setup, roots, theirs};
use crate::manager::failed;
use crate::sandbox::{self, SandboxPaths};
use crate::{memory, sessions, usage};

/// The programs of the system and what they are made of. A widget can start any of them, in
/// the same sandbox.
#[cfg(target_os = "macos")]
pub(crate) const SYSTEM: [&str; 20] = [
    "/bin",
    "/sbin",
    "/usr/bin",
    "/usr/sbin",
    "/usr/lib",
    "/usr/libexec",
    "/usr/share",
    "/private/var/select",
    "/System",
    "/Library/Developer/CommandLineTools",
    "/Library/Frameworks",
    "/opt/homebrew/bin",
    "/opt/homebrew/opt",
    "/opt/homebrew/Cellar",
    "/opt/homebrew/lib",
    "/opt/homebrew/share",
    "/usr/local/bin",
    "/usr/local/Cellar",
    "/usr/local/lib",
    "/nix/store",
];
/// The sandbox of Linux has them in every view.
#[cfg(not(target_os = "macos"))]
pub(crate) const SYSTEM: [&str; 0] = [];

/// When a program last changed, where it is, and what it needs.
type Program = (Option<SystemTime>, PathBuf, Needs);

/// Starts widgets.
#[derive(Clone, Default)]
pub(crate) struct Host {
    /// What each program needs, which takes a while to find out, for as long as the program
    /// that its name leads to stays the same.
    programs: Arc<Mutex<HashMap<PathBuf, Program>>>,
}

impl Host {
    fn program(&self, run: &WidgetRun, home: &Path) -> std::result::Result<(PathBuf, Needs), Fail> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let changed = |file: &Path| {
            std::fs::metadata(file)
                .and_then(|meta| meta.modified())
                .ok()
        };
        let bad = |why| Fail::new(why, "name another program in `run` of widget.json");
        let named = runner::named(&run.program, &run.cwd, home, &path).map_err(bad)?;
        let mut programs = self.programs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, program, needs)) = programs.get(&named)
            && at.is_some()
            && *at == changed(&named)
            && program.is_file()
        {
            return Ok((program.clone(), needs.clone()));
        }
        let found = runner::of_widget(&named, &run.cwd, home).map_err(bad)?;
        let kept = (changed(&named), found.0.clone(), found.1.clone());
        programs.insert(named, kept);
        Ok(found)
    }

    /// What starts `run`, and in which sandbox.
    fn ready(&self, run: &WidgetRun) -> std::result::Result<(Arc<dyn Executor>, SpawnSpec), Fail> {
        let setup = Setup::read()?;
        let factory = setup.closes().ok_or_else(no_sandbox)?;
        let (program, needs) = self.program(run, setup.servo_home()?)?;
        let mut env = theirs();
        let mut give = |name: &str, value: &Path| {
            env.push((name.to_owned(), value.display().to_string()));
        };
        give("TMPDIR", &run.state);
        give("OPENSSL_CONF", Path::new("/dev/null"));
        if !run.sites.is_empty() {
            // Without it Node does not look for a proxy.
            give("NODE_USE_ENV_PROXY", Path::new("1"));
            let roots = roots(&run.whole)?;
            give("SSL_CERT_FILE", &roots);
            give("NODE_EXTRA_CA_CERTS", &roots);
        }
        let paths = SandboxPaths {
            cwd: run.state.clone(),
            ..setup.paths.clone()
        };
        let mut context = sandbox::context(&setup.sandbox, &paths);
        context.read_deny.extend(needs.closed);
        context.read_deny.extend(run.closed.iter().cloned());
        context.temp_dir.clone_from(&run.state);
        let reads = needs
            .reads
            .into_iter()
            .chain(SYSTEM.map(PathBuf::from))
            .chain(run.project.clone());
        let context = context
            .with_session_dir(Some(run.whole.clone()))
            .with_policy(setup.reaches(&run.sites))
            .with_reads_denials(false)
            .with_reads(ReadScope::Only(reads.collect()));
        let failed =
            |error: Error| Fail::new(error.message().to_owned(), "servo sandbox status says more");
        let executor = factory.create(&context).map_err(failed)?;
        let spec = SpawnSpec::new(program.display().to_string(), &run.files)
            .with_args(run.args.clone())
            .with_env(env)
            .with_stdin(Stdin::Piped)
            .with_errors_apart(true);
        Ok((executor, spec))
    }
}

fn no_sandbox() -> Fail {
    Fail::new(
        "the sandbox is off, or this system has none that closes files",
        "servo sandbox status says more",
    )
}

#[async_trait]
impl WidgetHost for Host {
    fn servo_home(&self) -> Result<PathBuf> {
        sessions::home().map_err(failed)
    }

    async fn holds(&self) -> Result<()> {
        apart(|| match Setup::read()?.closes() {
            Some(_) => Ok(()),
            None => Err(no_sandbox()),
        })
        .await
    }

    async fn start(&self, run: WidgetRun) -> Result<WidgetChild> {
        let host = self.clone();
        let (executor, spec) = apart(move || host.ready(&run)).await?;
        executor.prepare().await;
        Ok(WidgetChild::new(executor.spawn(spec)?, executor))
    }

    async fn costs(&self) -> Result<WidgetCosts> {
        apart(|| {
            let (store, _) = sessions::store()?;
            let prices = owners()?.prompt_setup().pricing;
            usage::costs(&store, &prices, jiff::Timestamp::now())
        })
        .await
    }

    async fn memory(&self, pids: &[u32]) -> Vec<(u32, u64)> {
        let pids = pids.to_vec();
        let taken = apart(move || Ok(memory::with_children(&pids)));
        taken.await.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
