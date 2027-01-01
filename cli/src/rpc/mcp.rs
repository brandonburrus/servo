//! MCP servers for an app: what `servo mcp` does. The `mcp` plugin knows what a server is and
//! what is in the keychain for it, and this writes the config.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use servo_agent_core::{ProjectConfigPolicy, RedactionBoundary};
use servo_agent_plugin_mcp::{
    self as servers, McpError, Resolved, ServerDef, add_edit, forget_removed_login, is_valid_name,
    logout, parse_server, remove_edit,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    CancelMcpSignIn, CheckMcpServer, ListMcpServers, McpChecked, McpServerRemoved, McpServers,
    McpSignInPage, McpSignedIn, RemoveMcpServer, SaveMcpServer, SignInToMcp, SignOutOfMcp,
};
use servo_agent_plugin_sdk::{
    ConfigChange, ConfigScope, EmptyResult, Error, ErrorCode, RpcError, SecretStore, SecretValue,
    Warning,
};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use super::signing::cancelled;
use super::workspaces::{Result, beside, whole};
use super::{App, failure, refusal};
use crate::manager::for_a_person;
use crate::mcp::{Known, known, untrusted};
use crate::providers::admin::free_name;
use crate::verbs::Load;
use crate::{app, config, plugins};

const PLUGIN: &str = "mcp";

/// Where the values are that an app gave, by server, kind, and key.
const SECRETS: &str = "mcp-servers";

/// What stands in a text for a secret that was in it.
const HIDDEN: &str = "[redacted";

/// The sign-ins that wait for a browser, by server.
#[derive(Default)]
pub(super) struct SigningIn(Mutex<Waiting>);

#[derive(Default)]
struct Waiting {
    /// How many there were, so that one which ends knows whether it is still the one.
    given: u64,
    /// Each with its task once it has a page.
    tasks: BTreeMap<String, (u64, Option<AbortHandle>)>,
}

impl SigningIn {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of the sign-in to the server `name` that the app asks for now, which ends
    /// the one before.
    pub(super) fn next(&self, name: &str) -> u64 {
        let mut waiting = self.waiting();
        waiting.given += 1;
        let mine = waiting.given;
        if let Some((_, Some(task))) = waiting.tasks.insert(name.to_owned(), (mine, None)) {
            task.abort();
        }
        mine
    }

    fn end(&self, name: &str) {
        if let Some((_, Some(task))) = self.waiting().tasks.remove(name) {
            task.abort();
        }
    }

    pub(super) fn end_all(&self) {
        for (_, task) in std::mem::take(&mut self.waiting().tasks).into_values() {
            if let Some(task) = task {
                task.abort();
            }
        }
    }
}

impl Waiting {
    /// Whether the sign-in `mine` is still the one to the server `name`.
    fn is_of(&self, name: &str, mine: u64) -> bool {
        self.tasks.get(name).is_some_and(|(it, _)| *it == mine)
    }
}

impl App {
    /// The owner's servers and those of the project at `cwd`, as `policy` has it.
    fn servers(&self, cwd: Option<&Path>, policy: ProjectConfigPolicy) -> Result<Known> {
        let known = known(self.sources(cwd, policy)?, Load::Listing);
        let known = known.map_err(|fail| failure(&fail))?;
        if !known.plugins.enabled().any(|it| it.id == PLUGIN) {
            return Err(RpcError::of(
                ErrorCode::NotAvailable,
                "the mcp plugin is turned off",
                "run servo plugin enable mcp, or set mcp.disabled to false",
            ));
        }
        Ok(known)
    }

    /// The servers where a write in `scope` goes.
    fn servers_to_change(&self, scope: ConfigScope, cwd: Option<&Path>) -> Result<Known> {
        for_a_person("no MCP server is changed").map_err(refusal)?;
        match scope {
            ConfigScope::Project => {
                self.sources_trusted(cwd)?;
                self.servers(cwd, ProjectConfigPolicy::RequireTrust)
            }
            _ => self.servers(None, ProjectConfigPolicy::UserOnly),
        }
    }

    /// Set the server `name` in the config of `scope`, or take it out.
    fn write_server(
        &self,
        scope: ConfigScope,
        cwd: Option<&Path>,
        name: &str,
        def: Option<&Value>,
    ) -> Result<ConfigChange> {
        let key = format!("mcp.servers.{name}");
        if scope == ConfigScope::Project {
            return self.change_project(cwd, &key, def);
        }
        let sources = app::process_sources().map_err(|error| failure(&error.into()))?;
        match def {
            Some(def) => config::set(&sources, &key, &def.to_string(), plugins::toggle),
            None => config::unset(&sources, &key, plugins::toggle),
        }
        .map_err(|fail| failure(&fail))
    }
}

/// `cwd`, or the owner's home when an app asks about no project.
fn runs_in(app: &App, cwd: Option<&Path>) -> Result<PathBuf> {
    cwd.map_or_else(|| Ok(app.home.clone()), whole)
}

fn refused(error: &McpError) -> RpcError {
    let code = match error.kind() {
        servers::Kind::Usage | servers::Kind::Config => ErrorCode::Invalid,
        servers::Kind::Connect | servers::Kind::Request => ErrorCode::Connect,
        _ => ErrorCode::Other,
    };
    RpcError::of(code, error.problem(), error.hint())
}

fn invalid(problem: impl Into<String>) -> RpcError {
    refusal(Error::Invalid(problem.into()))
}

pub(super) async fn list(app: Arc<App>, asked: ListMcpServers) -> Result<McpServers> {
    beside(move || {
        let policy = ProjectConfigPolicy::SkipUntrusted;
        let known = app.servers(asked.cwd.as_deref(), policy)?;
        let hide = known.plugins.redaction();
        let mut listed = servers::listed(&known.resolved, &known.secrets);
        for server in &mut listed.servers {
            if let Some(def) = &mut server.definition {
                hide.redact_json(def);
            }
        }
        let untrusted = untrusted(&known.skipped, &known.resolved);
        Ok(listed.with_untrusted(untrusted.into_iter().collect()))
    })
    .await
}

/// Put back into `sent` what was hidden in it when the app read it, from what the server
/// `name` of `scope` has.
fn unhide(
    sent: &mut Value,
    resolved: &Resolved,
    name: &str,
    scope: ConfigScope,
    hide: &RedactionBoundary,
) -> Result<()> {
    let has = resolved.servers.get(name);
    if let Some(entry) = has.filter(|entry| entry.scope == scope) {
        let has = entry.def.to_json();
        let mut shown = has.clone();
        hide.redact_json(&mut shown);
        put_back(sent, &shown, &has);
    }
    match holds_hidden(sent) {
        true => Err(invalid(
            "the definition has a hidden secret in a place where the server had none",
        )),
        false => Ok(()),
    }
}

fn put_back(sent: &mut Value, shown: &Value, has: &Value) {
    match (sent, shown, has) {
        (Value::Object(sent), Value::Object(shown), Value::Object(has)) => {
            for (key, sent) in sent {
                if let (Some(shown), Some(has)) = (shown.get(key), has.get(key)) {
                    put_back(sent, shown, has);
                }
            }
        }
        (Value::Array(sent), Value::Array(shown), Value::Array(has)) => {
            for ((sent, shown), has) in sent.iter_mut().zip(shown).zip(has) {
                put_back(sent, shown, has);
            }
        }
        (sent, shown, has) if sent == shown => *sent = has.clone(),
        _ => {}
    }
}

fn holds_hidden(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains(HIDDEN),
        Value::Array(values) => values.iter().any(holds_hidden),
        Value::Object(values) => values.values().any(holds_hidden),
        _ => false,
    }
}

/// Have `place` say what stands for each value that `def` has as `{"given": value}`, by its kind
/// and its key.
fn take_given(
    def: &mut Value,
    mut place: impl FnMut(&str, &str, String) -> Result<Value>,
) -> Result<()> {
    let mut each = |kind: &str, key: &str, value: &mut Value| {
        let given = value.as_object().filter(|it| it.len() == 1);
        let given = given.and_then(|it| it.get("given")?.as_str().map(str::to_owned));
        if let Some(given) = given {
            *value = place(kind, key, given)?;
        }
        Ok(())
    };
    for kind in ["env", "headers"] {
        let values = def.get_mut(kind).and_then(Value::as_object_mut);
        for (key, value) in values.into_iter().flatten() {
            each(kind, key, value)?;
        }
    }
    let secret = def.get_mut("oauth");
    match secret.and_then(|oauth| oauth.get_mut("client_secret")) {
        Some(secret) => each("oauth", "client_secret", secret),
        None => Ok(()),
    }
}

/// The definition an app sent, as one that Servo reads. What is wrong with it is said by its
/// keys, never by a value.
fn read(name: &str, def: &Value) -> Result<ServerDef> {
    if !is_valid_name(name) {
        return Err(invalid(format!(
            "{name} cannot be the name of an MCP server: use lower-case words with single hyphens"
        )));
    }
    parse_server(name, def, "").map_err(|error| refused(&error))
}

pub(super) async fn check(app: Arc<App>, asked: CheckMcpServer) -> Result<McpChecked> {
    for_a_person("no MCP server is started").map_err(refusal)?;
    let CheckMcpServer {
        name,
        definition,
        cwd,
        ..
    } = asked;
    let (from, runs_in) = (Arc::clone(&app), runs_in(&app, cwd.as_deref())?);
    let read = beside(move || {
        let known = from.servers(cwd.as_deref(), ProjectConfigPolicy::SkipUntrusted)?;
        let mut given = Vec::new();
        let def = definition.map(|mut def| {
            let hide = known.plugins.redaction();
            // It is only tried, so it does not matter which file it is from.
            let scope = known.resolved.servers.get(&name).map(|it| it.scope);
            unhide(
                &mut def,
                &known.resolved,
                &name,
                scope.unwrap_or_default(),
                &hide,
            )?;
            take_given(&mut def, |kind, _, value| {
                given.push(value.clone());
                Ok(match kind {
                    // Only a sign-in uses it, and this is none.
                    "oauth" => json!({ "secret": format!("{SECRETS}/none") }),
                    _ => Value::String(value),
                })
            })?;
            read(&name, &def)
        });
        Ok((known, name, def.transpose()?, given))
    });
    let (known, name, def, given) = read.await?;
    let (known, bare) = {
        let runs_in = runs_in.clone();
        beside(move || {
            let bare = known.confines(&runs_in).map_err(|fail| failure(&fail))?;
            Ok((known, bare))
        })
        .await?
    };
    let confinement = bare.as_ref().map(|bare| bare.confinement.clone());
    let (resolved, secrets) = (&known.resolved, &known.secrets);
    let checked = servers::checked(resolved, &name, def, secrets, &runs_in, confinement).await;
    let mut checked = checked.map_err(|error| refused(&error))?;
    if let Some(problem) = &mut checked.problem {
        // A server can repeat what it was given.
        let hide = known.plugins.redaction().with_seeds(&given);
        problem.message = hide.redact_text(&problem.message);
    }
    Ok(checked)
}

/// The secrets of ours that `def` names.
fn ours(def: &Value, name: &str) -> BTreeSet<String> {
    let under = format!("{SECRETS}/{name}/");
    let values = ["env", "headers", "oauth"].into_iter();
    let values = values.filter_map(|kind| def.get(kind)?.as_object());
    let named = values.flat_map(|values| values.values());
    let named = named.filter_map(|value| value.get("secret")?.as_str());
    named
        .filter(|secret| secret.starts_with(&under))
        .map(str::to_owned)
        .collect()
}

/// The definition that a write to the owner's config replaces or takes out.
///
/// Not one of a project: another checkout of it has the same definition, and reads the same
/// secrets.
fn owners(known: &Known, name: &str, scope: ConfigScope) -> Option<Value> {
    let has = known.resolved.servers.get(name)?;
    let owned = scope == ConfigScope::User && has.scope == scope && !has.fixed;
    owned.then(|| has.def.to_json())
}

/// Take `secrets` out of `store`, and say when one could not be.
fn forget(store: &dyn SecretStore, secrets: &BTreeSet<String>) -> Option<Warning> {
    let mut left = secrets.iter().filter_map(|secret| {
        let why = store.remove(secret).err()?;
        Some(Warning::new(
            format!("the secret {secret} is still in the keychain: {why}"),
            format!("run servo secret rm {secret}"),
        ))
    });
    // Each is tried, and one that is left is enough to say.
    let first = left.next();
    left.for_each(drop);
    first
}

/// Put each given value of `def` into `store`, and name it in `def` instead. Gives back the
/// names. When one cannot be kept, none is.
fn keep(store: &dyn SecretStore, name: &str, def: &mut Value) -> Result<BTreeSet<String>> {
    let stored = store.list().map_err(refusal)?;
    let mut taken: BTreeSet<String> = stored.into_iter().map(|entry| entry.name).collect();
    let mut kept = BTreeSet::new();
    let all = take_given(def, |kind, key, value| {
        // Never over one that is there: a definition elsewhere can have it.
        let secret = free_name(&format!("{SECRETS}/{name}/{kind}/{key}"), &taken);
        let value = SecretValue::new(value);
        store.set(&secret, &value).map_err(refusal)?;
        taken.insert(secret.clone());
        kept.insert(secret.clone());
        Ok(json!({ "secret": secret }))
    });
    match all {
        Ok(()) => Ok(kept),
        Err(error) => {
            forget(store, &kept);
            Err(error)
        }
    }
}

pub(super) async fn save(app: Arc<App>, asked: SaveMcpServer) -> Result<ConfigChange> {
    beside(move || {
        let SaveMcpServer {
            name,
            scope,
            definition: mut def,
            replace,
            cwd,
            ..
        } = asked;
        let known = app.servers_to_change(scope, cwd.as_deref())?;
        let hide = known.plugins.redaction();
        unhide(&mut def, &known.resolved, &name, scope, &hide)?;
        // Whatever is wrong with it is said before anything goes to the keychain.
        let mut without = def.clone();
        let mut gives = false;
        take_given(&mut without, |kind, key, _| {
            gives = true;
            Ok(json!({ "secret": format!("{SECRETS}/{name}/{kind}/{key}") }))
        })?;
        let read = read(&name, &without)?;
        if !replace {
            add_edit(&known.resolved, &read, scope).map_err(|error| refused(&error))?;
        }
        let store = known.secrets.store();
        let new = match (gives, &store) {
            (false, _) => BTreeSet::new(),
            (true, Some(store)) => keep(&**store, &name, &mut def)?,
            (true, None) => {
                return Err(RpcError::of(
                    ErrorCode::NotAvailable,
                    "this Servo has no keychain to put a secret in",
                    "enable the secrets plugin, or write the value into the definition",
                ));
            }
        };
        let written = app.write_server(scope, cwd.as_deref(), &name, Some(&def));
        let unused = match (&written, owners(&known, &name, scope)) {
            (Err(_), _) => new,
            (Ok(_), Some(had)) => &ours(&had, &name) - &ours(&def, &name),
            (Ok(_), None) => BTreeSet::new(),
        };
        // One that stays is only of no use.
        store.map(|store| forget(&*store, &unused));
        written
    })
    .await
}

pub(super) async fn remove(app: Arc<App>, asked: RemoveMcpServer) -> Result<McpServerRemoved> {
    beside(move || {
        let RemoveMcpServer {
            name, scope, cwd, ..
        } = asked;
        let known = app.servers_to_change(scope, cwd.as_deref())?;
        let edit = remove_edit(&known.resolved, &name, scope).map_err(|error| refused(&error))?;
        app.write_server(scope, cwd.as_deref(), &name, None)?;
        app.signing_in.end(&name);
        // It is out of the config whatever becomes of these.
        let login = forget_removed_login(&known.resolved, &edit, &known.secrets).err();
        let login = login.map(|error| Warning::new(error.problem(), error.hint()));
        let had = owners(&known, &name, scope).map(|had| ours(&had, &name));
        let store = known.secrets.store();
        let secrets = store.and_then(|store| forget(&*store, &had.unwrap_or_default()));
        Ok(McpServerRemoved::new(login.or(secrets)))
    })
    .await
}

pub(super) fn sign_in(
    app: Arc<App>,
    asked: SignInToMcp,
) -> impl Future<Output = Result<McpSignInPage>> + Send {
    // Taken before the next message is read, so that a cancel after it is of this one.
    let mine = app.signing_in.next(&asked.name);
    begin(app, asked, mine)
}

async fn begin(app: Arc<App>, asked: SignInToMcp, mine: u64) -> Result<McpSignInPage> {
    for_a_person("nobody is signed in").map_err(refusal)?;
    let SignInToMcp { name, cwd, .. } = asked;
    let from = Arc::clone(&app);
    let policy = ProjectConfigPolicy::SkipUntrusted;
    let known = beside(move || from.servers(cwd.as_deref(), policy)).await?;
    let (opens, opened) = oneshot::channel();
    let server = name.clone();
    let signs_in =
        async move { servers::sign_in(&known.resolved, &server, &known.secrets, opens).await };
    app.wait_for_sign_in(name, mine, opened, signs_in).await
}

impl App {
    /// Answer with the page that `opened` gives, and tell the app how `signs_in` ends after that,
    /// unless another one for the server `name` or a cancel comes first. Without a page, why it
    /// ended is the answer. `mine` is the number that it was given.
    pub(super) async fn wait_for_sign_in(
        self: &Arc<Self>,
        name: String,
        mine: u64,
        opened: oneshot::Receiver<String>,
        signs_in: impl Future<Output = std::result::Result<Vec<String>, McpError>> + Send + 'static,
    ) -> Result<McpSignInPage> {
        let mut signs_in = Box::pin(signs_in);
        let url = tokio::select! {
            biased;
            opened = opened => opened.map_err(|_| RpcError::of(
                ErrorCode::Connect,
                format!("the MCP server {name} has no page to sign in at"),
                "check its address and try again",
            ))?,
            ended = &mut signs_in => {
                let problem = "the sign-in ended before it began".to_owned();
                return Err(ended.map_or_else(
                    |error| refused(&error),
                    |_| refusal(Error::Other(problem)),
                ));
            }
        };
        let app = Arc::clone(self);
        let mut waiting = self.signing_in.waiting();
        if !waiting.is_of(&name, mine) {
            return Err(cancelled());
        }
        let server = name.clone();
        let task = tokio::spawn(async move {
            let told = match signs_in.await {
                Ok(scopes) => McpSignedIn::new(&server, scopes),
                Err(error) => McpSignedIn::new(&server, Vec::new())
                    .with_problem(Some(Warning::new(error.problem(), error.hint()))),
            };
            let mut waiting = app.signing_in.waiting();
            if waiting.is_of(&server, mine) {
                waiting.tasks.remove(&server);
                app.tell(&told);
            }
        });
        let task = Some(task.abort_handle());
        waiting.tasks.insert(name, (mine, task));
        Ok(McpSignInPage::new(url))
    }
}

pub(super) fn cancel(
    app: Arc<App>,
    asked: CancelMcpSignIn,
) -> impl Future<Output = Result<EmptyResult>> + Send {
    // As above: one that is asked for after this is not the one that is cancelled.
    app.signing_in.end(&asked.name);
    std::future::ready(Ok(EmptyResult::new()))
}

pub(super) fn sign_out(
    app: Arc<App>,
    asked: SignOutOfMcp,
) -> impl Future<Output = Result<EmptyResult>> + Send {
    app.signing_in.end(&asked.name);
    signed_out(app, asked)
}

async fn signed_out(app: Arc<App>, asked: SignOutOfMcp) -> Result<EmptyResult> {
    beside(move || {
        let known = app.servers(asked.cwd.as_deref(), ProjectConfigPolicy::SkipUntrusted)?;
        logout(&known.resolved, &asked.name, &known.secrets).map_err(|error| refused(&error))?;
        Ok(EmptyResult::new())
    })
    .await
}

#[cfg(test)]
mod tests;
