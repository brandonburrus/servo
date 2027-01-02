//! The canvases of a plugin: what it says of them, and the way to its program.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Weak;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use servo_agent_plugin_canvas::page_in;
use servo_agent_plugin_sdk::protocol::plugins::{
    ActOnCanvas, Ask, CanvasResult, CloseCanvas, Done, OfferedCanvas, OpenCanvas, StartCanvas,
    StopCanvas, UpdateCanvas,
};
use servo_agent_plugin_sdk::{
    Canvas, CanvasAction, CanvasLink, CanvasOpened, CanvasSpec, Error, Result, SessionCanvases,
    SessionCtx,
};

use super::{Held, calls, locked};
use crate::answer::AnswerSchema;

/// How long a program has to open one, or to do what its page or the model asks.
const TO_DO: Duration = Duration::from_secs(60);

/// The longest name of a canvas or an action.
const NAME_MOST: usize = 40;

/// The pages of `canvases`, as they are in `folder` now. What a command writes there later is
/// not what the person started.
pub(super) fn pages(folder: &Path, canvases: &[OfferedCanvas]) -> Result<BTreeMap<String, String>> {
    let mut pages = BTreeMap::new();
    for it in canvases {
        let fail = |why: &str| Error::Invalid(format!("the canvas {:?} {why}", it.name));
        let actions = it.actions.iter().map(|it| (it.name.as_str(), &it.input));
        for (name, input) in actions.chain([(it.name.as_str(), &it.input)]) {
            if !is_name(name) {
                return Err(fail(&format!(
                    "has the name {name:?}, and a name is of lower-case letters, digits, and hyphens"
                )));
            }
            compiled(input).map_err(|why| fail(&format!("has an input that {why}")))?;
        }
        // Without one, it has a server of its own, which it names when it is opened.
        let page = match it.page.is_empty() {
            true => String::new(),
            false => page_in(folder, &it.page)
                .map_err(|error| fail(&format!("cannot be shown: {}", error.message())))?,
        };
        if pages.insert(it.name.clone(), page).is_some() {
            return Err(fail("is there twice"));
        }
    }
    Ok(pages)
}

fn is_name(name: &str) -> bool {
    let is_one = |it: char| it.is_ascii_lowercase() || it.is_ascii_digit() || it == '-';
    (1..=NAME_MOST).contains(&name.len()) && !name.starts_with('-') && name.chars().all(is_one)
}

/// `input` as something that a value can be held against, unless it takes anything.
fn compiled(input: &Map<String, Value>) -> Result<Option<AnswerSchema>, String> {
    if input.is_empty() {
        return Ok(None);
    }
    if input.get("type").and_then(Value::as_str) != Some("object") {
        return Err("is not the schema of an object".to_owned());
    }
    let compiled = AnswerSchema::of(input.clone());
    compiled
        .map(Some)
        .map_err(|why| format!("cannot be used: {why}"))
}

/// `value` when `input` takes it. Nothing at all is an object with nothing in it.
fn fitting(input: &Map<String, Value>, value: Value) -> Result<Value> {
    let value = if value.is_null() { json!({}) } else { value };
    match compiled(input).map_err(Error::Invalid)? {
        None => Ok(value),
        Some(schema) => schema.fits(value).map_err(|errors| {
            let errors: Vec<String> = errors.iter().map(ToString::to_string).collect();
            Error::Invalid(format!("the input does not fit: {}", errors.join("; ")))
        }),
    }
}

/// One canvas of a plugin.
pub(super) struct Board {
    pub(super) held: Weak<Held>,
    pub(super) offered: OfferedCanvas,
}

impl Board {
    async fn ask<A: Ask<Reply = CanvasResult>>(&self, ask: &A) -> Result<CanvasResult> {
        let held = self.held.upgrade();
        let held = held.ok_or_else(|| Error::Invalid("the plugin is gone".to_owned()))?;
        let running = held.running().ok_or_else(|| held.fail("is not running"))?;
        let done = tokio::time::timeout(TO_DO, running.call(ask)).await;
        let late = |_| held.fail("did not answer within 60 seconds");
        done.map_err(late)?
    }
}

#[async_trait]
impl Canvas for Board {
    fn spec(&self) -> CanvasSpec {
        let it = &self.offered;
        let actions = it.actions.iter().map(|action| {
            CanvasAction::new(&action.name, &action.about)
                .with_input(action.input.clone())
                .with_reads(action.reads)
        });
        CanvasSpec::new(&it.name, &it.title)
            .with_about(it.about.clone())
            .with_icon(it.icon.clone())
            .with_input(it.input.clone())
            .with_actions(actions.collect())
    }

    async fn page(&self) -> Result<String> {
        let held = self.held.upgrade();
        let page = held.and_then(|held| locked(&held.pages).get(&self.offered.name).cloned());
        page.ok_or_else(|| Error::Invalid("the plugin of this canvas is gone".to_owned()))
    }

    async fn open(&self, _ctx: &SessionCtx, input: Value) -> Result<CanvasOpened> {
        let mut start = StartCanvas::default();
        start.name.clone_from(&self.offered.name);
        start.input = fitting(&self.offered.input, input)?;
        let done = self.ask(&start).await?;
        let opened = match (done.address, self.offered.page.is_empty()) {
            (Some(address), true) => CanvasOpened::at(address),
            (None, false) => CanvasOpened::with(done.result),
            (None, true) => {
                return Err(Error::Invalid(format!(
                    "the canvas {} has no page, so what opens it has to return the url of one",
                    self.offered.name
                )));
            }
            (Some(_), false) => {
                return Err(Error::Invalid(format!(
                    "the canvas {} has both a page and a url, and can have only one",
                    self.offered.name
                )));
            }
        };
        let title = done.title.filter(|it| !it.trim().is_empty());
        Ok(opened.with_title(title))
    }

    async fn act(&self, _ctx: &SessionCtx, action: &str, input: Value) -> Result<Value> {
        let offered = self.offered.actions.iter().find(|it| it.name == action);
        let offered = offered.ok_or_else(|| Error::Invalid(format!("there is no {action}")))?;
        let mut act = ActOnCanvas::default();
        act.name.clone_from(&self.offered.name);
        action.clone_into(&mut act.action);
        act.input = fitting(&offered.input, input)?;
        Ok(self.ask(&act).await?.result)
    }

    fn closed(&self, _ctx: &SessionCtx) {
        let Some(held) = self.held.upgrade() else {
            return;
        };
        let Some(runtime) = held.runtime() else {
            return;
        };
        let mut stop = StopCanvas::default();
        stop.name.clone_from(&self.offered.name);
        runtime.spawn(async move {
            // What it does when nobody looks any more is its own affair.
            if let Some(running) = held.running() {
                let _ = tokio::time::timeout(TO_DO, running.call(&stop)).await;
            }
        });
    }
}

/// Whether the program asks with `method` for something to happen to one of its canvases.
pub(super) fn is_of_canvas(method: &str) -> bool {
    [
        OpenCanvas::METHOD,
        UpdateCanvas::METHOD,
        CloseCanvas::METHOD,
    ]
    .contains(&method)
}

/// The canvases of a session belong to the plugin that keeps them.
fn keeper(ctx: &SessionCtx) -> Option<SessionCtx> {
    ctx.session()?.plugin_ctx(servo_agent_plugin_canvas::ID)
}

/// Have the apps know which canvases there are after a reload.
pub(super) fn tell(canvases: &dyn SessionCanvases, ctx: &SessionCtx, link: &CanvasLink) {
    let Some(all) = keeper(ctx).and_then(|ctx| canvases.list(&ctx).ok()) else {
        return;
    };
    for app in link.surfaces() {
        app.changed(&all);
    }
}

/// Have those of `own` that are open led to the program that runs now.
pub(super) async fn again(
    canvases: &dyn SessionCanvases,
    ctx: &SessionCtx,
    own: Vec<OfferedCanvas>,
) {
    if let Some(ctx) = keeper(ctx) {
        let names: Vec<String> = own.into_iter().map(|it| it.name).collect();
        canvases.started_again(&ctx, &names).await;
    }
}

/// Do what the program asks for with one of its canvases, which are `own`.
pub(super) async fn answer(
    canvases: &dyn SessionCanvases,
    ctx: &SessionCtx,
    own: &[OfferedCanvas],
    method: &str,
    params: Value,
) -> Result<Value> {
    let ctx = &keeper(ctx).ok_or_else(|| Error::Invalid("the session is over".to_owned()))?;
    let named = |name: String| match own.iter().any(|it| it.name == name) {
        true => Ok(name),
        false => Err(Error::Invalid(format!("the plugin has no canvas {name}"))),
    };
    match method {
        OpenCanvas::METHOD => {
            let open = calls::read::<OpenCanvas>(params)?;
            canvases.open(ctx, &named(open.name)?, open.input).await?;
        }
        UpdateCanvas::METHOD => {
            let update = calls::read::<UpdateCanvas>(params)?;
            canvases.update(ctx, &named(update.name)?, update.data)?;
        }
        _ => canvases.close(ctx, &named(calls::read::<CloseCanvas>(params)?.name)?)?,
    }
    Ok(json!(Done::default()))
}
