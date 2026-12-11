//! The `servo` binary. Its only job is to parse arguments, assemble the plugin
//! set, and hand a session to a surface: the terminal frontend, the headless
//! `run` subcommand, or the `serve` protocol.
//!
//! Only one surface is built so far. The rest of the surface is parsed now and
//! answers honestly that what it needs does not exist yet, so a typo and a
//! missing feature do not look the same.

mod app;
mod args;
mod child;
mod hint;
mod inspect;
mod plugins;
mod run;
mod sessions;
mod shim;
mod sink;
mod table;

use std::process::ExitCode;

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
        Command::Tui => missing(
            "the terminal frontend is not in this build",
            "use `servo run <task>` for a headless run",
        ),
        Command::Session(SessionArgs::Resume { .. }) => missing(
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
