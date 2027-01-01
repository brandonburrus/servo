use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ConfigAdmin, ConfigApply, FrontendServices, OpenPage, Page, PageAnswer, PageChoice, PagePart,
    PageQuestion, PluginAdmin, PluginApply, PluginListing, PluginToggle, Result, SessionHandle,
};

use super::packages::{ADD, Flow, REMOVE, ROW, UPDATE};
use super::page::{Plugins, SETTINGS, TURN, loses};
use crate::apply::{Reached, apply, kept, why};
use crate::config;
use crate::text::plain;

/// What the page starts with, before the person does anything on it.
pub(super) enum First {
    Nothing,
    Add {
        source: String,
        name: Option<String>,
    },
    /// The Agent Plugin of this name, or all of them.
    Update(Option<String>),
    Remove(String),
}

/// Show the plugins, and turn them on and off until the person closes the page.
pub(super) async fn screen(
    services: &dyn FrontendServices,
    plugins: &dyn PluginAdmin,
    session: &Arc<dyn SessionHandle>,
    first: First,
) -> Result<()> {
    let settings = services.config();
    let flow = plugins.packages().map(|admin| Flow {
        services,
        admin,
        session,
    });
    let flow = flow.as_ref();
    let mut listed = list(plugins, flow, settings.as_deref(), session).await?;
    let up = services.open_page(page(&listed)).await?;
    let mut says = match flow {
        Some(flow) => begin(flow, up.as_ref(), &listed, first).await?,
        None => None,
    };
    loop {
        if let Some(says) = says.take() {
            let now = list(plugins, flow, settings.as_deref(), session).await?;
            listed = now.since(&listed);
            up.show(page(&listed));
            if !says.is_empty() {
                up.say(&says);
            }
        }
        let Some(act) = up.next().await else {
            return Ok(());
        };
        let row = act.row().unwrap_or_default();
        if let Some(flow) = flow
            && act.action == ADD
        {
            says = flow.add(up.as_ref()).await?;
            continue;
        }
        if let (Some(flow), Some(package)) = (flow, listed.package(row)) {
            let name = &package.about.name;
            says = match act.action.as_str() {
                TURN => flow.turn(up.as_ref(), package).await,
                UPDATE => flow.update(name, false).await,
                REMOVE => flow.remove(up.as_ref(), package).await,
                SETTINGS => match flow.settings(package).await {
                    Ok(()) => Some(String::new()),
                    Err(error) => Some(why(&error)),
                },
                _ => None,
            };
            continue;
        }
        let Some(plugin) = listed.called(row) else {
            continue;
        };
        says = match (act.action.as_str(), &settings) {
            (TURN, _) => {
                if plugin.enabled && up.ask(question(plugin)).await != Some(PageAnswer::Chosen(1)) {
                    continue;
                }
                let turned = plugins
                    .set_plugin_enabled_for_session(session, &plugin.id, !plugin.enabled)
                    .await;
                Some(match turned {
                    Ok(toggle) => reached(services, session, &toggle).await,
                    Err(error) => why(&error),
                })
            }
            (SETTINGS, Some(settings)) => {
                let scope = config::Scope::Plugin(plugin.id.clone());
                Some(
                    match config::screen(services, settings.as_ref(), session, &scope).await {
                        Ok(()) => String::new(),
                        Err(error) => why(&error),
                    },
                )
            }
            _ => continue,
        };
    }
}

/// Do what the command was typed for, on the page `up`.
async fn begin(
    flow: &Flow<'_>,
    up: &dyn OpenPage,
    listed: &Plugins,
    first: First,
) -> Result<Option<String>> {
    let unknown = |name: &str| format!("No Agent Plugin called {} is installed", plain(name));
    Ok(match first {
        First::Nothing => None,
        First::Add { source, name } => match flow.add_from(&source, name.as_deref()).await {
            Ok(said) => said,
            Err(error) => Some(why(&error)),
        },
        First::Update(Some(name)) => match listed.package(&format!("{ROW}{name}")) {
            Some(_) => flow.update(&name, false).await,
            None => Some(unknown(&name)),
        },
        First::Update(None) => {
            let mut said = Vec::new();
            for package in listed.packages() {
                said.extend(flow.update(&package.about.name, false).await);
            }
            match said.is_empty() {
                true => Some("Nothing was updated".to_owned()),
                false => Some(said.join(". ")),
            }
        }
        First::Remove(name) => match listed.package(&format!("{ROW}{name}")) {
            Some(package) => flow.remove(up, package).await,
            None => Some(unknown(&name)),
        },
    })
}

async fn list(
    plugins: &dyn PluginAdmin,
    flow: Option<&Flow<'_>>,
    settings: Option<&dyn ConfigAdmin>,
    session: &Arc<dyn SessionHandle>,
) -> Result<Plugins> {
    let listed = plugins.plugins_for_session(session).await?;
    // Without them the page still says everything else.
    let settings = match settings {
        Some(settings) => settings.config_settings(session).await.unwrap_or_default(),
        None => Vec::new(),
    };
    let keys = settings.into_iter().map(|setting| setting.key).collect();
    let packages = match flow {
        Some(flow) => Some(flow.admin.packages().await?),
        None => None,
    };
    Ok(Plugins::new(listed, keys).with_packages(packages))
}

fn page(plugins: &Plugins) -> Page {
    Page::browser("Plugins", plugins.browser(), plugins.clone())
}

fn question(plugin: &PluginListing) -> PageQuestion {
    PageQuestion::new(format!("Turn off {}?", plugin.id))
        .with_text(vec![PagePart::note(loses(plugin))])
        .with_choices(vec![
            PageChoice::new("Keep it on"),
            PageChoice::new("Turn off"),
        ])
}

/// Bring what was written to this session, and what the page says of it.
pub(super) async fn reached(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    toggle: &PluginToggle,
) -> String {
    let state = if toggle.plugin.enabled { "on" } else { "off" };
    let says = format!("{} is {state}", toggle.plugin.id);
    if !toggle.changed {
        return says;
    }
    let when = match toggle.apply {
        PluginApply::NextSession => ConfigApply::NextSession,
        _ => ConfigApply::Reload,
    };
    match apply(services, session, when).await {
        Ok(Reached::Now) => says,
        Ok(later) => format!("{says}{}", later.tail()),
        Err(error) => kept(&says, &error),
    }
}
