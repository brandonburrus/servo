//! `servo mcp`: list, add, remove, and log in and out of MCP servers.
//!
//! What a server is, how it is validated, and what a listing says of it are the
//! plugin's; this reads config the way the plugin will, hands the plugin's answers
//! to the person, and writes the edits the plugin asks for through core's JSONC
//! writer. A failure of the invocation (a bad flag, a name nothing defines, an
//! untrusted project) exits 2 in the usual two lines; a failure of a server exits 1,
//! because it is the server that failed and not the way it was asked about.

use servo_agent_sdk::json::sorted;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::Path;

use serde_json::{Value, json};
use servo_agent_core::{
    ConfigOverride, LoadedConfig, PluginSet, ProjectContent, ProjectTrustGate, SandboxConfig,
    Sources, TrustError, TrustStore, edit_plugin_setting, plugin_config,
};
use servo_agent_plugin_mcp::{
    self as mcp_plugin, Entry, Kind, McpError, Resolved, Row, RowStatus, ServerDef, ToolInfo,
    add_edit, definition_text, escape_json, forget_removed_login, login_report, logout,
    logout_report, named_for_editor, overridden, remove_edit, resolve, server_from_json,
    status_text, toggle_edit, tool_listing,
};
use servo_agent_sdk::host::SecretsSlot;
use servo_agent_sdk::{ConfigScope, SecretsHandle, joined};

use crate::app;
use crate::args::{Fail, McpArgs};
use crate::out::{self, Out};
use crate::sandbox::{Bare, SandboxPaths};
use crate::table::{Gives, column};
use crate::verbs::{Load, Needs, Verb};
use crate::waits::Waits;
use crate::{plugins, style, table};

/// Run one `servo mcp` form.
pub(crate) fn run(args: McpArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = app::process_sources()
        .map_err(app::fail_from)?
        .with_overrides(overrides);
    let loaded = load(verb, &sources)?;
    let mut stdout = Out::stdout();
    let mut stderr = io::stderr();
    let announced = std::sync::Mutex::new(None);
    let announce = |text: &str| {
        if let Err(fail) = out::line(style::stdout(text))
            && let Ok(mut slot) = announced.lock()
        {
            *slot = Some(fail);
        }
    };
    let code = run_loaded(args, &loaded, &mut stdout, &mut stderr, &announce)?;
    if let Ok(Some(fail)) = announced.into_inner() {
        return Err(fail);
    }
    Ok(code)
}

/// The config an invocation works from.
struct Loaded {
    needs: Needs,
    known: Known,
    _waits: Waits,
}

impl std::ops::Deref for Loaded {
    type Target = Known;

    fn deref(&self) -> &Known {
        &self.known
    }
}

/// Read the servers the way the plugin will, and find the secret store they use.
///
/// An untrusted project's servers are skipped and reported rather than refused, so a
/// listing still answers there and says what it left out; a write to that project is
/// refused by core when it is asked for.
fn load(verb: &Verb, sources: &Sources) -> Result<Loaded, Fail> {
    let sources = sources.clone().with_project_config(verb.needs.policy()?);
    let known = known(sources, verb.needs.plugin_set()?)?;
    Ok(Loaded {
        needs: verb.needs,
        _waits: Waits::say(plugins::statuses(&known.plugins)),
        known,
    })
}

/// The servers of a config, and what a look at them needs.
pub(crate) struct Known {
    pub(crate) sources: Sources,
    pub(crate) resolved: Resolved,
    pub(crate) secrets: SecretsHandle,
    /// Project config that was left out because the project is not trusted.
    pub(crate) skipped: Vec<ProjectTrustGate>,
    pub(crate) plugins: PluginSet,
    sandbox: SandboxConfig,
    sensitive: Vec<String>,
}

impl Known {
    /// What the servers of a project run in, for a look at them from `cwd`. `None` when
    /// each of them runs outside.
    pub(crate) fn confines(&self, cwd: &Path) -> Result<Option<Bare>, Fail> {
        let inside = |it: &Entry| !it.outside;
        if !self.resolved.servers.values().any(inside) {
            return Ok(None);
        }
        let paths = SandboxPaths {
            cwd: cwd.to_path_buf(),
            ..SandboxPaths::of(&self.sources)?
        };
        let env = &self.sources.env;
        Bare::new(&self.plugins, &self.sandbox, &paths, env, &self.sensitive).map(Some)
    }
}

pub(crate) fn known(mut sources: Sources, load: Load) -> Result<Known, Fail> {
    let read = LoadedConfig::read_reviewed(&mut sources).map_err(app::fail_from)?;
    let setup = read.prompt_setup();
    let host = app::host_context(&sources);
    let resolved =
        resolve(&plugin_config(&setup.plugins, "mcp", &host)).map_err(|error| fail(&error))?;
    let set = plugins::register(&setup.plugins, &setup.pricing, &sources, load)
        .map_err(app::fail_plugin)?;
    let slot = SecretsSlot::new();
    slot.provide(set.secret_store());
    let secrets = slot.handle();
    Ok(Known {
        sources,
        resolved,
        secrets,
        skipped: read.skipped().to_vec(),
        plugins: set,
        sandbox: read.sandbox_setup().sandbox,
        sensitive: setup.sensitive_values,
    })
}

fn run_loaded(
    args: McpArgs,
    loaded: &Loaded,
    out: &mut dyn Write,
    err: &mut dyn Write,
    announce: &(dyn Fn(&str) + Sync),
) -> Result<u8, Fail> {
    match args {
        McpArgs::Ls { json } => ls(loaded, json, out, err),
        McpArgs::Tools { name, json } => tools(loaded, &name, json, out, err),
        McpArgs::Add(request) => {
            let (def, scope) = request.build().map_err(|error| fail(&error))?;
            add(loaded, &def, scope, out)
        }
        McpArgs::AddJson { name, json, scope } => {
            let text = match json.as_str() {
                "-" => read_stdin()?,
                _ => json,
            };
            let def = server_from_json(name.as_deref(), &text).map_err(|error| fail(&error))?;
            add(loaded, &def, scope, out)
        }
        McpArgs::Rm { name, scope } => remove(loaded, &name, scope, out, err),
        McpArgs::Login { name } => login(loaded, &name, out, err, announce),
        McpArgs::Logout { name } => match logout(&loaded.resolved, &name, &loaded.secrets) {
            Ok(was) => {
                writeln!(out, "{}", style::stdout(logout_report(&name, was)))
                    .map_err(write_error)?;
                Ok(0)
            }
            Err(error) => failed(&error, err),
        },
        McpArgs::Approve { name } => approve(loaded, &name, out),
        McpArgs::Switch {
            name,
            scope,
            disabled,
        } => switch(loaded, &name, scope, disabled, out),
    }
}

fn ls(loaded: &Loaded, json: bool, out: &mut dyn Write, err: &mut dyn Write) -> Result<u8, Fail> {
    let bare = loaded.confines(&loaded.sources.cwd)?;
    let rows = crate::runtime(loaded.needs)?.block_on(mcp_plugin::overview(
        &loaded.resolved,
        &loaded.secrets,
        &loaded.sources.cwd,
        bare.as_ref().map(|bare| bare.confinement.clone()),
    ));
    if json {
        write_json(out, &rows_json(&rows))?;
    } else {
        write!(out, "{}", table(&rows)).map_err(write_error)?;
    }
    for root in untrusted(&loaded.skipped, &loaded.resolved) {
        writeln!(
            err,
            "{}",
            style::stderr(format_args!(
                "warning: the project at {} is not trusted, so its MCP servers are not listed",
                root
            ))
        )
        .map_err(write_error)?;
        writeln!(
            err,
            "{}",
            style::hint("run servo trust grant in that project to include them")
        )
        .map_err(write_error)?;
    }
    let file = &loaded.resolved.project_file;
    for ignored in &file.ignored {
        writeln!(err, "{}", style::stderr(ignored)).map_err(write_error)?;
    }
    for warning in file.warnings.iter().chain(&loaded.resolved.left_out) {
        let problem = style::stderr(format_args!("warning: {}", warning.problem));
        writeln!(err, "{problem}\n{}", style::hint(&warning.hint)).map_err(write_error)?;
    }
    Ok(0)
}

/// The untrusted projects whose MCP servers were left out, from config or a
/// file of another tool.
pub(crate) fn untrusted(skipped: &[ProjectTrustGate], resolved: &Resolved) -> BTreeSet<String> {
    let gates = skipped.iter().filter(|gate| defines_servers(gate));
    let root = resolved.project_root.as_deref();
    let root = root.filter(|_| !resolved.project_file.untrusted.is_empty());
    gates
        .map(|gate| gate.root().to_string())
        .chain(root.map(|root| root.display().to_string()))
        .collect()
}

/// Whether the config a gate skipped held MCP servers, which are all this lists.
fn defines_servers(gate: &ProjectTrustGate) -> bool {
    gate.keys()
        .iter()
        .any(|key| key == "mcp" || key.starts_with("mcp."))
}

fn tools(
    loaded: &Loaded,
    name: &str,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Fail> {
    let bare = loaded.confines(&loaded.sources.cwd)?;
    let listed = crate::runtime(loaded.needs)?.block_on(mcp_plugin::tools(
        &loaded.resolved,
        name,
        &loaded.secrets,
        &loaded.sources.cwd,
        bare.as_ref().map(|bare| bare.confinement.clone()),
    ));
    let tools = match listed {
        Ok(tools) => tools,
        Err(error) => return failed(&error, err),
    };
    write!(out, "{}", tools_output(name, &tools, json)?).map_err(write_error)?;
    Ok(0)
}

fn add(
    loaded: &Loaded,
    def: &ServerDef,
    scope: ConfigScope,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    let edit = add_edit(&loaded.resolved, def, scope).map_err(|error| fail(&error))?;
    let report = edit_plugin_setting(&loaded.sources, &edit).map_err(app::fail_from)?;
    let next = match def.disabled {
        true => format!(
            "It is disabled. Turn it on with servo mcp enable {} --scope {}.",
            def.name,
            scope.as_str()
        ),
        false => "It starts with the next session, or after /reload in a running one.".to_owned(),
    };
    let instead = match overridden(&loaded.resolved, &def.name) {
        Some(file) => format!("\nIt is used instead of the one in {}.", file.display()),
        None => String::new(),
    };
    writeln!(
        out,
        "{}",
        style::stdout(format_args!(
            "Added MCP server {} to {}{instead}\n{next}",
            def.name,
            report.file.display()
        ))
    )
    .map_err(write_error)?;
    Ok(0)
}

/// The JSON of `servo mcp add-json -`.
fn read_stdin() -> Result<String, Fail> {
    io::read_to_string(io::stdin()).map_err(|error| {
        Fail::new(
            format!("stdin could not be read: {error}"),
            "pass the server's JSON as an argument instead",
        )
    })
}

fn remove(
    loaded: &Loaded,
    name: &str,
    scope: ConfigScope,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Fail> {
    let edit = remove_edit(&loaded.resolved, name, scope).map_err(|error| fail(&error))?;
    let report = edit_plugin_setting(&loaded.sources, &edit).map_err(app::fail_from)?;
    writeln!(
        out,
        "{}",
        style::stdout(format_args!(
            "Removed MCP server {name} from {}\nIt stops with the next session, or after /reload in a running one.",
            report.file.display()
        ))
    )
    .map_err(write_error)?;
    // The entry is already gone, so a store that cannot delete the login is reported
    // after it, as the server's problem rather than the invocation's.
    match forget_removed_login(&loaded.resolved, &edit, &loaded.secrets) {
        Ok(true) => writeln!(out, "Deleted its stored login.").map_err(write_error)?,
        Ok(false) => {}
        Err(error) => return failed(&error, err),
    }
    Ok(0)
}

/// `servo mcp enable <name>` and `disable <name>`.
fn switch(
    loaded: &Loaded,
    name: &str,
    scope: ConfigScope,
    disabled: bool,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    let toggle =
        toggle_edit(&loaded.resolved, name, scope, disabled).map_err(|error| fail(&error))?;
    let (done, state) = match disabled {
        true => ("Disabled", "disabled"),
        false => ("Enabled", "enabled"),
    };
    let mut lines = Vec::new();
    match toggle.edit {
        Some(edit) => {
            let report = edit_plugin_setting(&loaded.sources, &edit).map_err(app::fail_from)?;
            lines.push(format!(
                "{done} MCP server {name} in {}",
                report.file.display()
            ));
            lines.push(
                "It applies with the next session, or after /reload in a running one.".to_owned(),
            );
            if scope == ConfigScope::Project {
                lines.push(
                    "The project's files changed, so trust it again with servo trust grant."
                        .to_owned(),
                );
            }
        }
        None => lines.push(format!(
            "MCP server {name} is already {state} in {}",
            toggle.file.display()
        )),
    }
    if let Some(file) = toggle.shadowed_by {
        lines.push(format!(
            "The definition in {} is the one in effect here.",
            file.display()
        ));
    }
    writeln!(out, "{}", style::stdout(lines.join("\n"))).map_err(write_error)?;
    Ok(0)
}

fn login(
    loaded: &Loaded,
    name: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
    announce: &(dyn Fn(&str) + Sync),
) -> Result<u8, Fail> {
    let granted = crate::runtime(loaded.needs)?.block_on(mcp_plugin::login(
        &loaded.resolved,
        name,
        &loaded.secrets,
        announce,
    ));
    match granted {
        Ok(scopes) => {
            writeln!(out, "{}", style::stdout(login_report(name, &scopes))).map_err(write_error)?;
            Ok(0)
        }
        Err(error) => failed(&error, err),
    }
}

fn approve(loaded: &Loaded, name: &str, out: &mut dyn Write) -> Result<u8, Fail> {
    if let Some(root) = untrusted(&loaded.skipped, &loaded.resolved).first() {
        return Err(Fail::new(
            format!("the project at {root} is not trusted, so its MCP servers are not loaded"),
            format!("run servo trust grant in {root}, then approve {name} again"),
        ));
    }
    let configured = loaded.resolved.servers.get(name).cloned();
    let named = || named_for_editor(&app::host_context(&loaded.sources), name);
    let entry = configured.or_else(named).ok_or_else(|| {
        Fail::new(
            format!("no MCP server named {name} is defined"),
            "run servo mcp ls to see the servers defined here",
        )
    })?;
    if entry.scope != ConfigScope::Project {
        return Err(Fail::new(
            format!("MCP server {name} is defined in user config"),
            "user-scoped servers are always approved; servo mcp approve is only for project servers",
        ));
    }
    // Walked again, not taken from the review the servers were loaded under: an approval
    // is kept, so a definition that changed while it was being read must not get one.
    let content = ProjectContent::resolve(&loaded.sources.cwd).map_err(trust_fail)?;
    let store = TrustStore::for_env(&loaded.sources.env).map_err(trust_fail)?;
    if !store.status(&content).map_err(trust_fail)? {
        return Err(Fail::new(
            format!(
                "the project at {} is not trusted for its current content",
                content.root()
            ),
            format!(
                "run servo trust grant in {}, then approve {name} again",
                content.root()
            ),
        ));
    }
    store
        .approve(&content, "mcp", name, &entry.def.definition_sha256())
        .map_err(trust_fail)?;
    let variables = entry.def.variables();
    let reads = match variables.is_empty() {
        true => String::new(),
        false => format!(
            "It reads {} from Servo's environment.\n",
            joined(&variables)
        ),
    };
    let defined = definition_text(&entry.def);
    writeln!(
        out,
        "{}",
        style::stdout(format_args!(
            "Approved MCP server {name} for project {}\n{defined}{reads}It starts with the next session, or after /reload in a running one.",
            content.root()
        ))
    )
    .map_err(write_error)?;
    Ok(0)
}

fn trust_fail(error: TrustError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

/// The listing as a table: the columns the spec names, one row per definition.
fn table(rows: &[Row]) -> String {
    let headers = vec![
        column("NAME", Gives::Nothing),
        column("TYPE", Gives::Nothing),
        column("SCOPE", Gives::Nothing),
        column("STATUS", Gives::Wraps),
        column("TOOLS", Gives::Nothing),
        column("SOURCE", Gives::Start),
    ];
    let rows = rows
        .iter()
        .map(|row| {
            let tools = match row.status {
                RowStatus::Ready { tools } => tools.to_string(),
                _ => "-".to_owned(),
            };
            let source = match row.file.as_os_str().is_empty() {
                true => "-".to_owned(),
                false => row.file.display().to_string(),
            };
            vec![
                row.name.clone(),
                row.transport.to_owned(),
                row.scope.as_str().to_owned(),
                status_text(&row.status),
                tools,
                source,
            ]
        })
        .collect();
    table::render(headers, rows)
}

/// The listing as `--json` prints it, where each status carries what only it has.
fn rows_json(rows: &[Row]) -> Value {
    Value::Array(
        rows.iter()
            .map(|row| {
                let mut object = json!({
                    "name": row.name,
                    "type": row.transport,
                    "scope": row.scope.as_str(),
                    "source": row.file.display().to_string(),
                    "status": row.status.word(),
                });
                match &row.status {
                    RowStatus::Ready { tools } => object["tools"] = json!(tools),
                    RowStatus::Failed(reason) => object["error"] = json!(reason),
                    RowStatus::Shadowed { by } => {
                        object["shadowed_by"] = json!(by.display().to_string());
                    }
                    RowStatus::NeedsLogin | RowStatus::NeedsApproval | RowStatus::Disabled => {}
                }
                object
            })
            .collect(),
    )
}

/// What `tools` prints for the tools it found.
fn tools_output(name: &str, tools: &[ToolInfo], json: bool) -> Result<String, Fail> {
    if json {
        return Ok(format!("{}\n", pretty(&tools_json(tools))?));
    }
    if tools.is_empty() {
        return Ok(format!(
            "{}\n",
            style::stdout(format_args!("{name} offers no tools"))
        ));
    }
    Ok(tool_listing(tools))
}

fn tools_json(tools: &[ToolInfo]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|tool| {
                let mut object = json!({ "name": tool.name, "input_schema": tool.input_schema });
                if let Some(title) = &tool.title {
                    object["title"] = json!(title);
                }
                if let Some(description) = &tool.description {
                    object["description"] = json!(description);
                }
                object
            })
            .collect(),
    )
}

fn write_json(out: &mut dyn Write, value: &Value) -> Result<(), Fail> {
    writeln!(out, "{}", pretty(value)?).map_err(write_error)
}

fn pretty(value: &Value) -> Result<String, Fail> {
    serde_json::to_string_pretty(&sorted(value.clone()))
        .map(|text| escape_json(&text).into_owned())
        .map_err(|error| {
            Fail::new(
                format!("the listing could not be serialized: {error}"),
                "this is a bug in servo",
            )
        })
}

fn write_error(error: io::Error) -> Fail {
    Fail::new(
        format!("the output could not be written: {error}"),
        "redirect stdout to a file or pipe",
    )
}

fn fail(error: &McpError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

/// A failure the plugin reported: a usage or config mistake is the invocation's and
/// exits 2 like any other; everything else is a server that could not be started or
/// reached, which prints the same two lines and exits 1.
fn failed(error: &McpError, err: &mut dyn Write) -> Result<u8, Fail> {
    match error.kind() {
        Kind::Usage | Kind::Config => Err(fail(error)),
        _ => {
            writeln!(err, "{}", style::error(error.problem())).map_err(write_error)?;
            writeln!(err, "{}", style::hint(error.hint())).map_err(write_error)?;
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests;
