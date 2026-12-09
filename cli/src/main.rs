//! The `servo` binary. Its only job is to parse arguments, assemble the plugin
//! set, and hand a session to a surface: the terminal frontend, the headless
//! `run` subcommand, or the `serve` protocol.
//!
//! Only one surface is built so far. The rest of the surface is parsed now and
//! answers honestly that what it needs does not exist yet, so a typo and a
//! missing feature do not look the same.

mod app;
mod args;
mod hint;
mod id;
mod inspect;
mod run;
mod sink;

use std::process::ExitCode;

use args::{Command, Fail, InspectArgs, SessionArgs};

fn main() -> ExitCode {
    let command = match args::parse(std::env::args_os().skip(1)) {
        Ok(command) => command,
        Err(fail) => return usage(fail),
    };
    match command {
        Command::Help(topic) => {
            print!("{}", args::help(topic));
            ExitCode::SUCCESS
        }
        Command::Run(args) if args.resume.is_some() => missing(
            "`run --resume` needs stored sessions",
            "session storage lands next; `servo run <task>` starts a fresh one today",
        ),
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
            "`session resume` needs stored sessions",
            "session storage lands next; `servo run <task>` starts a fresh one today",
        ),
        Command::Session(SessionArgs::Ls { .. }) => missing(
            "`session ls` needs stored sessions",
            "session storage lands next; `servo run --events jsonl` writes a log today",
        ),
        Command::Cmd(_) => missing(
            "`run --cmd` needs the command runtime",
            "no plugin installs commands yet",
        ),
    }
}

fn inspect_prompt(json: bool) -> ExitCode {
    let prompt = match app::render_prompt() {
        Ok(prompt) => prompt,
        Err(fail) => return usage(fail),
    };
    let tools = vec![servo_protocol::bash_tool_schema()];
    if json {
        match serde_json::to_string_pretty(&inspect::report(&prompt, &tools)) {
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
