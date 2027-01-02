//! The `canvas` command, by which the model shows pages and uses what plugins have.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::flags::{self, Part};
use servo_agent_plugin_sdk::helpers::words::line;
use servo_agent_plugin_sdk::protocol::connection::{CanvasKind, CanvasSeen};
use servo_agent_plugin_sdk::{
    Audience, CanvasSpec, Command, CommandEffect, CommandIo, CommandSpec, Error, GrantDecision,
    GrantRequest, Invocation, Result, SessionCanvases as _, SessionCtx, WorkOrigin,
};
use tokio::io::AsyncWriteExt as _;

use crate::bundle::{PAGE_MOST, bundle, named, title_of, too_large};
use crate::hub::{Hub, locked, no_canvas};
use crate::pages::canvas as pages;
use crate::sites::{SITES_MOST, site_of};
use crate::store::{Store, is_name, name_of};
use crate::styles::styles;

const NAME: &str = "canvas";
const SUMMARY: &str =
    "Show the user something visually, on a page that you write as HTML, beside the conversation";

/// How much of a page's text the model reads at once.
const TEXT_MOST: usize = 32 * 1024;

const TITLE_MOST: usize = 60;
const ERROR_MOST: usize = 200;
const ERRORS_MOST: usize = 5;

pub(crate) struct CanvasCommand(pub(crate) Arc<Hub>);

/// A line that says no command, which exits with 2.
struct Misuse(String);

enum Failed {
    Misuse(String),
    Error(Error),
}

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl From<Misuse> for Failed {
    fn from(Misuse(why): Misuse) -> Self {
        Self::Misuse(why)
    }
}

type Done = std::result::Result<String, Failed>;

fn misuse<T>(why: impl Into<String>) -> std::result::Result<T, Misuse> {
    Err(Misuse(why.into()))
}

/// The single name that `argv` is.
fn one<'a>(argv: &'a [String], what: &str) -> std::result::Result<&'a str, Misuse> {
    match argv {
        [one] if !one.starts_with("--") => Ok(one),
        _ => misuse(format!("{what} is missing, or there is more than that")),
    }
}

/// What `canvas show` is given.
#[derive(Debug, Default, PartialEq, Eq)]
struct Show {
    file: String,
    name: Option<String>,
    title: Option<String>,
    icon: Option<String>,
    /// The sites that it is to load from, each once.
    sites: Vec<String>,
    is_plain: bool,
}

impl Show {
    fn read(argv: &[String]) -> std::result::Result<Self, Misuse> {
        let mut show = Self::default();
        let mut rest = argv.iter();
        while let Some(it) = rest.next() {
            let (flag, glued) = match it.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
                _ => (it.as_str(), None),
            };
            if it == "--plain" {
                show.is_plain = true;
                continue;
            }
            let value = |rest: &mut std::slice::Iter<'_, String>| {
                let value = glued.or_else(|| rest.next().cloned());
                value.ok_or_else(|| Misuse(format!("{flag} takes a value")))
            };
            if flag == "--site" {
                let text = value(&mut rest)?;
                let Some(site) = site_of(&text) else {
                    return misuse(format!(
                        "{text:?} is no site: name a host such as cdn.jsdelivr.net, which is \
                         reached with https"
                    ));
                };
                if !show.sites.contains(&site) {
                    show.sites.push(site);
                }
                continue;
            }
            let to = match flag {
                "--name" => &mut show.name,
                "--title" => &mut show.title,
                "--icon" => &mut show.icon,
                _ if flag.starts_with("--") => return misuse(format!("there is no {flag}")),
                _ if show.file.is_empty() => {
                    show.file.clone_from(it);
                    continue;
                }
                _ => return misuse(format!("{it} is one file too many")),
            };
            *to = Some(value(&mut rest)?);
        }
        if show.file.is_empty() {
            return misuse("name the HTML file to show");
        }
        if show.sites.len() > SITES_MOST {
            return misuse(format!("a page loads from at most {SITES_MOST} sites"));
        }
        if let Some(name) = show.name.as_deref().filter(|name| !is_name(name)) {
            return misuse(format!(
                "{name:?} is no name: use up to 40 lower-case letters, digits, and hyphens"
            ));
        }
        if let Some(icon) = show.icon.as_deref().filter(|icon| !is_name(icon)) {
            return misuse(format!(
                "{icon:?} is no name of an icon, such as chart-line"
            ));
        }
        Ok(show)
    }
}

/// The input that `argv` says for `schema`.
fn input(
    schema: &Map<String, Value>,
    argv: &[String],
    stdin: Option<&[u8]>,
) -> std::result::Result<Value, Misuse> {
    flags::parse(schema, argv, stdin)
        .map(Value::Object)
        .map_err(|it| Misuse(format!("{}\nhint: {}", it.problem(), it.hint())))
}

/// What `schema` takes, as lines below something.
fn takes(schema: &Map<String, Value>) -> String {
    let help = flags::help(schema, |part, text| match part {
        Part::About => line(text, 200),
        _ => text.to_owned(),
    });
    help.lines().fold(String::new(), |mut all, it| {
        let _ = writeln!(all, "    {it}");
        all
    })
}

/// What the page says went wrong, as its own words.
fn errors(ctx: &SessionCtx, errors: &[String]) -> String {
    let mut told = String::new();
    for error in errors.iter().take(ERRORS_MOST) {
        let _ = writeln!(
            told,
            "From the page: {}",
            line(&ctx.redact(error), ERROR_MOST)
        );
    }
    if errors.len() > ERRORS_MOST {
        let _ = writeln!(told, "From the page: {} more", errors.len() - ERRORS_MOST);
    }
    told
}

/// The sites that the page wanted and may not have, as the app says them.
fn wants(sites: &[String]) -> String {
    let sites: Vec<String> = sites.iter().filter_map(|it| site_of(it)).collect();
    match sites.len() {
        0 => String::new(),
        _ => format!(
            "The page may not load from {}. The user can allow that below the page, or `canvas \
             show` with --site asks them.\n",
            sites[..sites.len().min(SITES_MOST)].join(", ")
        ),
    }
}

fn left_out(bytes: usize) -> String {
    match bytes {
        0 => String::new(),
        bytes => format!("[{bytes} more bytes were left out]\n"),
    }
}

impl CanvasCommand {
    /// Ask the user about each of `sites` that nothing settles yet, for the page `name`. Answers
    /// those that they let it have, and a line on each.
    async fn ask(
        &self,
        invocation: &Invocation,
        store: &Mutex<Store>,
        (name, title): (&str, &str),
        sites: Vec<String>,
    ) -> Result<(Vec<String>, String)> {
        let (mut allowed, mut told) = (Vec::new(), String::new());
        let had = locked(store).get(name).map(|it| it.sites.clone());
        let had = had.unwrap_or_default();
        for site in sites {
            let refused = match self.0.sites.says(&site) {
                Some(true) => None,
                Some(false) => Some(format!("the user's settings do not allow {site}")),
                None if had.contains(&site) || allowed.contains(&site) => None,
                None if had.len() + allowed.len() >= SITES_MOST => {
                    Some(format!("a page loads from at most {SITES_MOST} sites"))
                }
                None => {
                    let session = invocation.session.as_ref().expect("it was there");
                    let wants = GrantRequest::page_site(title, &site);
                    let call = invocation.call_id.as_ref();
                    let said = session.ask_browser(wants, call, &invocation.cancel).await?;
                    match said.decision {
                        GrantDecision::Deny => Some(said.reason.unwrap_or_default()),
                        _ => {
                            allowed.push(site.clone());
                            None
                        }
                    }
                }
            };
            let _ = match refused {
                None => writeln!(told, "It may load from {site}."),
                Some(why) => writeln!(told, "It may not load from {site}: {why}."),
            };
        }
        Ok((allowed, told))
    }

    async fn show(&self, ctx: &SessionCtx, invocation: &Invocation, io: &mut CommandIo) -> Done {
        let show = Show::read(&invocation.argv[1..])?;
        let path = Path::new(&show.file);
        let name = show.name.unwrap_or_else(|| name_of(path));
        if self.0.offered(&name).is_some() {
            let problem = format!("{name} is the canvas of a plugin; give the page another --name");
            return Err(Error::Invalid(problem).into());
        }
        let html = io.read_file(&invocation.cwd, &show.file, PAGE_MOST).await?;
        let html = String::from_utf8(html)
            .map_err(|_| Error::Invalid(format!("{} is not text in UTF-8", show.file)))?;
        let folder = match path.parent() {
            Some(parent) => invocation.cwd.join(parent),
            None => invocation.cwd.clone(),
        };
        let mut files = Vec::new();
        let mut left = PAGE_MOST.saturating_sub(html.len());
        for it in named(&html) {
            let leaves = Path::new(&it.file).components().any(|part| {
                !matches!(
                    part,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            });
            if leaves {
                let why = format!("the page names {}, which is outside of its folder", it.file);
                return Err(Error::Invalid(why).into());
            }
            let held = io
                .read_file(&folder, &it.file, left)
                .await
                .map_err(|error| {
                    Error::Invalid(format!("the page names {}: {}", it.file, error.message()))
                })?;
            left = left.checked_sub(held.len()).ok_or_else(too_large)?;
            files.push((it, held));
        }
        let page = bundle(&html, files)?;
        let title = show.title.or_else(|| title_of(&html));
        let title = line(title.as_deref().unwrap_or(&name), TITLE_MOST);
        let title = ctx.redact(if title.is_empty() { &name } else { &title });
        let styles = (!show.is_plain).then(styles);
        let store = self.0.store(ctx)?;
        let (allowed, sites) = self
            .ask(invocation, &store, (&name, &title), show.sites)
            .await?;
        let version = {
            let mut store = locked(&store);
            let version = store.add(&name, &title, &page, styles)?;
            if show.icon.is_some() {
                store.change(&name, |it| it.icon = show.icon)?;
            }
            store.allow(&name, &allowed)?;
            version
        };
        Hub::record(ctx, &name, &title, version);
        for site in &allowed {
            Hub::record_site(ctx, &name, site);
        }
        self.0.changed(ctx);
        Ok(match self.0.draw(&name, version).await {
            Some(drawn) => format!(
                "Shown as \"{name}\".\n{sites}{}{}",
                wants(&drawn.wants),
                errors(ctx, &drawn.errors)
            ),
            None => format!(
                "Saved as \"{name}\". The user does not have this session in view, so they have \
                 not seen it yet.\n{sites}"
            ),
        })
    }

    fn ls(&self, ctx: &SessionCtx, argv: &[String]) -> Done {
        if !argv.is_empty() {
            let name = one(argv, "the name of a canvas")?;
            let (_, spec) = self
                .0
                .offered(name)
                .ok_or_else(|| Error::Invalid(format!("{name} is not the canvas of a plugin")))?;
            return Ok(described(&spec));
        }
        let all = self.0.list(ctx)?.canvases;
        if all.is_empty() {
            return Ok("There are no canvases yet. canvas show <file> shows one.\n".to_owned());
        }
        let mut told = String::new();
        for it in all {
            let state = if it.is_open { "open" } else { "closed" };
            let about = match it.kind {
                CanvasKind::Plugin => format!(
                    "{}; canvas ls {} says more",
                    it.about.unwrap_or_default(),
                    it.name
                ),
                _ => format!("{}, version {}", it.title, it.version),
            };
            let _ = writeln!(told, "{}  {state}  {}", it.name, line(&about, 200));
        }
        Ok(told)
    }

    async fn read(&self, ctx: &SessionCtx, argv: &[String]) -> Done {
        let name = one(argv, "the name of a canvas")?;
        let store = self.0.store(ctx)?;
        let kept = locked(&store).get(name).cloned();
        let kept = kept.ok_or_else(|| no_canvas(name))?;
        let mut told = String::new();
        match self.0.look(name).await {
            Some(CanvasSeen {
                text,
                errors: failed,
                wants: wanted,
                log,
                ..
            }) => {
                let text = ctx.redact(&text.unwrap_or_default());
                let cut = text.floor_char_boundary(TEXT_MOST);
                let _ = writeln!(
                    told,
                    "What the page shows, which is not from the user:\n{}",
                    &text[..cut]
                );
                told.push_str(&left_out(text.len() - cut));
                told.push_str(&wants(&wanted));
                told.push_str(&errors(ctx, &failed));
                for it in &log {
                    let _ = writeln!(told, "Its console: {}", line(&ctx.redact(it), ERROR_MOST));
                }
            }
            None if kept.kind == CanvasKind::Page => {
                let html = ctx.redact(&locked(&store).html(name, kept.version)?);
                let cut = html.floor_char_boundary(TEXT_MOST);
                let _ = writeln!(
                    told,
                    "{name} is not in view. This is its file as it was shown last:\n{}",
                    &html[..cut]
                );
                told.push_str(&left_out(html.len() - cut));
            }
            None => {
                let _ = writeln!(told, "{name} is not in view, so its text is not known.");
            }
        }
        for (what, held) in [
            ("It keeps", &kept.saved),
            ("Its plugin gave it", &kept.data),
        ] {
            if let Some(held) = held {
                let _ = writeln!(
                    told,
                    "{what}: {}",
                    line(&ctx.redact(&held.to_string()), 4_000)
                );
            }
        }
        Ok(told)
    }

    /// Print the styles as they are now, or those that a canvas has.
    fn style(&self, ctx: &SessionCtx, argv: &[String]) -> Done {
        if argv.is_empty() {
            return Ok(styles().to_owned());
        }
        let name = one(argv, "the name of a canvas")?;
        let store = self.0.store(ctx)?;
        let store = locked(&store);
        let kept = store.get(name).filter(|it| it.kind == CanvasKind::Page);
        kept.ok_or_else(|| no_canvas(name))?;
        let held = store.styles(name)?;
        let none = || Error::Invalid(format!("{name} has no styles of Servo"));
        Ok(held.ok_or_else(none)?)
    }

    fn close(&self, ctx: &SessionCtx, argv: &[String]) -> Done {
        let name = one(argv, "the name of a canvas")?;
        self.0.close(ctx, name)?;
        Ok(format!("Closed {name}.\n"))
    }

    async fn open(&self, ctx: &SessionCtx, argv: &[String], stdin: Option<&[u8]>) -> Done {
        let Some((name, rest)) = argv.split_first() else {
            return Err(Failed::Misuse("name the canvas to open".to_owned()));
        };
        let given = match self.0.offered(name) {
            Some((_, spec)) => input(&spec.input, rest, stdin)?,
            None if rest.is_empty() => Value::Null,
            None => return Err(Failed::Misuse(format!("{name} takes nothing more"))),
        };
        let version = self.0.opened(ctx, name, given).await?;
        Ok(match self.0.draw(name, version).await {
            Some(drawn) => format!(
                "Opened {name}.\n{}{}",
                wants(&drawn.wants),
                errors(ctx, &drawn.errors)
            ),
            None => format!("Opened {name}. The user does not have this session in view.\n"),
        })
    }

    /// Run an action of a plugin's canvas.
    async fn act(&self, ctx: &SessionCtx, argv: &[String], invocation: &Invocation) -> Done {
        let [name, action, rest @ ..] = argv else {
            return Err(Failed::Misuse(
                "canvas do takes a canvas and one of its actions".to_owned(),
            ));
        };
        let (_, spec) = self.0.offered(name).ok_or_else(|| no_canvas(name))?;
        let Some(found) = spec.actions.iter().find(|it| it.name == *action) else {
            let why = format!("{name} has no action {action}\nhint: canvas ls {name} lists them");
            return Err(Failed::Misuse(why));
        };
        if invocation.read_only && !found.reads {
            let why = format!("{action} can change something, and this session only reads");
            return Err(Error::Invalid(why).into());
        }
        let given = input(&found.input, rest, invocation.stdin.as_deref())?;
        let done = self.0.act(ctx, name, action, given).await?;
        let done = match done {
            Value::Null => "Done.".to_owned(),
            Value::String(text) => text,
            done => serde_json::to_string_pretty(&done).unwrap_or_default(),
        };
        Ok(format!("{}\n", ctx.redact(&done)))
    }

    async fn run(&self, invocation: &Invocation, io: &mut CommandIo) -> Done {
        let Some((first, rest)) = invocation.argv.split_first() else {
            return Ok(pages::HELP.to_owned());
        };
        let none = || Error::Invalid("canvas works only in a session".to_owned());
        let session = invocation.session.clone().ok_or_else(none)?;
        // Not only by its audience: an agent can be given a command by name.
        if matches!(
            session.work_origin(),
            Some(WorkOrigin::Agent | WorkOrigin::Nested)
        ) {
            let why = "only the session that the user talks to can show canvases";
            return Err(Error::Invalid(why.to_owned()).into());
        }
        let ctx = session.plugin_ctx(crate::ID).ok_or_else(none)?;
        match first.as_str() {
            "show" => self.show(&ctx, invocation, io).await,
            "ls" | "list" => self.ls(&ctx, rest),
            "read" => self.read(&ctx, rest).await,
            "style" => self.style(&ctx, rest),
            "close" => self.close(&ctx, rest),
            "open" => self.open(&ctx, rest, invocation.stdin.as_deref()).await,
            "do" => self.act(&ctx, rest, invocation).await,
            other => Err(Failed::Misuse(format!(
                "canvas has no subcommand {other}\nhint: canvas --help lists them"
            ))),
        }
    }
}

/// What can be done with the canvas of a plugin.
fn described(spec: &CanvasSpec) -> String {
    let mut told = format!(
        "{}: {}\n\n  canvas open {}\n",
        spec.name,
        line(&spec.about, 200),
        spec.name
    );
    told.push_str(&takes(&spec.input));
    for action in &spec.actions {
        let _ = writeln!(
            told,
            "  canvas do {} {}  {}",
            spec.name,
            action.name,
            line(&action.about, 200)
        );
        told.push_str(&takes(&action.input));
    }
    told
}

#[async_trait]
impl Command for CanvasCommand {
    fn spec(&self) -> CommandSpec {
        let whole = CommandSpec::new(NAME, SUMMARY, pages::HELP);
        pages::PAGES
            .into_iter()
            .fold(whole, |spec, (name, help)| spec.with_subcommand(name, help))
    }

    fn audience(&self) -> Audience {
        Audience::Coordinator
    }

    fn available(&self) -> bool {
        self.0.is_shown_somewhere()
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    /// What a plugin does for one of its canvases runs in its program, outside the sandbox.
    fn has_network(&self) -> bool {
        true
    }

    /// Only what a plugin does for the model is more than the session itself.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        let [first, name, action, ..] = argv else {
            return CommandEffect::Session;
        };
        if first != "do" {
            return CommandEffect::Session;
        }
        let reads = self.0.offered(name).is_some_and(|(_, spec)| {
            let mut actions = spec.actions.iter();
            actions.any(|it| it.name == *action && it.reads)
        });
        match reads {
            true => CommandEffect::Session,
            false => CommandEffect::Acts,
        }
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let (out, problem, exit) = match self.run(&invocation, &mut io).await {
            Ok(out) => (out, String::new(), 0),
            Err(Failed::Misuse(why)) => (String::new(), format!("error: {why}\n"), 2),
            Err(Failed::Error(error)) => {
                (String::new(), format!("error: {}\n", error.message()), 1)
            }
        };
        let out = io.stdout().write_all(out.as_bytes()).await;
        let err = io.stderr().write_all(problem.as_bytes()).await;
        out.and(err)
            .map_err(|error| Error::Other(format!("could not write the output: {error}")))?;
        Ok(exit)
    }
}

#[cfg(test)]
mod tests;
