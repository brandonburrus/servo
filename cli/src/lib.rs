//! The Servo harness: argument parsing, plugin wiring, and surface selection.
//!
//! The `servo` binary is a thin shell around [`run`]. The same entry point lets a
//! test build link additional plugins without shipping them in the published CLI.

mod agent;
mod answer;
mod app;
mod args;
mod assemble;
mod blocking;
mod changelog;
mod child;
mod config;
mod docs;
mod doctor;
mod hint;
mod inspect;
mod logging;
mod manager;
mod mcp;
mod out;
mod permissions_cmd;
mod plan;
mod plugins;
mod refused;
mod relay;
mod run;
mod sandbox;
mod secrets;
mod servo_paths;
mod sessions;
mod shim;
mod sink;
mod skills;
mod style;
mod table;
mod telemetry;
mod trust;
mod unsaved;
mod usage;
mod verbs;
mod version;
mod worktree;
mod worktree_cmd;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use servo_agent_core::{ConfigOverride, ProjectConfigPolicy};
use servo_agent_sdk::{
    ConfigAdmin, Error, FrontendHost, FrontendStart, Plugin, PluginAdmin, ResumeTarget,
    SessionControl, SessionSurfaces, Sessions, WorktreeAdmin,
};

use args::{
    Access, Command, Fail, InspectArgs, PluginArgs, Reopen, RunArgs, SandboxArgs, SessionArgs,
    TerminalArgs,
};
use verbs::{Needs, Verb};

/// Parse the arguments, assemble the plugin set, and run the requested surface.
///
/// `program` is the binary's own name, which distinguishes an ordinary start from
/// a plugin command shim. A plugin in `plugins` whose id matches a shipped plugin
/// replaces it in place; the rest are appended after the shipped plugins. This is
/// a process entry point and installs its plugin list once per process.
pub fn run(program: &str, plugins: Vec<Arc<dyn Plugin>>) -> ExitCode {
    plugins::install(program, plugins);
    dispatch(program, std::env::args_os())
}

/// [`run`] over a command line the caller supplies, argv0 first.
fn dispatch(program: &str, mut args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    // Started under a command's name, this binary is that command's shim and the
    // arguments are the command's, not servo's.
    if let Some(name) = args
        .next()
        .as_deref()
        .and_then(|argv0| shim::invoked_as(argv0, program))
    {
        let argv: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        return as_command(&name, &argv);
    }
    let raw_args: Vec<std::ffi::OsString> = args.collect();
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
        overrides,
        command,
        verb,
        ..
    } = invocation;
    match command {
        Command::Help(topic) => printed(|out| out.text(style::stdout(args::help(topic, access)))),
        Command::Version => printed(|out| out.line(version::line())),
        Command::Docs(docs_args) => match docs::run(docs_args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Run(run_args) => run_task(run_args, needs, access, verb, overrides),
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
        Command::Session(SessionArgs::Fork { id, at }) => match sessions::fork(&id, at) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Move { id, dir }) => match sessions::moving::run(&id, &dir) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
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
        Command::Sandbox(SandboxArgs::Status { json }) => {
            match sandbox::status(json, verb, &overrides) {
                Ok(code) => ExitCode::from(code),
                Err(fail) => usage(fail),
            }
        }
        Command::Doctor(mode) => match doctor::run(mode, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Skill(skill_args) => match skills::run(skill_args, access, verb, &overrides) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Usage(usage_args) => match usage::run(usage_args, verb, &overrides) {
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
        Command::Config(config_args) => match config::run(config_args) {
            Ok(code) => ExitCode::from(code),
            Err(fail) => usage(fail),
        },
        Command::Session(SessionArgs::Ls { all, json }) => match sessions::ls(all, json) {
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
    if access == Access::Human {
        unsaved::sweep();
    }
    let runtime = match runtime(needs) {
        Ok(runtime) => runtime,
        Err(fail) => return usage(fail),
    };
    let mut left = None;
    let ran = runtime.block_on(run::run(args, access, verb, overrides.clone(), &mut left));
    // Whatever still held the session goes with the tasks of the runtime.
    drop(runtime);
    if let Some(top) = left {
        // Deleting can wait for git. The next start finishes one that is cut short.
        let signals = self::runtime(needs);
        if let Ok(signals) = &signals {
            signals.spawn(run::exit_on_signal());
        }
        unsaved::delete(&top, &overrides);
    }
    match ran {
        Ok(code) => ExitCode::from(code),
        Err(fail) => usage(fail),
    }
}

/// What the terminal surface is asked to start on.
///
/// How much of a command to show is the one thing it takes from config, and
/// [`surface`] reads that once the session has said which workspace it runs in:
/// a resume of another project's session reads that project's setting, so the
/// reading cannot happen before the workspace is known.
fn started(terminal: &TerminalArgs) -> Result<FrontendStart, Fail> {
    let resume = match &terminal.resume {
        None => None,
        Some(Reopen::Latest) => Some(ResumeTarget::Latest),
        Some(Reopen::Named(words)) => Some(ResumeTarget::Id(sessions::find(words)?.to_string())),
    };
    Ok(FrontendStart::default()
        .with_resume(resume)
        .with_model(terminal.model.clone())
        .with_effort(terminal.effort.clone())
        .with_worktree(terminal.worktree.clone())
        .with_prompt(terminal.prompt.clone()))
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
    let app::Rendered { prompt, plugins } = rendered;
    let commands = app::with_program(plugins.index());
    let tools = vec![servo_agent_sdk::bash_tool_schema()];
    // Plugin load warnings are for the surfaces that start sessions; this only
    // reports the prompt, which none of them are part of.
    if json {
        match serde_json::to_string_pretty(&inspect::report(&prompt, &tools, &commands)) {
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
fn runtime(needs: Needs) -> Result<tokio::runtime::Runtime, Fail> {
    if !needs.runtime {
        return Err(Fail::new(
            "this command declares no async runtime",
            "this is a bug in servo",
        ));
    }
    // The terminal surface draws and polls while commands run. A blocking
    // keychain read on the session must not hold the thread that drives it.
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            Fail::new(
                format!("the async runtime could not start: {error}"),
                "this is a bug in servo",
            )
        })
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
    overrides: Vec<ConfigOverride>,
) -> ExitCode {
    unsaved::sweep();
    let mut start = match started(&terminal) {
        Ok(start) => start,
        Err(fail) => return usage(fail),
    };
    // A resume settles what a killed servo left running before anything that can
    // fail: a config that will not load must not end the command with those
    // processes still writing to the workspace. The resume itself is what commits
    // the verdicts, so this pass only stops what is still running.
    //
    // It also says where the session was stored, and that is where the settings
    // come from: a resume runs in the directory the session was started in, so
    // resuming project A from project B must read A's config and not B's.
    let at = start.resume.as_ref().and_then(manager::settle_leftovers);
    if let Some((id, folder)) = &at
        && let Err(fail) = assemble::has_its_folder(id, folder)
    {
        return usage(fail);
    }
    let cwd = at.as_ref().map(|(_, folder)| Path::new(folder));
    let inspection = match trust::inspect(cwd, &overrides) {
        Ok(inspection) => inspection,
        Err(fail) => {
            if let Some(target) = start.resume.as_ref() {
                manager::settle_leftovers(target);
            }
            return usage(fail);
        }
    };
    let question = inspection.question;
    // An untrusted project's gated config is ignored until the surface asks and
    // the answer says otherwise; everything the bootstrap can show is safe.
    let policy = if question.is_some() {
        ProjectConfigPolicy::IgnoreUntrusted
    } else {
        ProjectConfigPolicy::RequireTrust
    };
    // The surface is chosen from the plugins the configuration left on, so a
    // config that will not load is the config's problem, said as one.
    let loaded = match inspection.loaded {
        Some(loaded) => Ok(loaded),
        None => app::read_at(cwd, policy, &overrides),
    };
    let config = match loaded {
        Ok(loaded) => loaded,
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
    let setup = config.prompt_setup();
    let registered = needs.plugin_set().and_then(|load| {
        plugins::register(&setup.plugins, &setup.pricing, config.sources(), load)
            .map_err(app::fail_plugin)
    });
    let plugins_on = match registered {
        Ok(plugins) => plugins,
        Err(fail) => {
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
                &format!("the {id} frontend is off: the {plugin} plugin is disabled"),
                &app::enable_hint(&plugin),
            ),
            None => usage(absent),
        };
    };
    // The level comes from the workspace the session runs in, which is known
    // only here: `started` read it from the directory the command was typed in,
    // and that is the wrong project whenever one is resumed from another.
    start.presentation = manager::presentation_of(&setup.tui);
    style::adopt(&setup.tui.theme);
    start.theme = setup.tui.theme;
    let runtime = match runtime(needs) {
        Ok(runtime) => runtime,
        Err(fail) => return usage(fail),
    };
    // The commands go in before the surface can accept a typed line, so a
    // `/name` line always has somewhere to go.
    chosen.frontend.install(chosen.commands);
    chosen
        .frontend
        .install_prompt_adornments(chosen.prompt_adornments);
    chosen.frontend.install_statuses(chosen.statuses);
    let manager = manager::Manager::with_startup(
        at.as_ref()
            .map(|(_, folder)| std::path::PathBuf::from(folder)),
        policy,
        question,
        Some(chosen.id.clone()),
        overrides,
    )
    .permitting(assemble::StartPermissions {
        mode: terminal.permissions,
        ..assemble::StartPermissions::default()
    });
    // The first session opened takes this rather than loading it all again.
    let assembled = Arc::new(match needs.plugin_set() {
        Ok(verbs::Load::Full) => manager.holding(app::Startup {
            config,
            plugins: plugins_on,
        }),
        _ => manager,
    });
    let sessions: Arc<dyn Sessions> = assembled.clone();
    let control: Arc<dyn SessionControl> = assembled.clone();
    let surfaces: Arc<dyn SessionSurfaces> = assembled.clone();
    let config: Arc<dyn ConfigAdmin> = assembled.clone();
    let plugins: Arc<dyn PluginAdmin> = assembled.clone();
    let worktrees: Arc<dyn WorktreeAdmin> = assembled;
    let host = FrontendHost::new(sessions)
        .with_control(control)
        .with_surfaces(surfaces)
        .with_config(config)
        .with_plugins(plugins)
        .with_worktrees(worktrees);
    match runtime.block_on(chosen.frontend.run(host, start)) {
        Ok(code) => ExitCode::from(code),
        // What an option asked for can be refused only once the session opens, and
        // that refusal has its own hint.
        Err(error) => {
            let said = match error {
                Error::Invalid(refused) => refused,
                other => other.to_string(),
            };
            usage(Fail::read(&said, "the session could not be started"))
        }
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

#[cfg(test)]
mod tests;
