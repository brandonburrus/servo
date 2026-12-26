use std::sync::Arc;

use servo_agent_sdk::{
    ConfigAdmin, ConfigApply, FrontendServices, Page, PageAnswer, PageChoice, PagePart,
    PageQuestion, PluginAdmin, PluginApply, PluginListing, PluginToggle, Result, SessionHandle,
};

use super::page::{Plugins, SETTINGS, TURN, loses};
use crate::apply::{Reached, apply, kept, why};
use crate::config;

/// Show the plugins, and turn them on and off until the person closes the page.
pub(super) async fn screen(
    services: &dyn FrontendServices,
    plugins: &dyn PluginAdmin,
    session: &Arc<dyn SessionHandle>,
) -> Result<()> {
    let settings = services.config();
    let mut listed = list(plugins, settings.as_deref(), session).await?;
    let up = services.open_page(page(&listed)).await?;
    while let Some(act) = up.next().await {
        let Some(plugin) = act.row().and_then(|row| listed.called(row)) else {
            continue;
        };
        let says = match (act.action.as_str(), &settings) {
            (TURN, _) => {
                if plugin.enabled && up.ask(question(plugin)).await != Some(PageAnswer::Chosen(1)) {
                    continue;
                }
                let turned = plugins
                    .set_plugin_enabled_for_session(session, &plugin.id, !plugin.enabled)
                    .await;
                match turned {
                    Ok(toggle) => reached(services, session, &toggle).await,
                    Err(error) => why(&error),
                }
            }
            (SETTINGS, Some(settings)) => {
                let scope = config::Scope::Plugin(plugin.id.clone());
                match config::screen(services, settings.as_ref(), session, &scope).await {
                    Ok(()) => String::new(),
                    Err(error) => why(&error),
                }
            }
            _ => continue,
        };
        let now = list(plugins, settings.as_deref(), session).await?;
        listed = now.since(&listed);
        up.show(page(&listed));
        if !says.is_empty() {
            up.say(&says);
        }
    }
    Ok(())
}

async fn list(
    plugins: &dyn PluginAdmin,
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
    Ok(Plugins::new(listed, keys))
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
