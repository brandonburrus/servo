//! The Servo harness: argument parsing, plugin wiring, and surface selection.
//!
//! The `servo` binary is a thin shell around [`run`]. The same entry point lets a
//! test build link additional plugins without shipping them in the published CLI.

mod agent;
mod answer;
mod app;
mod args;
mod assemble;
mod automation;
mod bare_hooks;
mod blocking;
mod changelog;
#[cfg(test)]
mod checkouts;
mod child;
mod completions;
mod config;
mod deleting;
mod docs;
mod doctor;
mod driver;
mod far;
mod forks;
mod github_cmd;
mod hint;
mod host;
mod imports;
mod inspect;
mod logging;
mod login;
mod mac_app;
mod manager;
mod mcp;
mod memory;
mod memory_cmd;
mod out;
mod packages;
mod permissions_cmd;
mod plan;
mod plugins;
mod program;
mod projects;
mod provider_cmd;
mod providers;
mod refused;
mod relay;
mod rpc;
mod run;
mod sandbox;
mod secrets;
mod servo_paths;
mod sessions;
mod shim;
mod sink;
mod skills;
mod storage;
mod style;
mod table;
mod takes;
mod telemetry;
mod trust;
mod uninstall;
mod unsaved;
mod update;
mod usage;
mod verbs;
mod version;
mod voice_cmd;
mod waits;
mod web;
mod widgets;
mod workflow_cmd;
mod workflows;
mod worktree;
mod worktree_cmd;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_core::{
    ConfigOverride, LoadedConfig, ProjectConfigPolicy, ProjectWalk, TuiConfig, TuiStart,
    load_sandbox_config,
};
use servo_agent_sdk::{
    ConfigAdmin, Error, Frontend, FrontendHost, FrontendStart, Plugin, PluginAdmin, PriceTable,
    ResumeTarget, SessionControl, SessionId, SessionSource, SessionSurfaces, Sessions,
    WorktreeAdmin, WorktreeChoice,
};

use app::Given;

use args::{
    Access, AutomationArgs, Command, Fail, InspectArgs, PluginArgs, Reopen, RunArgs, SandboxArgs,
    SessionArgs, TerminalArgs,
};
use driver::Driver;
use verbs::{Load, Needs, Verb};

/// Parse the arguments, assemble the plugin set, and run the requested surface.
///
/// `program` is the binary's own name, which distinguishes an ordinary start from
/// a plugin command shim. A plugin in `plugins` whose id matches a shipped plugin
/// replaces it in place; the rest are appended after the shipped plugins. This is
/// a process entry point and installs its plugin list once per process.
///
/// Each session of a terminal runs in a process of its own, which is started from the
/// program that calls this.
pub fn run(program: &str, plugins: Vec<Arc<dyn Plugin>>) -> ExitCode {
    servo_agent_plugin_sandbox::enter();
    host::use_hosts();
    run_in_process(program, plugins)
}

/// [`run`], with the sessions of a surface in its own process. For tests whose surface
/// serves its session itself.
#[doc(hidden)]
pub fn run_in_process(program: &str, plugins: Vec<Arc<dyn Plugin>>) -> ExitCode {
    #[cfg(target_os = "linux")]
    servo_agent_core::check_linux_sandbox(|| servo_agent_plugin_sandbox::missing().is_none());
    plugins::install(program, plugins);
    dispatch(program, std::env::args_os())
}

/// Start the process of a session from this program itself, in place of a copy that no
/// update changes. For tests, each of which has a home with no copy in it yet.
#[doc(hidden)]
pub fn host_from_itself() {
    host::from_itself();
}

/// Have a session's process end after `empty` once the session is empty and no surface shows
/// it, in place of the usual time. For tests, which cannot wait that long.
#[doc(hidden)]
pub fn end_empty_after(empty: std::time::Duration) {
    host::end_empty_after(empty);
}

/// Have the program that shows a notification of the system found on `PATH`. For tests, which
/// have another in its place.
#[doc(hidden)]
pub fn notify_by_name() {
    host::notify_by_name();
}

/// Take releases from `base` in place of GitHub, and this build for one of them when
/// `release` says so. For tests of updating and removing Servo.
#[doc(hidden)]
pub fn releases_from(base: String, release: bool) {
    update::stand_in(base, release);
}

/// Keep other programs of the user from reading this process: its memory, and the
/// variables that it was started with, which can hold a provider's key.
///
/// Servo leaves the key out of what a command is given, and without this a command could
/// read it from `/proc`. A program that Servo starts is open again, as any other is. On
/// macOS the sandbox does this.
fn close_to_other_programs() {
    // Linux refuses it to no process, and Servo works without it.
    #[cfg(target_os = "linux")]
    let _ = nix::sys::prctl::set_dumpable(false);
}

/// [`run`] over a command line the caller supplies, argv0 first.
fn dispatch(program: &str, mut args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    close_to_other_programs();
    let argv0 = args.next();
    if argv0.as_deref().is_some_and(host::invoked_as) {
        return host::run();
    }
    if argv0.as_deref().is_some_and(voice_cmd::is_helper) {
        return voice_cmd::listen(Access::from_env());
    }
    // Started under a command's name, this binary is that command's shim and the
    // arguments are the command's, not servo's.
    if let Some(name) = argv0
        .as_deref()
        .and_then(|argv0| shim::invoked_as(argv0, program))
    {
        let argv: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        return as_command(&name, &argv);
    }
    let raw_args: Vec<std::ffi::OsString> = args.collect();
    if raw_args.first().is_some_and(|first| first == program::SIDE) {
        return program::join(raw_args.get(1).cloned());
    }
    let access = Access::from_env();
    // Refuse a denied verb path from the raw command line, before parsing can
    // answer with help or usage that names hidden sub-commands.
    if let Some(fail) = verbs::denied_before_parse(access, &raw_args) {
        return usage(fail);
    }
    let mut invocation = match args::parse_invocation(raw_args) {
        Ok(invocation) => invocation,
        Err(fail) => return usage(fail),
    };
    // A list that is read by a program, an agent's command included, is printed.
    invocation.browses(access == Access::Human && cfg!(feature = "tui") && lists_on_screen());
    // Refused before config, credentials, or a runtime can be read: an agent
    // reaching for an interactive surface gets an immediate error.
    if let Some(fail) = access
        .denied(&invocation)
        .or_else(|| access.denies_overrides(&invocation.overrides))
        .or_else(|| access.denies_cwd(&invocation))
        .or_else(|| access.denies_env_overrides(&invocation.command))
    {
        return usage(fail);
    }
    // Before anything is started, so that nothing finds the file. A command that starts no
    // session leaves it for the one that does.
    if access == Access::Human
        && let Some(path) = std::env::var_os("SERVO_API_KEY_FILE").filter(|path| !path.is_empty())
        && let Err(error) = take_key(&invocation.command, std::path::Path::new(&path))
    {
        return usage(Fail::new(
            format!("could not take the key from $SERVO_API_KEY_FILE: {error}"),
            "name a file that servo can read and remove",
        ));
    }
    // These write the user file, and what they check a write against would
    // include the override: `-c sandbox.mode=none plugin disable sandbox` would
    // pass a check the next plain `servo` fails.
    let needs = invocation.needs();
    if needs.writes_config && !invocation.overrides.is_empty() {
        return usage(verbs::overrides_refused());
    }
    // Before anything reads the folder: config, trust, and the session lookup.
    if let Err(fail) = invocation.enter() {
        return usage(fail);
    }
    let args::Invocation {
        mut overrides,
        command,
        verb,
        ..
    } = invocation;
    match command {
        Command::Help(topic) => printed(|out| out.text(help_page(topic, access))),
        Command::Version => printed(|out| out.line(version::line())),
        Command::Docs(docs_args) => match docs::run(docs_args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Completions(args) => match completions::run(args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Rpc => match rpc::run(overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Acp { setup: true } => surface(
            "tui",
            args::TerminalArgs::for_setup(),
            Fail::new(
                "the terminal frontend is not in this build",
                "add a provider with servo provider add",
            ),
            verbs::BARE.needs,
            overrides,
        ),
        Command::Acp { setup: false } => match rpc::run_acp(overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::App => match mac_app::run() {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Web(args) => match web::run(args, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        // A list that nobody can answer is for the options, which say what is meant.
        Command::Import(args) if !args.dry_run && !args.yes => {
            if !lists_on_screen() {
                return usage(imports::no_screen());
            }
            surface(
                "tui",
                args::TerminalArgs::for_import(args.only),
                imports::no_screen(),
                verbs::BARE.needs,
                overrides,
            )
        }
        Command::Import(args) => match imports::run(&args, &overrides) {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => usage(fail),
        },
        Command::Update(args) => match update::run(&args, needs) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Uninstall(args) => match uninstall::run(&args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Run(run_args) => {
            overrides.extend(run_args.model.as_deref().map(ConfigOverride::model_flag));
            run_task(*run_args, needs, access, verb, overrides)
        }
        Command::Session(SessionArgs::Inspect(InspectArgs::SystemPrompt { json })) => {
            inspect_prompt(json, needs, &overrides)
        }
        Command::Session(SessionArgs::Inspect(InspectArgs::Request { session, seq })) => {
            match inspect::request(&session, seq) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Inspect(InspectArgs::Response { session, seq, json })) => {
            match inspect::response(&session, seq, json) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Tui(terminal) => surface(
            "tui",
            terminal,
            Fail::new(
                "the terminal frontend is not in this build",
                "use servo run <task> for a headless run",
            ),
            needs,
            overrides,
        ),
        Command::Session(SessionArgs::Fork(opts)) => {
            match sessions::fork(&opts, &Given::from(overrides)) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Take { id, how }) => {
            match forks::take::run(&id, how, &Given::from(overrides)) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Move { id, dir }) => match sessions::moving::run(&id, &dir) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Stop { ids, all }) => {
            match sessions::stopping::run(&ids, all) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Send(args)) => {
            match sessions::sending::run(args, verb, overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Wait(args)) => {
            match sessions::waiting::run(&args, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Search(args)) => match sessions::searching::run(&args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Keep { id, off }) => match storage::keep(&id, !off) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Export(export)) => match sessions::exporting::run(&export) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Archive { ids, archived }) => {
            match sessions::archiving::run(&ids, archived) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Rm { ids, yes }) => {
            match sessions::removing::run(&ids, yes) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Rename { id, name }) => match sessions::rename(&id, &name) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::RenameCurrent { name }) => {
            match sessions::rename_current(&name) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Resume(terminal)) => surface(
            "tui",
            terminal,
            Fail::new(
                "session resume needs the terminal frontend",
                "use servo run --resume to continue a session headlessly",
            ),
            needs,
            overrides,
        ),
        Command::Secret(secret_args) => match secrets::run(secret_args, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Trust(trust_args) => match trust::run(trust_args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Automation(automation_args) => {
            match automation::run(automation_args, verb, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Worktree(worktree_args) => {
            match worktree_cmd::run(worktree_args, verb, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Permissions(permissions_args) => {
            match permissions_cmd::run(permissions_args, verb, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Provider(provider_args) => {
            match provider_cmd::run(provider_args, verb, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Sandbox(SandboxArgs::Status { json }) => {
            match sandbox::status(json, verb, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::VoiceRm => match voice_cmd::rm() {
            Ok(said) => printed(|out| out.line(said)),
            Err(fail) => usage(fail),
        },
        Command::Doctor(mode) => match doctor::run(mode, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Skill(skill_args) => match skills::run(skill_args, access, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Workflow(args) => match workflow_cmd::run(&args, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Memory(memory_args) => match memory_cmd::run(memory_args, verb, &overrides) {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => usage(fail),
        },
        Command::GitHub(args) => match github_cmd::run(args, verb, &overrides) {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => usage(fail),
        },
        Command::Usage(usage_args) => match usage::run(usage_args, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Storage(storage_args) => match storage::run(storage_args, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Mcp(mcp_args) => match mcp::run(mcp_args, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Plugin(PluginArgs::Ls { json }) => match plugins::ls(json, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Plugin(PluginArgs::Enable { name, json }) => {
            match plugins::set(&name, true, json) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Plugin(PluginArgs::Disable { name, json }) => {
            match plugins::set(&name, false, json) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Plugin(PluginArgs::Add(asked)) => match packages::add(&asked) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Plugin(PluginArgs::Update(asked)) => match packages::update::run(&asked) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Plugin(PluginArgs::Rm { name, yes }) => match packages::rm(&name, yes) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Config(config_args) => match config::run(config_args, needs, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        // Settled above, before anything was refused.
        Command::Session(SessionArgs::Browse) => ExitCode::SUCCESS,
        Command::Session(SessionArgs::Ls {
            unreadable: true,
            json,
            limit,
            ..
        }) => match sessions::ls_unreadable(json, limit) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::LsThere {
            machine,
            running,
            archived,
            json,
            limit,
        }) => {
            let listed = driving_runtime().and_then(|runtime| {
                runtime.block_on(far::list(&machine, running, archived, json, limit))
            });
            match listed {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Session(SessionArgs::Ls {
            all,
            running,
            archived,
            unreadable: false,
            json,
            limit,
        }) => match sessions::ls(all, running, archived, json, limit, access) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
    }
}

/// Run one task, and leave nothing of a session that was not to be saved.
fn run_task(
    args: RunArgs,
    needs: Needs,
    access: Access,
    verb: &Verb,
    overrides: Vec<ConfigOverride>,
) -> ExitCode {
    // Not for the model: what a sweep stops and deletes is not part of its task.
    let daily = (access == Access::Human).then(|| {
        unsaved::sweep();
        storage::Daily::start(overrides.clone(), args.resume.clone())
    });
    let quiet = args.quiet;
    let runtime = match runtime(needs) {
        Ok(runtime) => runtime,
        Err(fail) => return usage(fail),
    };
    let given = run_settings(&args, overrides);
    let mut left = run::Left::default();
    let forked_with = given.clone();
    let ran = runtime.block_on(run::run(args, access, verb, given, &mut left));
    // Whatever still held the session goes with the tasks of the runtime.
    see_out(FINISHING, || drop(runtime));
    if let Some(copy) = &left.fork {
        sessions::drop_fork(copy, &forked_with);
    }
    if let Some((top, given)) = left.unsaved {
        // Deleting can wait for git. The next start finishes one that is cut short.
        let signals = self::runtime(needs);
        if let Ok(signals) = &signals {
            signals.spawn(run::exit_on_signal());
        }
        unsaved::delete(&top, &given);
    }
    if let Some(daily) = daily {
        daily.say(quiet);
    }
    match ran {
        Ok(code) => ExitCode::from(code),
        Err(fail) => usage(fail),
    }
}

/// The settings of this run alone: what `-c` says, and then each option that stands for
/// one, which the person typed for the same key or not.
fn run_settings(args: &RunArgs, mut overrides: Vec<ConfigOverride>) -> Given {
    if args.simple {
        overrides.extend(plugins::simple(&needed(Uses {
            worktree: matches!(args.worktree, WorktreeChoice::New(_)),
            fork: args.fork,
            agent: args.agent.is_some(),
            workflow: args.workflow.is_some(),
        })));
    }
    let mut entries = Vec::new();
    for (globs, rule) in [(&args.allow, "allow"), (&args.deny, "deny")] {
        entries.extend(globs.iter().map(|glob| ConfigOverride {
            key: vec!["permissions".into(), "commands".into(), glob.clone()],
            value: rule.into(),
        }));
    }
    Given {
        entries: entries.into(),
        simple: args.simple,
        ..Given::from(overrides)
    }
}

/// The options of a start that lean on a plugin.
#[derive(Clone, Copy, Debug, Default)]
struct Uses {
    worktree: bool,
    fork: bool,
    agent: bool,
    workflow: bool,
}

/// The plugins a `--simple` start keeps because another option uses them. A fork gets a
/// worktree of its own, so it uses that plugin too.
fn needed(uses: Uses) -> Vec<&'static str> {
    [
        (uses.worktree || uses.fork).then_some(servo_agent_plugin_worktree::ID),
        uses.agent.then_some(servo_agent_plugin_agents::PLUGIN_ID),
        uses.workflow.then_some(servo_agent_plugin_workflows::ID),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// What the terminal surface is asked to start on.
///
/// How much of a command to show is the one thing it takes from config. [`surface`]
/// fills in what the person set, and what the workspace changes about it comes with the
/// answer to [`SessionControl::startup`]: a resume of another project's session is shown
/// as that project has it, and which project that is takes a look at the store.
///
/// Words that name a session are looked up here, before anything is drawn: that reads
/// the session store and nothing of the project, and a refusal prints like any other.
fn started(terminal: &TerminalArgs, given: &Given) -> Result<FrontendStart, Fail> {
    // Read first: a file that cannot be sent leaves no copy of a session behind.
    let attachments = run::read_attachments(&terminal.attach)?;
    fits_one_line(&attachments)?;
    let resume = match &terminal.resume {
        None => None,
        Some(reopen) if terminal.fork => {
            let named = match reopen {
                Reopen::Latest => None,
                Reopen::Named(words) => Some(sessions::find(words)?.to_string()),
            };
            let copy = sessions::fork_to_resume(named.as_deref(), given)?;
            Some(ResumeTarget::Id(copy.to_string()))
        }
        Some(Reopen::Latest) => Some(sessions::resuming::unnamed()?),
        Some(Reopen::Named(words)) => Some(ResumeTarget::Id(sessions::find(words)?.to_string())),
    };
    Ok(FrontendStart::default()
        .with_resume(resume)
        .with_model(terminal.model.clone())
        .with_effort(terminal.effort.clone())
        .with_worktree(terminal.worktree.clone())
        .with_prompt(terminal.prompt.clone())
        .with_attachments(attachments)
        .with_sessions(terminal.sessions)
        .with_setup(terminal.setup)
        .with_import(terminal.import.clone())
        .with_notice(terminal.simple.then(|| plugins::SIMPLE_NOTICE.to_owned())))
}

/// Refuse more files than one line of the prompt field may carry.
fn fits_one_line(attachments: &[servo_agent_core::Attachment]) -> Result<(), Fail> {
    const LARGEST: usize = 128 << 20;
    let mut total = 0;
    for file in attachments {
        total += file.bytes().len();
        if total > LARGEST {
            return Err(Fail::new(
                format!("{} would put this line over 128 MiB of files", file.name()),
                "attach fewer files; the rest can go with a later message",
            ));
        }
    }
    Ok(())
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

fn inspect_prompt(json: bool, needs: Needs, overrides: &[ConfigOverride]) -> ExitCode {
    let runtime = match runtime(needs) {
        Ok(runtime) => runtime,
        Err(fail) => return usage(fail),
    };
    let rendered = match runtime.block_on(app::render_prompt(needs, overrides)) {
        Ok(rendered) => rendered,
        Err(fail) => return usage(fail),
    };
    let app::Rendered {
        prompt,
        plugins,
        default_timeout_s,
    } = rendered;
    let commands = app::with_program(plugins.index());
    let tools = servo_agent_sdk::ToolDefinition::bash_with_timeout(
        if commands.iter().any(|command| command.name == "job") {
            servo_agent_sdk::DefaultTimeout::BecomesJob(default_timeout_s)
        } else {
            servo_agent_sdk::DefaultTimeout::Kills(default_timeout_s)
        },
    );
    // Plugin load warnings are for the surfaces that start sessions; this only
    // reports the prompt, which none of them are part of.
    if json {
        match serde_json::to_string_pretty(&servo_agent_sdk::json::sorted(inspect::report(
            &prompt, &tools, &commands,
        ))) {
            Ok(text) => printed(|out| out.line(table::printable_json(text))),
            Err(error) => missing(
                &format!("the report could not be serialized: {error}"),
                "this is a bug in servo",
            ),
        }
    } else {
        // The report already ends with the budget warning, so saying it here too
        // would print it twice on a terminal.
        printed(|out| {
            out.text(inspect::human(
                &prompt,
                &tools,
                inspect::width(),
                &style::stdout_ink(),
            ))
        })
    }
}

/// The page for `topic`. A model's is never coloured, even when its command has a terminal.
fn help_page(topic: args::HelpTopic, access: Access) -> String {
    let page = args::help(topic, access);
    match access {
        Access::Human => style::help(&page),
        Access::AgentBash => page.replace('`', ""),
    }
}

/// Run one write to stdout, printing a real write failure as the usual error
/// and treating a closed pipe as the quiet end of output.
fn printed(write: impl FnOnce(&mut out::Out) -> Result<(), Fail>) -> ExitCode {
    let mut stream = out::Out::stdout();
    match write(&mut stream) {
        Ok(()) => ExitCode::SUCCESS,
        Err(fail) => usage(fail),
    }
}

/// The async runtime, for a command whose verb says it drives async work.
fn runtime(needs: Needs) -> Result<Driver, Fail> {
    if !needs.runtime {
        return Err(Fail::new(
            "this command declares no async runtime",
            "this is a bug in servo",
        ));
    }
    driving_runtime()
}

/// The runtime sessions are driven on.
fn driving_runtime() -> Result<Driver, Fail> {
    // The terminal surface draws and polls while commands run. A blocking
    // keychain read on the session must not hold the thread that drives it.
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map(Driver::over)
        .map_err(|error| {
            Fail::new(
                format!("the async runtime could not start: {error}"),
                "this is a bug in servo",
            )
        })
}

/// The frontend the build has under `id`, and how the person has it show things.
///
/// Read from the person's own config alone. A project takes as long to settle as it is
/// large, and nothing it holds may choose the frontend or turn it off, so that waits
/// until the frontend is up ([`SessionControl::startup`]) and the plugins are registered
/// again for what the project adds to them.
fn frontend_for(
    id: &str,
    absent: Fail,
    needs: Needs,
    overrides: &Given,
) -> Result<(plugins::Surface, TuiConfig), Fail> {
    // A verb that declares no plugin set cannot register one.
    needs.plugin_set()?;
    let sources = app::sources_at(None, ProjectConfigPolicy::UserOnly, overrides)?;
    let config = LoadedConfig::read(&sources)?;
    // A listing, since a program that a plugin names and this machine lacks is said when
    // the whole set is registered. No prices, which are in the model catalog: reading that
    // takes longer than the rest of this, and nothing a frontend starts with needs it.
    let plugins = plugins::register(
        &config.sandbox_setup().plugins,
        &PriceTable::new(),
        config.sources(),
        Load::Listing,
    )
    .map_err(app::fail_plugin)?;
    let chosen = plugins::surface(id, &plugins).ok_or_else(|| {
        // A surface the settings turned off and one this build never linked are
        // both absent here, and only the first is the person's to turn back on.
        match plugins::owner(id).ok().flatten() {
            Some(plugin) => Fail::new(
                format!("the {id} frontend is off: the {plugin} plugin is disabled"),
                app::enable_hint(&plugin),
            ),
            None => absent,
        }
    })?;
    Ok((chosen, config.tui()))
}

/// Hold the key at `path`, and remove the file when `command` starts a session.
fn take_key(command: &Command, path: &std::path::Path) -> std::io::Result<()> {
    let starts_a_session = matches!(
        command,
        Command::Tui(_)
            | Command::Run(_)
            | Command::Rpc
            | Command::Acp { .. }
            | Command::Web(_)
            | Command::Session(
                SessionArgs::Resume(_) | SessionArgs::Send(_) | SessionArgs::Wait(_)
            )
            | Command::Automation(AutomationArgs::Run { .. })
    );
    if starts_a_session {
        servo_agent_core::hold_key(path)
    } else {
        servo_agent_core::read_key(path).map(drop)
    }
}

/// Whether somebody is at a terminal that can show the list of sessions.
fn lists_on_screen() -> bool {
    use std::io::IsTerminal as _;
    host::in_use() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Run the frontend the build has under `id`, or say what is `absent` instead.
///
/// Which surface to start is a contribution like any other: the build decides it by
/// which plugin registered a frontend under that id, so a build that links the
/// terminal frontend starts it with no change here.
fn surface(
    id: &str,
    terminal: TerminalArgs,
    absent: Fail,
    needs: Needs,
    mut overrides: Vec<ConfigOverride>,
) -> ExitCode {
    if let Some(machine) = &terminal.on {
        let ran = surface_on(machine, id, &terminal, absent, needs, overrides);
        return ran.map_or_else(usage, ExitCode::from);
    }
    if terminal.sessions && !lists_on_screen() {
        return usage(Fail::new(
            "the list of sessions needs a terminal",
            "servo session ls prints it",
        ));
    }
    overrides.extend(terminal.model.as_deref().map(ConfigOverride::model_flag));
    let given = Given::from(overrides.clone());
    // Whoever says more than `servo` wants a session for it.
    let plain = terminal == TerminalArgs::default();
    let mut start = match started(&terminal, &given) {
        Ok(start) => start,
        Err(fail) => {
            unsaved::sweep();
            return usage(fail);
        }
    };
    // Deleted again when it is not opened, so a start that fails leaves nothing.
    let copy = match &start.resume {
        Some(ResumeTarget::Id(id)) if terminal.fork => Some(SessionId::from(id.clone())),
        _ => None,
    };
    if terminal.simple {
        overrides.extend(plugins::simple(&needed(Uses {
            worktree: matches!(terminal.worktree, WorktreeChoice::New(_)),
            fork: terminal.fork,
            agent: terminal.agent.is_some(),
            workflow: false,
        })));
    }
    let overrides = Given {
        simple: terminal.simple,
        ..Given::from(overrides)
    };
    let found = runtime(needs).and_then(|runtime| {
        // It gets ready while this process does, and waits to be told what to open.
        host::begin_early(&runtime);
        let (chosen, tui) = frontend_for(id, absent, needs, &overrides)?;
        Ok((chosen, tui, runtime))
    });
    let (chosen, tui, runtime) = match found {
        Ok(found) => found,
        Err(fail) => {
            unsaved::sweep();
            // The start that would have stopped what a killed servo left running is not
            // coming, and it must not go on writing to the workspace once this has ended.
            if let Some(target) = start.resume.as_ref() {
                manager::settle_leftovers(target);
            }
            if let Some(copy) = &copy {
                sessions::drop_fork(copy, &given);
            }
            return usage(fail);
        }
    };
    start.sessions |= plain && tui.start == TuiStart::Sessions && lists_on_screen();
    start.presentation = manager::presentation_of(&tui);
    style::adopt(&tui.theme);
    start.theme = tui.theme;
    if chosen
        .commands
        .iter()
        .any(|entry| entry.command().name() == "automation")
    {
        start.news = automation::news();
    }
    let (frontend, own) = installed(chosen);
    let manager = Arc::new(
        manager::Manager::for_surface(
            manager::Launch {
                frontend: id.to_owned(),
                resume: start.resume.clone(),
            },
            overrides,
        )
        .starting_with(assemble::First {
            permissions: assemble::StartPermissions {
                mode: terminal.permissions,
                ..assemble::StartPermissions::default()
            },
            read_only: terminal.read_only,
            name: terminal.name,
            base: terminal.base,
            agent: terminal.agent,
            source: Some(SessionSource::Terminal),
            ..assemble::First::default()
        }),
    );
    let opens = start.resume.as_ref().and_then(|target| match target {
        ResumeTarget::Latest => Some(args::Resume::Latest),
        ResumeTarget::Id(id) => Some(args::Resume::Id(id.clone())),
        _ => None,
    });
    let daily = storage::Daily::start(manager.given().overrides.clone(), opens);
    let ran = attend(runtime, &manager, frontend.as_ref(), own, start);
    daily.say(false);
    if let Some(copy) = copy.filter(|_| !manager.has_opened()) {
        sessions::drop_fork(&copy, &given);
    }
    match ran {
        Ok(code) => ExitCode::from(code),
        // What an option asked for can be refused only once the session opens, and
        // that refusal has its own hint.
        Err(error) => match manager.unsettled_by(&error) {
            Some(fail) => usage(fail),
            None => usage(not_started(error)),
        },
    }
}

fn not_started(error: Error) -> Fail {
    let said = match error {
        Error::Invalid(refused) => refused,
        other => other.to_string(),
    };
    Fail::read(&said, "the session could not be started")
}

/// Give the frontend what the plugins of this build contribute to it, and keep what it shows
/// beside the contributions of a session.
fn installed(chosen: plugins::Surface) -> (Arc<dyn Frontend>, host::Own) {
    let frontend = chosen.frontend;
    // The commands go in before the surface can accept a typed line, so a
    // `/name` line always has somewhere to go.
    frontend.install(chosen.commands.clone());
    frontend.install_prompt_adornments(chosen.prompt_adornments);
    frontend.install_snippet_readers(chosen.snippet_readers);
    let own = host::Own::of(&chosen.commands, &chosen.statuses, &chosen.dictations);
    frontend.install_statuses(chosen.statuses);
    frontend.install_dictations(chosen.dictations);
    (frontend, own)
}

/// Run the frontend `id` on the sessions of `machine`, which SSH reaches.
///
/// Nothing here reads the folder that servo was started in, and no session is opened on this
/// machine.
fn surface_on(
    machine: &str,
    id: &str,
    terminal: &TerminalArgs,
    absent: Fail,
    needs: Needs,
    overrides: Vec<ConfigOverride>,
) -> Result<u8, Fail> {
    let theirs = |setting: &&ConfigOverride| {
        let first = setting.key.first().map_or("", String::as_str);
        !matches!(first, "tui" | "theme")
    };
    if let Some(setting) = overrides.iter().find(theirs) {
        return Err(Fail::new(
            format!("-c {} cannot be used with --on", setting.key.join(".")),
            format!("only tui and theme are set here; set it in the config on {machine}"),
        ));
    }
    let attachments = run::read_attachments(&terminal.attach)?;
    fits_one_line(&attachments)?;
    let given = Given::from(overrides);
    let runtime = runtime(needs)?;
    let (chosen, tui) = frontend_for(id, absent, needs, &given)?;
    style::adopt(&tui.theme);
    let sources = app::sources_at(None, ProjectConfigPolicy::UserOnly, &given)?;
    let sandbox = load_sandbox_config(&sources)?.sandbox;
    let denied = app::read_denied(
        &sources.env,
        sources.servo_home().as_deref(),
        sources.user_config.as_deref(),
        &sandbox.read_deny,
    );
    if terminal.lists_there() && !lists_on_screen() {
        return Err(Fail::new(
            "the list of sessions needs a terminal",
            format!("servo session ls --on {machine} prints it"),
        ));
    }
    // While `ssh` may still ask for something, and before anything is drawn.
    let attached = runtime.block_on(far::Attached::to(machine, terminal))?;
    let policy = ProjectConfigPolicy::UserOnly;
    let (names, _) = app::names_at_policy(None, policy, &given, ProjectWalk::default());
    let presentation = manager::presentation_of(&tui);
    let start = FrontendStart::default()
        .with_resume(attached.resume.clone())
        .with_sessions(attached.lists)
        .with_model(terminal.model.clone())
        .with_effort(terminal.effort.clone())
        .with_prompt(terminal.prompt.clone())
        .with_attachments(attachments)
        .with_presentation(presentation.clone())
        .with_theme(tui.theme)
        .with_machine(Some(attached.machine.clone().with_read_denied(denied)));
    let (frontend, own) = installed(chosen);
    let launch = manager::Launch {
        frontend: id.to_owned(),
        resume: None,
    };
    let manager = Arc::new(manager::Manager::for_surface(launch, given));
    let host = attached.host(own, presentation, names, manager);
    let ran = runtime.block_on(frontend.run(host, start));
    see_out(FINISHING, || drop(runtime));
    ran.map_err(not_started)
}

/// Sees to what a killed servo left running, and to the runs that were not to be saved, as
/// it goes, which a panic does not skip.
struct Leftovers<'a>(&'a manager::Manager);

impl Drop for Leftovers<'_> {
    fn drop(&mut self) {
        see_out("cleaning up after an earlier run", || {
            unsaved::say(self.0.sweep_once());
            self.0.settle_leftovers_once();
        });
    }
}

/// What is waited for while a runtime ends.
const FINISHING: &str = "finishing work like a config write";

/// How long a wait with nothing on screen goes on before the person is told of it.
const PATIENCE: Duration = Duration::from_secs(1);

/// Do `work` for somebody who has left the surface, or whose run is over, and say that
/// servo is still doing `what` once that has taken long enough to wonder at.
///
/// A termination signal ends the process: the surface's handlers are what one meets now,
/// and with the surface gone nobody listens to them.
fn see_out<T>(what: &'static str, work: impl FnOnce() -> T) -> T {
    // A runtime of its own, since ending the surface's is one of the things waited for.
    let beside = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build();
    if let Ok(beside) = &beside {
        beside.spawn(run::exit_on_signal());
        beside.spawn(async move {
            tokio::time::sleep(PATIENCE).await;
            style::say(format_args!(
                "servo is still {what}; press Ctrl+C to stop waiting"
            ));
        });
    }
    work()
}

/// Run `frontend`, whose build has `commands`, on `manager` until the person leaves it, and
/// end `runtime`.
fn attend(
    runtime: Driver,
    manager: &Arc<manager::Manager>,
    frontend: &dyn Frontend,
    own: host::Own,
    start: FrontendStart,
) -> servo_agent_sdk::Result<u8> {
    // A frontend can be left before it has asked the host for anything, or while the host
    // is still stopping what a killed servo left running, and neither may end this process
    // with that still going. The terminal has been given back by the time it is waited for.
    let ran = {
        let _leftovers = Leftovers(manager);
        let ran =
            opened_by(manager, own).and_then(|host| runtime.block_on(frontend.run(host, start)));
        if let Some(farewell) = manager.farewell() {
            style::say(style::literal(farewell));
        }
        ran
    };
    // Dropping the runtime waits for what is on its blocking pool, which a config write
    // still under way needs. A frontend that left before the project was settled has sent
    // nothing else there, and settling can take as long as the project is large.
    if manager.is_settling() {
        runtime.abandon();
    } else {
        see_out(FINISHING, || drop(runtime));
    }
    ran
}

/// What a frontend on `manager` is given: its sessions are in this process or in hosts.
fn opened_by(
    manager: &Arc<manager::Manager>,
    own: host::Own,
) -> servo_agent_sdk::Result<FrontendHost> {
    let hosted = host::hosted(manager, own).map_err(manager::failed)?;
    Ok(match hosted {
        Some(hosted) => {
            let (library, updates) = (hosted.library(), hosted.updates());
            frontend_host(manager, hosted.clone(), hosted.clone(), hosted)
                .with_library(library)
                .with_updates(updates)
        }
        None => served_by(manager),
    })
}

/// What a frontend is given when `manager` opens its sessions too.
fn served_by(manager: &Arc<manager::Manager>) -> FrontendHost {
    frontend_host(manager, manager.clone(), manager.clone(), manager.clone())
}

fn frontend_host(
    manager: &Arc<manager::Manager>,
    sessions: Arc<dyn Sessions>,
    control: Arc<dyn SessionControl>,
    surfaces: Arc<dyn SessionSurfaces>,
) -> FrontendHost {
    let config: Arc<dyn ConfigAdmin> = manager.clone();
    let plugins: Arc<dyn PluginAdmin> = manager.clone();
    let worktrees: Arc<dyn WorktreeAdmin> = manager.clone();
    let storage = storage::Admin::new(manager.given().overrides.clone());
    FrontendHost::new(sessions)
        .with_control(control)
        .with_surfaces(surfaces)
        .with_config(config)
        .with_plugins(plugins)
        .with_worktrees(worktrees)
        .with_storage(Arc::new(storage))
        .with_given_servers(manager.given().servers.clone())
        .with_browser(manager.given().browser.clone())
        .with_providers(Arc::new(providers::admin::Admin::of(manager)))
        .with_imports(Arc::new(imports::Admin::new(manager.given().clone())))
}

/// A problem that ends the command, mostly one of usage or configuration: two lines, exit 2.
fn usage(fail: Fail) -> ExitCode {
    fail.print();
    ExitCode::from(fail.code())
}

/// Something this build does not have yet. Not a usage error, but still an exit
/// 2: the command line asked for something unavailable here.
fn missing(problem: &str, hint: &str) -> ExitCode {
    Fail::new(problem, hint).print();
    ExitCode::from(2)
}

#[cfg(test)]
mod tests;
