//! `servo plugin` for Agent Plugins: install one after showing what is in it, remove one,
//! and list them. The code calls one a package.
//!
//! What a package says of itself is somebody else's text, so everything here that comes from
//! one goes through [`printable`] before it reaches the terminal.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use servo_agent_core::packages::{
    self, At, Candidate, Contents, Found, Grant, Harness, Hook, Origin, PackageError,
    PackagesConfig, Source, State, Status, Transport,
};
use servo_agent_core::{
    ProjectConfigPolicy, Sources, forget_package, grant_to_package, load_packages_config,
    packages_key, set_package_disabled,
};
use servo_agent_plugin_sdk::BASE_ENV;
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::packages::{PackageHarness, PackageProgram};
use servo_agent_plugin_sdk::palette::Role;

use crate::args::{AddPackage, Fail};
use crate::out::unwritten;
use crate::table::{Gives, printable, printable_json};
use crate::worktree_cmd::{Ask, on_terminal};
use crate::{app, plugins, sessions, style, table};

/// What a registry that is reached through a proxy, or with a certificate of its own, needs
/// beside [`BASE_ENV`].
const NETWORK_ENV: [&str; 9] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// The longest list of names that is written out whole.
const MANY: usize = 40;

/// Where packages are, and the settings that say what each may do.
pub(crate) struct Context {
    sources: Sources,
    home: PathBuf,
    config: PackagesConfig,
}

impl Context {
    fn load() -> Result<Self, Fail> {
        let policy = ProjectConfigPolicy::IgnoreUntrusted;
        Self::of(app::sources_at(None, policy, &[][..].into())?)
    }

    fn of(sources: Sources) -> Result<Self, Fail> {
        let home = home_of(&sources).ok_or_else(|| {
            Fail::new(
                "there is no servo home to keep Agent Plugins in",
                "set HOME, or SERVO_HOME",
            )
        })?;
        let config = load_packages_config(&sources).map_err(app::fail_from)?;
        Ok(Self {
            sources,
            home,
            config,
        })
    }
}

fn home_of(sources: &Sources) -> Option<PathBuf> {
    let home = sources.servo_home()?;
    Some(sessions::absolute_home(&home).unwrap_or(home))
}

fn fail(error: &PackageError) -> Fail {
    Fail::new(printable(error.problem()), printable(error.hint()))
}

/// Something that went wrong once the command was understood: the two lines, and exit `1`.
fn refuse(refusal: &Fail) -> Result<u8, Fail> {
    refusal.print();
    Ok(1)
}

/// Ask a question that only `y` or `yes` agrees to.
fn agrees(ask: &mut dyn FnMut(&str) -> io::Result<String>, question: &str) -> Result<bool, Fail> {
    let question = style::stdout(format_args!("{question} [y/N] ")).to_string();
    let answer = ask(&question).map_err(|error| {
        Fail::new(
            format!("the answer could not be read: {error}"),
            "run it in a terminal",
        )
    })?;
    let answer = answer.trim();
    Ok(["y", "yes"]
        .iter()
        .any(|yes| answer.eq_ignore_ascii_case(yes)))
}

/// Run `command` with a way to ask, when there is a terminal to ask on.
fn asking(command: impl FnOnce(Option<Ask<'_>>) -> Result<u8, Fail>) -> Result<u8, Fail> {
    let mut on_terminal = on_terminal;
    match io::stdin().is_terminal() {
        true => command(Some(&mut on_terminal)),
        false => command(None),
    }
}

/// `servo plugin add <source> [<name>]`.
pub(crate) fn add(asked: &AddPackage) -> Result<u8, Fail> {
    let context = Context::load()?;
    asking(|ask| add_in(&context, asked, ask, &mut crate::out::Out::stdout()))
}

fn add_in(
    context: &Context,
    asked: &AddPackage,
    mut ask: Option<Ask<'_>>,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    let user_home = app::user_home(&context.sources.env);
    let source = Source::parse(&asked.source, &context.sources.cwd, user_home.as_deref());
    let source = source.map_err(|error| fail(&error))?;
    let mut candidate = match packages::find(&context.home, &source, asked.name.as_deref()) {
        Ok(Found::Package(candidate)) => *candidate,
        Ok(Found::List(shelf)) => return Err(several(asked, &shelf.names())),
        Err(error) => return refuse(&fail(&error)),
    };
    let name = candidate.contents().name.clone();
    if let Err(refusal) = is_free(candidate.contents()) {
        return refuse(&refusal);
    }
    if let Err(error) = candidate.check_name() {
        return refuse(&fail(&error));
    }
    let offered = offered(context, &candidate);
    let shown = describe(context, &candidate);
    write!(out, "{shown}").map_err(unwritten)?;
    out.flush().map_err(unwritten)?;
    if candidate.contents().is_empty() {
        return refuse(&Fail::new(
            format!("nothing in {name} is something that Servo loads"),
            "nothing was installed",
        ));
    }

    let approved = match (asked.yes, ask.as_deref_mut()) {
        (true, _) => true,
        (false, Some(ask)) => {
            let question = match candidate.contents().harness {
                Some(_) => "Install it?".to_owned(),
                None => format!("Install {name}?"),
            };
            agrees(ask, &question)?
        }
        (false, None) => {
            return Err(Fail::new(
                "there is no terminal to ask on, so nothing was installed",
                "read the above, and pass --yes to install it",
            ));
        }
    };
    if !approved {
        writeln!(out, "Nothing was installed").map_err(unwritten)?;
        return Ok(0);
    }
    let mut granted = Vec::new();
    if !asked.yes
        && let Some(ask) = ask.as_deref_mut()
    {
        granted = grants(ask, candidate.contents(), offered)?;
    }
    let ask = ask.filter(|_| !asked.yes);
    if wants_packages(candidate.contents(), asked.install_packages, ask)? {
        writeln!(out, "Fetching the npm packages").map_err(unwritten)?;
        if let Err(error) = candidate.install_dependencies(&installer_env(&context.sources.env)) {
            return refuse(&fail(&error));
        }
    }

    let installed = match candidate.install() {
        Ok(installed) => installed,
        Err(error) => return refuse(&fail(&error)),
    };
    writeln!(
        out,
        "Installed {name}. New sessions have it, and a running one after /reload"
    )
    .map_err(unwritten)?;
    for variable in granted {
        if let Err(error) = grant_to_package(&context.sources, &name, &variable) {
            app::fail_from(error).print();
            return Ok(1);
        }
    }
    if installed.dependencies_installed == Some(false) {
        let hint = format!(
            "Its npm packages were not fetched, so its programs may not work. To fetch them, \
             remove it and add it again{}",
            match asked.yes {
                true => " with --install-packages",
                false => "",
            }
        );
        writeln!(out, "{}", style::stdout(hint)).map_err(unwritten)?;
    }
    Ok(0)
}

/// Refuse what has the name of a part of Servo, which everything of it would be taken for. A
/// plugin for Servo itself has an id like those, so two ways to write a name are one there.
fn is_free(contents: &Contents) -> Result<(), Fail> {
    let name = &contents.name;
    let id = contents.harness.as_ref();
    let id = id.and_then(|_| packages::plugin_id(name));
    if !plugins::is_builtin(name) && !id.is_some_and(|id| plugins::is_builtin(&id)) {
        return Ok(());
    }
    Err(Fail::new(
        format!("{name} is the name of a plugin that is part of Servo"),
        "a plugin cannot be installed under that name",
    ))
}

/// Which of `variables` the package with `contents` may have.
fn grants(
    ask: &mut dyn FnMut(&str) -> io::Result<String>,
    contents: &Contents,
    variables: Vec<String>,
) -> Result<Vec<String>, Fail> {
    let mut granted = Vec::new();
    for variable in variables {
        let question = match contents.harness {
            Some(_) => format!("Give it {variable} from your environment?"),
            None => format!(
                "Let {} read the variable {variable} of your environment?",
                contents.name
            ),
        };
        if agrees(ask, &question)? {
            granted.push(variable);
        }
    }
    Ok(granted)
}

/// Whether the npm packages that `contents` needs may be fetched. Only an answer to this
/// question, or `allowed`, says so.
fn wants_packages(contents: &Contents, allowed: bool, ask: Option<Ask<'_>>) -> Result<bool, Fail> {
    let Some(needed) = &contents.dependencies else {
        return Ok(false);
    };
    match ask {
        _ if allowed => Ok(true),
        None => Ok(false),
        Some(ask) => {
            let count = needed.direct.len();
            let these = if count == 1 { "package" } else { "packages" };
            agrees(
                ask,
                &format!(
                    "Fetch the {count} npm {these} listed above, and everything they depend on?"
                ),
            )
        }
    }
}

/// The refusal when the source is a list of plugins and none was named.
fn several(asked: &AddPackage, names: &[String]) -> Fail {
    let shown: Vec<String> = names.iter().map(|name| printable(name)).collect();
    let example = shown.first().map_or("<name>", String::as_str);
    Fail::new(
        format!("{} has several plugins: {}", asked.source, shown.join(", ")),
        format!(
            "name one, as in servo plugin add {} {example}",
            asked.source
        ),
    )
}

/// The variables of the environment that the package asks for and was not given.
fn offered(context: &Context, candidate: &Candidate) -> Vec<String> {
    let contents = candidate.contents();
    let given = context.config.overrides.get(&contents.name);
    let names = contents.variables.keys();
    names
        .filter(|name| !given.is_some_and(|given| given.env.contains_key(*name)))
        .filter(|name| context.sources.env.contains_key(*name))
        .cloned()
        .collect()
}

/// What the program that fetches npm packages gets of the environment.
fn installer_env(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let known = |name: &str| BASE_ENV.contains(&name) || NETWORK_ENV.contains(&name);
    let kept = env.iter().filter(|(name, _)| known(name));
    kept.map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Everything the owner has to know before they say yes.
fn describe(context: &Context, candidate: &Candidate) -> String {
    let contents = candidate.contents();
    let mut text = contents.name.clone();
    if let Some(version) = &contents.version {
        let _ = write!(text, " {}", printable(version));
    }
    text.push('\n');
    if let Some(description) = &contents.description {
        let _ = writeln!(text, "{}", printable(description));
    }
    text.push('\n');
    for (label, value) in origin_lines(candidate.origin(), candidate.date()) {
        let _ = writeln!(text, "{label:<8} {}", printable(&value));
    }
    let harness = harness(contents);
    if let Some(harness) = &harness {
        let heading = "A plugin for Servo itself, which is not in the sandbox:";
        section(&mut text, heading, std::slice::from_ref(&harness.line));
        text.push_str(&runs_as_you());
        section(
            &mut text,
            "What it can do in your sessions:",
            &powers(harness),
        );
        section(&mut text, "What it adds:", &adds(harness, Some(contents)));
    }
    section(
        &mut text,
        "MCP servers, which are not in the sandbox:",
        &servers(contents).concat(),
    );
    section(
        &mut text,
        "Hooks, which are not in the sandbox:",
        &hooks(contents).concat(),
    );
    section(
        &mut text,
        "Programs that commands in a session can call by name:",
        &contents.programs,
    );
    if harness.is_none() {
        names(
            &mut text,
            "Skills",
            contents.skills.iter().map(|it| &it.name),
            "",
        );
        names(
            &mut text,
            "Agents",
            contents.agents.iter().map(|it| &it.name),
            "",
        );
        names(
            &mut text,
            "Commands",
            contents.commands.iter().map(|it| &it.name),
            "/",
        );
    }
    if let Some(needed) = &contents.dependencies {
        let heading = format!(
            "npm packages it needs, at the versions in {}. Fetching them is a question of its \
             own:",
            needed.lockfile
        );
        section(&mut text, &heading, &needed.direct);
    }
    section(
        &mut text,
        match harness {
            Some(_) => "Variables that it names:",
            None => "Variables that its servers name:",
        },
        &variables(context, contents),
    );
    section(&mut text, "Not loaded:", &left_out(candidate));
    text.push('\n');
    text
}

/// The plugin for Servo itself in a package, as every surface shows it.
fn harness(contents: &Contents) -> Option<PackageHarness> {
    let harness = contents.harness.as_ref()?;
    let adds = harness.adds.clone().unwrap_or_default();
    Some(PackageHarness::new(line(harness), adds, &harness.uses))
}

/// The command line that starts `harness`.
pub(crate) fn line(harness: &Harness) -> String {
    let line = harness.line();
    let line: Vec<String> = line.iter().map(|part| word(part)).collect();
    line.join(" ")
}

/// What there is to know of a program that no sandbox holds.
fn runs_as_you() -> String {
    let ink = style::stdout_ink();
    let lines = [
        "It runs as you beside each session, with your files and your network. Servo can't",
        "hold it back, so add it only if you trust who made it",
    ];
    let warn = |line| format!("  {}\n", ink.paint(Role::Warn, line));
    lines.into_iter().map(warn).collect()
}

pub(crate) fn powers(harness: &PackageHarness) -> Vec<String> {
    let powers = harness.can.iter();
    powers.map(|it| it.as_str().to_owned()).collect()
}

/// What `harness` and the rest of its package add, a line for each kind.
pub(crate) fn adds(harness: &PackageHarness, rest: Option<&Contents>) -> Vec<String> {
    let typed = rest.into_iter().flat_map(|it| &it.commands);
    let typed = typed.map(|it| &it.name);
    let skills = rest.into_iter().flat_map(|it| &it.skills);
    let agents = rest.into_iter().flat_map(|it| &it.agents);
    let typed = harness.commands.iter().chain(typed);
    let kinds: [(&str, Vec<String>); 7] = [
        ("For the model", harness.tools.clone()),
        ("Slash commands", typed.map(|it| format!("/{it}")).collect()),
        ("Canvases", harness.canvases.clone()),
        ("Providers of models", harness.providers.clone()),
        ("Sandboxes", harness.sandboxes.clone()),
        ("Skills", skills.map(|it| it.name.clone()).collect()),
        ("Agents", agents.map(|it| it.name.clone()).collect()),
    ];
    let kinds = kinds.into_iter().filter(|(_, names)| !names.is_empty());
    let mut lines: Vec<String> = kinds
        .map(|(kind, names)| format!("{kind}: {}", names.join(", ")))
        .collect();
    if let Some(prompt) = &harness.prompt {
        lines.push("A text that the model reads in every session:".to_owned());
        lines.extend(prompt.trim().lines().map(|line| format!("  {line}")));
    }
    lines
}

/// What is in a package and Servo does not load, each with the reason.
fn left_out(candidate: &Candidate) -> Vec<String> {
    let findings = candidate.findings();
    let mut left_out = skipped(candidate.contents());
    left_out.extend(
        (findings.submodules.iter())
            .map(|path| format!("{path}: it is another repository, which is not fetched")),
    );
    left_out.extend(
        (findings.lfs_files.iter())
            .map(|path| format!("{path}: its content is in Git LFS, which is not fetched")),
    );
    left_out
}

fn skipped(contents: &Contents) -> Vec<String> {
    let skipped = contents.skipped.iter();
    skipped
        .map(|skipped| format!("{}: {}", skipped.what, skipped.why))
        .collect()
}

fn origin_lines(origin: &Origin, date: Option<jiff::Timestamp>) -> Vec<(&'static str, String)> {
    let (address, at, commit, listed) = match origin {
        Origin::Folder(folder) => {
            let folder = folder.display().to_string();
            return vec![("From", style::paths(&folder).into_owned())];
        }
        Origin::Repository {
            address,
            at,
            commit,
            listed,
        } => (address, at, commit, listed),
    };
    let at = match at {
        At::Default(name) | At::Branch(name) => format!(", branch {name}"),
        At::Tag(name) => format!(", tag {name}"),
        At::Commit => String::new(),
    };
    let mut lines = vec![("From", format!("{address}{at}"))];
    let elsewhere = listed.as_ref().and_then(|listed| listed.elsewhere.as_ref());
    if let Some(elsewhere) = elsewhere {
        lines.push(("In", elsewhere.address.clone()));
    }
    if let Some(folder) = listed.as_ref().map(|listed| &listed.folder)
        && !folder.is_empty()
    {
        lines.push(("Folder", folder.clone()));
    }
    let commit = elsewhere.map_or(commit, |elsewhere| &elsewhere.commit);
    // Whoever made the commit chose its date.
    let date = date.map_or_else(String::new, |date| format!(", dated {}", day(date)));
    lines.push(("Commit", format!("{commit}{date}")));
    lines
}

/// Where a package is, whichever commit of that it is.
fn place_lines(origin: &Origin) -> Vec<(&'static str, String)> {
    let lines = origin_lines(origin, None).into_iter();
    lines.filter(|(label, _)| *label != "Commit").collect()
}

/// What each server runs or connects to: a line, and those that belong to it.
fn servers(contents: &Contents) -> Vec<Vec<String>> {
    let servers = contents.servers.iter().map(|server| {
        let (line, notes) = server_line(&server.transport);
        let does = match server.transport {
            Transport::Stdio(_) => "runs",
            Transport::Http(_) => "connects to",
        };
        belonging(format!("{} {does} {line}", server.command), notes)
    });
    servers.collect()
}

fn belonging(line: String, notes: Vec<String>) -> Vec<String> {
    let notes = notes.into_iter().map(|note| format!("  {note}"));
    std::iter::once(line).chain(notes).collect()
}

/// The command line or the address of a server, and what there is to know beside it.
fn server_line(transport: &Transport) -> (String, Vec<String>) {
    match transport {
        Transport::Stdio(stdio) => {
            let words = [&stdio.command].into_iter().chain(&stdio.args);
            let line: Vec<String> = words.map(|part| word(part)).collect();
            let mut notes = Vec::new();
            if let Some(cwd) = &stdio.cwd {
                notes.push(format!("in {}", word(cwd)));
            }
            for (name, value) in &stdio.env {
                notes.push(format!("with {name}={}", word(value)));
            }
            if packages::fetches_newest(stdio) {
                notes.push(
                    "This gets its code from the network when it starts, and no version is \
                     fixed, so what runs can change"
                        .to_owned(),
                );
            }
            (line.join(" "), notes)
        }
        Transport::Http(http) => {
            let headers = http.headers.iter();
            let notes = headers.map(|(name, value)| format!("with the header {name}: {value}"));
            (http.url.clone(), notes.collect())
        }
    }
}

/// What each hook runs, as [`servers`] has it.
fn hooks(contents: &Contents) -> Vec<Vec<String>> {
    let hooks = contents.hooks.iter().map(|hook| {
        let (line, notes) = hook_line(hook);
        belonging(format!("{} runs {line}", hook.event.as_str()), notes)
    });
    hooks.collect()
}

/// As [`server_line`] for a hook.
fn hook_line(hook: &Hook) -> (String, Vec<String>) {
    let line = match &hook.program {
        PackageProgram::Shell(line) => line.clone(),
        PackageProgram::Direct { program, args } => {
            let words = [program].into_iter().chain(args);
            let words: Vec<String> = words.map(|part| word(part)).collect();
            words.join(" ")
        }
    };
    let mut notes = Vec::new();
    if let Some(folder) = hook.folder.as_deref().filter(|folder| !folder.is_empty()) {
        notes.push(format!("in {}", word(folder)));
    }
    for (name, value) in &hook.env {
        notes.push(format!("with {name}={}", word(value)));
    }
    if let Some(only) = &hook.only {
        notes.push(format!("only for the command {only}"));
    }
    if !hook.starts.is_empty() {
        notes.push(format!("only at {}", hook.starts.join(", ")));
    }
    if hook.in_background {
        notes.push("in the background, so it cannot refuse anything".to_owned());
    }
    (line, notes)
}

/// `part` of a command line, quoted when it would not read as one word.
fn word(part: &str) -> String {
    let plain = |ch: char| ch.is_alphanumeric() || "-_./:@=,+%~${}".contains(ch);
    match !part.is_empty() && part.chars().all(plain) {
        true => part.to_owned(),
        false => serde_json::Value::from(part).to_string(),
    }
}

/// What becomes of each variable that the servers name.
fn variables(context: &Context, contents: &Contents) -> Vec<String> {
    let given = context.config.overrides.get(&contents.name);
    let settings = format!("{}.overrides.{}.env", packages_key(), contents.name);
    let lines = contents.variables.iter().map(|(name, has_default)| {
        let state = match given.and_then(|given| given.env.get(name)) {
            Some(Grant::Value(_)) => "your settings give it a value".to_owned(),
            Some(Grant::Secret(secret)) => format!("your settings give it the secret {secret}"),
            Some(Grant::Env(from)) => format!("your settings give it {from} of your environment"),
            None if context.sources.env.contains_key(name) => {
                "your environment has it, and it is not given without a question".to_owned()
            }
            None if *has_default => "it is not set, and there is a default".to_owned(),
            None => format!("it is not set; give it a value with {settings}.{name}"),
        };
        format!("{name}: {state}")
    });
    lines.collect()
}

pub(crate) fn section(text: &mut String, heading: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let _ = write!(text, "\n{heading}\n");
    for line in lines {
        let _ = writeln!(text, "  {}", printable(line));
    }
}

fn names<'a>(
    text: &mut String,
    kind: &str,
    names: impl ExactSizeIterator<Item = &'a String>,
    before: &str,
) {
    let count = names.len();
    if count == 0 {
        return;
    }
    let mut shown: Vec<String> = names
        .take(MANY)
        .map(|name| format!("{before}{name}"))
        .collect();
    if count > MANY {
        shown.push(format!("and {} more", count - MANY));
    }
    section(text, &format!("{kind} ({count}):"), &[shown.join(", ")]);
}

/// `servo plugin rm <name>`.
pub(crate) fn rm(name: &str, yes: bool) -> Result<u8, Fail> {
    let context = Context::load()?;
    asking(|ask| rm_in(&context, name, yes, ask, &mut crate::out::Out::stdout()))
}

fn rm_in(
    context: &Context,
    name: &str,
    yes: bool,
    ask: Option<Ask<'_>>,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    if plugins::is_builtin(name) {
        return Err(Fail::new(
            format!("{name} is part of Servo and cannot be removed"),
            format!("turn it off with servo plugin disable {name}"),
        ));
    }
    let installed = packages::installed(&context.home).map_err(|error| fail(&error))?;
    if !installed.iter().any(|installed| installed.name == name) {
        return Err(Fail::new(
            format!("no Agent Plugin called {} is installed", printable(name)),
            "list them with servo plugin ls",
        ));
    }
    let data = packages::data_folder(&context.home, name);
    let with_data = match (&data, yes, ask) {
        (None, ..) | (_, true, _) => true,
        (Some(folder), false, Some(ask)) => {
            let folder = folder.display();
            let question =
                format!("Also delete what its programs saved, such as logins, in {folder}?");
            agrees(ask, &question)?
        }
        (Some(folder), false, None) => {
            return Err(Fail::new(
                format!(
                    "{name} has saved files in {}, and there is no terminal to ask on",
                    folder.display()
                ),
                "pass --yes to delete them too; nothing was removed",
            ));
        }
    };
    if let Err(error) = forget_and_remove(context, name, with_data)? {
        return refuse(&fail(&error));
    }
    let kept = match (&data, with_data) {
        (Some(folder), false) => {
            let folder = folder.display().to_string();
            format!(". What its programs saved is in {}", style::paths(&folder))
        }
        _ => String::new(),
    };
    writeln!(
        out,
        "Removed {name}. New sessions do not have it, and a running one after /reload{kept}"
    )
    .map_err(unwritten)?;
    Ok(0)
}

/// Forget the settings of the package `name` and remove it, giving the error of the removal.
///
/// The settings go first: a package that is left without them has less than it had, while
/// another of its name would have what the owner gave this one. Being turned off is the one
/// setting that gives it less, so one that could not be removed stays off.
pub(super) fn forget_and_remove(
    context: &Context,
    name: &str,
    saved: bool,
) -> Result<Result<(), PackageError>, Fail> {
    let off = context.config.is_disabled(name);
    forget_package(&context.sources, name).map_err(app::fail_from)?;
    let removed = packages::remove(&context.home, name, saved).map(drop);
    if removed.is_err() && off {
        set_package_disabled(&context.sources, name, true).map_err(app::fail_from)?;
    }
    Ok(removed)
}

/// Turn the package `name` on or off, or `None` when none is installed under that name.
pub(crate) fn set(name: &str, enabled: bool, json: bool) -> Result<Option<u8>, Fail> {
    if plugins::is_builtin(name) {
        return Ok(None);
    }
    let context = Context::load()?;
    set_in(
        &context,
        name,
        enabled,
        json,
        &mut crate::out::Out::stdout(),
    )
}

fn set_in(
    context: &Context,
    name: &str,
    enabled: bool,
    json: bool,
    out: &mut dyn Write,
) -> Result<Option<u8>, Fail> {
    let installed = packages::installed(&context.home).map_err(|error| fail(&error))?;
    if !installed.iter().any(|installed| installed.name == name) {
        return Ok(None);
    }
    let changed = context.config.is_disabled(name) == enabled;
    let edit = set_package_disabled(&context.sources, name, !enabled).map_err(app::fail_from)?;
    let state = if enabled { "enabled" } else { "disabled" };
    if json {
        let row = serde_json::json!({
            "kind": "package",
            "id": name,
            "enabled": enabled,
            "changed": changed,
            "config_path": edit.path.display().to_string(),
            "apply": "after /reload",
        });
        writeln!(out, "{}", sorted(row)).map_err(unwritten)?;
        return Ok(Some(0));
    }
    let said = match changed {
        true => format!("{state} {name}"),
        false => format!("{name} is already {state}"),
    };
    writeln!(
        out,
        "{said} in {}; takes effect after /reload",
        style::paths(&edit.path.display().to_string())
    )
    .map_err(unwritten)?;
    Ok(Some(0))
}

/// The names of the installed packages, each with where it came from.
pub(crate) fn installed(sources: &Sources) -> Vec<(String, String)> {
    let installed = home_of(sources).and_then(|home| packages::installed(&home).ok());
    let installed = installed.unwrap_or_default().into_iter();
    installed
        .map(|installed| {
            let source = source_of(&installed.origin);
            (installed.name, source)
        })
        .collect()
}

/// The rows of `servo plugin ls` for packages, as JSON objects or a table, or nothing when
/// none is installed.
pub(crate) fn listing(sources: &Sources, json: bool) -> Result<Vec<String>, Fail> {
    let Some(home) = home_of(sources) else {
        return Ok(Vec::new());
    };
    let config = load_packages_config(sources).map_err(app::fail_from)?;
    let rows = packages::states(&home, &config).map_err(|error| fail(&error))?;
    if json {
        return Ok(rows.iter().map(row_json).collect());
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let columns = vec![
        table::column("AGENT PLUGIN", Gives::Nothing),
        table::column("VERSION", Gives::Nothing),
        table::column("STATE", Gives::Wraps),
        table::column("CHECKED", Gives::Nothing).extra(),
        table::column("SOURCE", Gives::Start),
    ];
    let body = rows.iter().map(|row| {
        vec![
            row.installed.name.clone(),
            version_of(row),
            state_of(row),
            checked_of(row),
            style::paths(&source_of(&row.installed.origin)).into_owned(),
        ]
    });
    Ok(vec![table::render(columns, body.collect())])
}

fn version_of(row: &Status) -> String {
    let written = row.installed.version.clone();
    let commit = || {
        let commit = row.installed.commit()?;
        Some(commit.chars().take(12).collect())
    };
    written.or_else(commit).unwrap_or_else(|| "-".to_owned())
}

/// The day of the last look for another version.
fn checked_of(row: &Status) -> String {
    let checked = row.installed.checked_at.as_deref();
    let checked = checked.and_then(|at| at.parse::<jiff::Timestamp>().ok());
    checked.map_or_else(|| "-".to_owned(), day)
}

/// The day of `at`.
fn day(at: jiff::Timestamp) -> String {
    at.strftime("%Y-%m-%d").to_string()
}

/// Whether it loads, and what it lacks.
fn state_of(row: &Status) -> String {
    let state = match row.state {
        State::On => "on".to_owned(),
        State::Off => return "off".to_owned(),
        State::Changed => {
            return format!(
                "off, its files changed; servo plugin update {} gets the approved ones",
                row.installed.name
            );
        }
        State::PartlyApproved(1) => "on, but for 1 part you have not approved".to_owned(),
        State::PartlyApproved(count) => {
            format!("on, but for {count} parts you have not approved")
        }
    };
    let mut state = vec![state];
    if row.installed.waits() {
        state.push("an update waits for your yes".to_owned());
    }
    if row.installed.dependencies_installed == Some(false) {
        state.push("its npm packages are missing".to_owned());
    }
    if !row.missing.is_empty() {
        let names: Vec<&str> = row.missing.iter().map(String::as_str).collect();
        state.push(format!("it needs {}", names.join(", ")));
    }
    state.join("; ")
}

fn source_of(origin: &Origin) -> String {
    match origin {
        Origin::Folder(folder) => folder.display().to_string(),
        Origin::Repository {
            address,
            at,
            commit,
            listed,
        } => {
            let at = match at {
                At::Default(_) => String::new(),
                At::Branch(name) | At::Tag(name) => format!("@{name}"),
                At::Commit => format!("@{}", commit.chars().take(12).collect::<String>()),
            };
            let listed = listed.as_ref();
            let listed = listed.map_or_else(String::new, |listed| format!(" {}", listed.name));
            format!("{address}{at}{listed}")
        }
    }
}

fn row_json(row: &Status) -> String {
    let installed = &row.installed;
    let state = match row.state {
        State::On => "on",
        State::Off => "off",
        State::Changed => "changed",
        State::PartlyApproved(_) => "partly_approved",
    };
    printable_json(
        sorted(serde_json::json!({
            "kind": "package",
            "id": installed.name,
            "version": installed.version,
            "format": installed.format,
            "enabled": matches!(row.state, State::On | State::PartlyApproved(_)),
            "state": state,
            "source": source_of(&installed.origin),
            "commit": installed.commit(),
            "installed_at": installed.installed_at,
            "updated_at": installed.updated_at,
            "checked_at": installed.checked_at,
            "update_waits": installed.waits(),
            "npm_packages_installed": installed.dependencies_installed,
            "missing_variables": row.missing,
        }))
        .to_string(),
    )
}

pub(crate) mod admin;
pub(crate) mod update;

#[cfg(test)]
mod tests;
