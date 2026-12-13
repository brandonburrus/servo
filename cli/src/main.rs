//! The `servo` binary. Its only job is to parse arguments, assemble the plugin
//! set, and hand a session to a surface: the terminal frontend, the headless
//! `run` subcommand, or the `serve` protocol.
//!
//! Only one surface is built so far. The rest of the surface is parsed now and
//! answers honestly that what it needs does not exist yet, so a typo and a
//! missing feature do not look the same.

mod app;
mod args;
mod assemble;
mod child;
mod headless;
mod hint;
mod inspect;
mod manager;
mod plugins;
mod run;
mod sessions;
mod shim;
mod sink;
mod table;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use servo_plugin_api::{CommandLevel, FrontendStart, ResumeTarget, SessionManager};

use args::{Command, Fail, InspectArgs, PluginArgs, SessionArgs};

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    // Started under a command's name, this binary is that command's shim and the
    // arguments are the command's, not servo's.
    if let Some(name) = args.next().as_deref().and_then(shim::invoked_as) {
        let argv: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        return as_command(&name, &argv);
    }
    let command = match args::parse(std::env::args_os().skip(1)) {
        Ok(command) => command,
        Err(fail) => return usage(fail),
    };
    match command {
        Command::Help(topic) => {
            print!("{}", args::help(topic));
            ExitCode::SUCCESS
        }
        Command::Run(run_args) => match runtime() {
            Ok(runtime) => match runtime.block_on(run::run(run_args)) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            },
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Inspect(InspectArgs::SystemPrompt { json })) => {
            inspect_prompt(json)
        }
        Command::Session(SessionArgs::Inspect(InspectArgs::Request { .. })) => missing(
            "`session inspect request` needs a stored session log",
            "session storage lands with the store; `servo run --events jsonl` writes one today",
        ),
        Command::Tui => surface(
            "tui",
            started(None),
            "the terminal frontend is not in this build",
            "use `servo run <task>` for a headless run",
        ),
        Command::Session(SessionArgs::Resume { id }) => surface(
            "tui",
            started(Some(ResumeTarget::from_arg(id.as_deref()))),
            "`session resume` needs the terminal frontend",
            "use `servo run --resume` to continue a session headlessly",
        ),
        Command::Plugin(PluginArgs::Ls { json }) => match plugins::ls(json) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Ls { all, json }) => match sessions::ls(all, json) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Cmd(argv) => match runtime() {
            Ok(runtime) => match runtime.block_on(run::command(argv)) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            },
            Err(fail) => usage(fail),
        },
    }
}

/// What the terminal surface is asked to start on.
///
/// The one thing it needs from config is how much of a command to show, and that
/// is read here rather than inside the surface: the surface is handed a session
/// and nothing else. A config this cannot read is not a reason to refuse to open
/// — the session reports its own startup failure, and this is a display setting.
fn started(resume: Option<ResumeTarget>) -> FrontendStart {
    let commands = servo_core::Sources::from_process()
        .ok()
        .and_then(|sources| servo_core::load_tui_config(&sources).ok())
        .map_or_else(CommandLevel::default, |tui| tui.commands);
    FrontendStart {
        resume,
        commands,
        ..FrontendStart::default()
    }
}

/// One plugin command, run the way a shim would run it.
fn as_command(name: &str, argv: &[String]) -> ExitCode {
    let client = match shim::Client::from_env() {
        Ok(client) => client,
        Err(error) => {
            error.print();
            return ExitCode::from(error.code());
        }
    };
    match client.call(name, argv) {
        // A command's code reaches the shell the way any process's does: its low
        // byte, so a plugin returning 300 is what a script would call 44.
        Ok(code) => ExitCode::from(code.rem_euclid(256) as u8),
        Err(error) => {
            error.print();
            ExitCode::from(error.code())
        }
    }
}

fn inspect_prompt(json: bool) -> ExitCode {
    let rendered = match app::render_prompt() {
        Ok(rendered) => rendered,
        Err(fail) => return usage(fail),
    };
    let app::Rendered { prompt, plugins } = rendered;
    let commands = plugins.index();
    let tools = vec![servo_protocol::bash_tool_schema()];
    for warning in plugins.warnings() {
        eprintln!("warning: {warning}");
    }
    if json {
        match serde_json::to_string_pretty(&inspect::report(&prompt, &tools, &commands)) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(error) => missing(
                &format!("the report could not be serialized: {error}"),
                "this is a bug in servo",
            ),
        }
    } else {
        print!("{}", inspect::human(&prompt, &tools));
        if let Some(warning) = app::budget_warning(&prompt) {
            eprintln!("warning: {warning}");
        }
        ExitCode::SUCCESS
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, Fail> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            Fail::new(
                format!("the async runtime could not start: {error}"),
                "this is a bug in servo",
            )
        })
}

/// Run the frontend the build has under `id`, or say what is missing instead.
///
/// Which surface to start is a contribution like any other: the build decides it by
/// which plugin registered a frontend under that id, so a build that links the
/// terminal frontend starts it with no change here.
fn surface(id: &str, start: FrontendStart, problem: &str, hint: &str) -> ExitCode {
    // A resume settles what a killed servo left running before anything that can
    // fail: a config that will not load must not end the command with those
    // processes still writing to the workspace. The resume itself is what commits
    // the verdicts, so this pass only stops what is still running.
    //
    // It also says where the session was stored, and that is where the settings
    // come from: a resume runs in the directory the session was started in, so
    // resuming project A from project B must read A's config and not B's.
    let at = start.resume.as_ref().and_then(manager::settle_leftovers);
    // The surface is chosen from the plugins the configuration left on, so a
    // config that will not load is the config's problem, said as one.
    let plugins_on = match app::load_plugins_at(at.as_deref().map(Path::new)) {
        Ok(plugins) => plugins,
        Err(fail) => {
            // A resume settles what a killed servo left running before anything
            // reads the config, so a config that will not load still must not
            // leave a command editing the workspace unwatched.
            if let Some(target) = start.resume.as_ref() {
                manager::settle_leftovers(target);
            }
            return usage(fail);
        }
    };
    let Some(chosen) = plugins::surface(id, &plugins_on) else {
        // A build that cannot start the surface still opened the session's store,
        // so the run it is giving up on is settled here as well.
        if let Some(target) = start.resume.as_ref() {
            manager::settle_leftovers(target);
        }
        // A surface the settings turned off and one this build never linked are
        // both absent here, and only the first is the person's to turn back on.
        return match plugins::owner(id).ok().flatten() {
            Some(plugin) => missing(
                &format!("the `{id}` frontend is off: the `{plugin}` plugin is disabled"),
                &format!("remove `plugin.{plugin}.disabled` to start it"),
            ),
            None => missing(problem, hint),
        };
    };
    let runtime = match runtime() {
        Ok(runtime) => runtime,
        Err(fail) => return usage(fail),
    };
    // The commands go in before the surface can accept a typed line, so a
    // `/name` line always has somewhere to go.
    chosen.frontend.install(chosen.commands);
    let manager: Arc<dyn SessionManager> = Arc::new(manager::Sessions::new());
    match runtime.block_on(chosen.frontend.run(manager, start)) {
        Ok(code) => ExitCode::from(code),
        Err(error) => missing(&error.to_string(), "the session could not be started"),
    }
}

/// A usage or configuration problem: two lines, exit 2.
fn usage(fail: Fail) -> ExitCode {
    fail.print();
    ExitCode::from(2)
}

/// Something this build does not have yet. Not a usage error, but still an exit
/// 2: the command line asked for something unavailable here.
fn missing(problem: &str, hint: &str) -> ExitCode {
    Fail::new(problem, hint).print();
    ExitCode::from(2)
}
