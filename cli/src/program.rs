//! Claude Code and Codex as agents: finding what the owner installed, asking it who it is,
//! and what it is started with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use servo_agent_core::{ChildRequest, ProgramFound, ProgramGrants, ProgramOpen, plugin_config};
use servo_agent_plugin_agents::{PLUGIN_ID as AGENTS, Program, Start};
use servo_agent_plugin_sdk::{
    AgentProgram, FoundProgram, FoundPrograms, HostContext, PluginConfig, ProgramLaunch,
    ProgramPlace, ProgramVersion, Warning, helpers,
};
use servo_agent_plugin_worktree::git::Checkout;

use crate::agent::{WORKTREE_MADE_AGAIN, blocking, worktree_note};
use crate::app;
use crate::args::Fail;
use crate::child::ChildSessions;
use crate::worktree::UNCOPIED;

/// The first argument of the process that joins a program with the socket of its agent.
/// Nobody types it, so no help names it.
pub(crate) const SIDE: &str = "__agent-side";

/// How long a program may take to say its version, or who is signed in.
const ANSWERS_WITHIN: Duration = Duration::from_secs(20);

/// The files that say how to work in a project, which neither program is let read by itself:
/// what else a project says about it could start programs and allow commands.
const CONTEXT_FILES: &[&str] = &["AGENTS.md", "CLAUDE.md"];

/// Pass lines between this process and the socket at `path`, until either side ends.
pub(crate) fn join(path: Option<std::ffi::OsString>) -> ExitCode {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    fn pass(mut from: impl Read, mut to: impl Write) {
        let mut held = [0; 8 * 1024];
        while let Ok(count @ 1..) = from.read(&mut held) {
            if to.write_all(&held[..count]).is_err() || to.flush().is_err() {
                return;
            }
        }
    }

    let joined = path.map(UnixStream::connect);
    let Some(Ok(socket)) = joined else {
        return ExitCode::FAILURE;
    };
    let Ok(back) = socket.try_clone() else {
        return ExitCode::FAILURE;
    };
    std::thread::spawn(move || {
        pass(std::io::stdin(), &back);
        // Nothing waits for more once nobody can ask.
        std::process::exit(0);
    });
    pass(socket, std::io::stdout());
    ExitCode::SUCCESS
}

/// The programs that are on the `PATH` of `env`, and what the owner said of each for the
/// project of `host`.
pub(crate) fn found(path: Option<&String>, host: &HostContext) -> FoundPrograms {
    let grants = host.servo_home().map(ProgramGrants::at);
    let cwd = host.cwd().unwrap_or(Path::new("/"));
    let programs = AgentProgram::ALL.into_iter().map(|program| {
        let allowed = grants.as_ref().zip(host.project_identity());
        let allowed = allowed.and_then(|(grants, root)| grants.allowed(root, program));
        FoundProgram::new(program, on_path(path, program, cwd), allowed)
    });
    FoundPrograms::new(programs.collect())
}

/// The first `program` on `path` that no command of a session could have put there, for work
/// in `cwd`.
fn on_path(path: Option<&String>, program: AgentProgram, cwd: &Path) -> Option<PathBuf> {
    let name = match program {
        AgentProgram::Codex => "codex",
        _ => "claude",
    };
    helpers::program::find_on(name, path?.as_ref(), cwd).ok()
}

/// `given` with a `PATH` that leaves out where commands can write, for work in `cwd`: the
/// program finds what it needs to start there too.
fn with_search_path(mut given: BTreeMap<String, String>, cwd: &Path) -> BTreeMap<String, String> {
    if let Some(path) = given.get_mut("PATH") {
        let kept = helpers::program::search_path_of(path.as_ref(), cwd);
        *path = kept.to_string_lossy().into_owned();
    }
    given
}

/// A program in the project of one session.
struct Here {
    program: Program,
    /// The environment that it gets.
    env: Vec<(String, String)>,
    host: HostContext,
}

impl ChildSessions {
    /// The program that `request` wants, as the config of `dir` has it.
    fn program_in(&self, request: &ChildRequest<'_>, dir: &Path) -> Result<Here, Fail> {
        let name = request.spec.program.ok_or_else(|| {
            Fail::new(
                "the agent is no program",
                "this is a servo bug; the agent was not started",
            )
        })?;
        let loaded = app::read_at(Some(dir), self.policy, &self.overrides)?;
        let selected = Some((request.parent_model, "the parent session's model"));
        let config = loaded.config(selected).map_err(app::fail_from)?;
        let sources = loaded.sources();
        let host = app::host_context(sources);
        let settings: PluginConfig = plugin_config(&config.plugins, AGENTS, &host);
        let path = host
            .extension::<FoundPrograms>()
            .and_then(|found| found.get(name)?.path.clone());
        let program = servo_agent_plugin_agents::program(&settings, name, path)
            .map_err(|error| Fail::new(error.message().to_owned(), "start another agent"))?;
        let env = program.environment(with_search_path(sources.env.clone(), &sources.cwd));
        Ok(Here { program, env, host })
    }

    pub(crate) async fn check_program(
        &self,
        request: &ChildRequest<'_>,
    ) -> Result<ProgramFound, Fail> {
        let dir = self.folder(request);
        if !dir.is_dir() {
            return Err(Fail::new(
                format!("the directory {} does not exist", dir.display()),
                "start the agent somewhere that does",
            ));
        }
        let Here { program, env, host } = self.program_in(request, &dir)?;
        let title = program.name.title();
        if host.project_refused() {
            return Err(Fail::new(
                format!("{title} works outside the sandbox, and this project is not trusted"),
                "the user can trust it with servo trust grant",
            ));
        }
        let allowed = host
            .extension::<FoundPrograms>()
            .and_then(|found| found.get(program.name)?.allowed);
        blocking(move || {
            let version = ask(&program, &env)?;
            Ok(ProgramFound {
                version,
                allowed,
                in_git: Checkout::detect(&dir).is_some(),
            })
        })
        .await
    }

    pub(crate) async fn keep_allowed(
        &self,
        cwd: &Path,
        program: AgentProgram,
        place: ProgramPlace,
    ) -> Result<(), Fail> {
        let sources = app::read_at(Some(cwd), self.policy, &self.overrides)?;
        let host = app::host_context(sources.sources());
        let home = host.servo_home().map(ProgramGrants::at);
        let root = host.project_identity().map(Path::to_path_buf);
        let Some((grants, root)) = home.zip(root) else {
            // There is nowhere to keep it, so the next start asks again.
            return Ok(());
        };
        blocking(move || {
            grants
                .allow(&root, program, place)
                .map_err(|error| Fail::new(error, "try again once that is fixed"))
        })
        .await
    }

    pub(crate) async fn launch(&self, open: ProgramOpen<'_>) -> Result<ProgramLaunch, Fail> {
        let recorded = open.recorded;
        let (dir, made, uncopied) = self.agent_folder(&open.child, recorded).await?;
        let Here { program, env, host } = self.program_in(&open.child, &dir)?;
        let checkout = Checkout::detect(&dir).map(|checkout| checkout.root);
        let mut project = vec![dir.clone()];
        project.extend(checkout.clone());
        project.extend(host.project_identity().map(Path::to_path_buf));
        // As it finds them, which is without the links on the way.
        let real = project
            .iter()
            .filter_map(|folder| folder.canonicalize().ok());
        project = real.chain(project.clone()).collect();
        project.sort();
        project.dedup();
        let own = crate::host::program().map_err(|error| {
            Fail::new(
                format!("servo could not find its own program: {error}"),
                "start servo again",
            )
        })?;
        let mut notes = Vec::new();
        if made && open.session.is_some() {
            notes.push(WORKTREE_MADE_AGAIN.to_owned());
        }
        let about = about(recorded, &dir, checkout.as_deref());
        let start = Start {
            cwd: &dir,
            project,
            session: open.session,
            side: open.side,
            joins: vec![own.display().to_string(), SIDE.to_owned()],
            env,
        };
        let uncopied = uncopied.iter();
        let uncopied = uncopied.map(|problem| Warning::new(problem, UNCOPIED));
        let launch = program.launch(start).with_about(about).with_notes(notes);
        Ok(launch.with_warnings(uncopied.collect()))
    }
}

/// What a program is told before its task.
fn about(
    recorded: &servo_agent_plugin_sdk::ChildSpawnSpec,
    dir: &Path,
    checkout: Option<&Path>,
) -> String {
    let mut lines = vec![
        "You are an agent. A session of Servo, another coding agent, started you to do one task. \
         Your last message is your answer, and the only one of your messages that session reads. \
         The user is asked when you need permission for something, but nobody can answer any \
         other question while you work: if you need a decision, end with the question, and the \
         reply comes as your next message."
            .to_owned(),
    ];
    if let Some(worktree) = &recorded.worktree {
        lines.push(worktree_note(worktree, dir, false));
    }
    let folders = [checkout, Some(dir)].into_iter().flatten();
    let mut files: Vec<String> = folders
        .flat_map(|folder| CONTEXT_FILES.iter().map(|name| folder.join(name)))
        .filter(|file| file.is_file())
        .map(|file| file.display().to_string())
        .collect();
    files.dedup();
    if !files.is_empty() {
        lines.push(format!(
            "The instructions of this project were not loaded for you. Read them before you \
             begin: {}",
            files.join(", ")
        ));
    }
    lines.join("\n")
}

/// Have `program` say its version and who is signed in.
fn ask(program: &Program, env: &[(String, String)]) -> Result<ProgramVersion, Fail> {
    let title = program.name.title();
    let [version, account] = program.asks();
    // They have nothing to do with each other, and each takes the program a while to start.
    let (version, account) = std::thread::scope(|scope| {
        let account = scope.spawn(|| run(&program.path, account, env));
        let version = run(&program.path, version, env);
        (version, account.join())
    });
    let failed = |error: std::io::Error| {
        Fail::new(
            format!("{title} could not be run: {error}"),
            format!("see whether {} works in a terminal", program.path.display()),
        )
    };
    let (_, version) = version.map_err(failed)?;
    let (ended_well, account) = account
        .unwrap_or_else(|_| Err(std::io::Error::other("it could not be waited for")))
        .map_err(failed)?;
    program
        .read_answers(&version, (ended_well, &account))
        .map_err(|error| Fail::new(error.message().to_owned(), "tell the user"))
}

/// Run `program`, and give whether it ended well with what it printed.
fn run(program: &Path, args: &[&str], env: &[(String, String)]) -> std::io::Result<(bool, String)> {
    use std::io::Read as _;
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        // Not in the project, whose files are none of its business yet.
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let reads = [
        child
            .stdout
            .take()
            .map(|it| Box::new(it) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|it| Box::new(it) as Box<dyn std::io::Read + Send>),
    ];
    let (say, heard) = std::sync::mpsc::channel();
    for read in reads.into_iter().flatten() {
        let say = say.clone();
        std::thread::spawn(move || {
            let mut said = String::new();
            let _ = read.take(64 * 1024).read_to_string(&mut said);
            let _ = say.send(said);
        });
    }
    drop(say);
    let until = std::time::Instant::now() + ANSWERS_WITHIN;
    let mut said = String::new();
    loop {
        match heard.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
            Ok(more) => said.push_str(&more),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::other("it did not answer"));
            }
        }
    }
    let ended = child.wait()?;
    Ok((ended.success(), said))
}

#[cfg(test)]
mod tests;
