use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ConfigAdmin, ConfigChange, ConfigSetting, FrontendServices, OpenPage, Page, PageAnswer, Result,
    SessionHandle,
};

use super::page::{CHANGE, DEFAULT, Edit, Scope, Settings, edit, question, said, typed};
use crate::apply::{apply, kept, why};

/// Show the settings of `scope`, and change them until the person closes the page.
pub(crate) async fn screen(
    services: &dyn FrontendServices,
    config: &dyn ConfigAdmin,
    session: &Arc<dyn SessionHandle>,
    scope: &Scope,
) -> Result<()> {
    let mut settings = config.config_settings(session).await?;
    let up = services.open_page(page(&settings, scope)).await?;
    while let Some(act) = up.next().await {
        let shown = Settings::new(settings.clone(), scope);
        let Some(setting) = act.row().and_then(|row| shown.called(row)) else {
            continue;
        };
        let changed = match act.action.as_str() {
            CHANGE => change(up.as_ref(), config, session, setting).await,
            DEFAULT => match config.config_unset_for_session(session, &setting.key).await {
                Ok(change) => Some((change, false)),
                Err(error) => {
                    up.say(&why(&error));
                    None
                }
            },
            _ => None,
        };
        let Some((change, set)) = changed else {
            continue;
        };
        let says = reached(services, session, &change, set).await;
        settings = config.config_settings(session).await?;
        up.show(page(&settings, scope));
        up.say(&says);
    }
    Ok(())
}

/// Bring what was written to this session, and what there is to say of it.
pub(super) async fn reached(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    change: &ConfigChange,
    set: bool,
) -> String {
    if !change.changed {
        return said(change, set, None);
    }
    match apply(services, session, change.apply).await {
        Ok(reached) => said(change, set, Some(reached)),
        Err(error) => kept(&said(change, set, None), &error),
    }
}

fn page(settings: &[ConfigSetting], scope: &Scope) -> Page {
    let title = match scope {
        Scope::All => "Settings".to_owned(),
        Scope::Plugin(id) => format!("Settings of {id}"),
    };
    let settings = Settings::new(settings.to_vec(), scope);
    Page::browser(title, settings.browser(), settings)
}

/// Ask for a new value until one is taken, and whether that set the key or took it out.
/// `None` when the person went back.
async fn change(
    up: &dyn OpenPage,
    config: &dyn ConfigAdmin,
    session: &Arc<dyn SessionHandle>,
    setting: &ConfigSetting,
) -> Option<(ConfigChange, bool)> {
    let mut edit = edit(setting);
    let mut error = None;
    loop {
        let asked = question(setting, &edit).with_error(error.take());
        let answer = up.ask(asked).await?;
        let value = match (&mut edit, answer) {
            // Going back to the default is not writing down what it is today.
            (Edit::Pick { default, .. }, PageAnswer::Chosen(at)) if Some(at) == *default => {
                Ok(None)
            }
            (Edit::Pick { choices, start, .. }, PageAnswer::Chosen(at)) => {
                *start = at;
                typed(&setting.kind, choices.get(at)?).map(Some)
            }
            (Edit::Write(held), PageAnswer::Typed(text)) => {
                *held = text;
                typed(&setting.kind, held).map(Some)
            }
            _ => return None,
        };
        let set = matches!(value, Ok(Some(_)));
        let written = match value {
            Ok(Some(value)) => {
                config
                    .config_set_for_session(session, &setting.key, &value)
                    .await
            }
            Ok(None) => config.config_unset_for_session(session, &setting.key).await,
            Err(refused) => {
                error = Some(refused);
                continue;
            }
        };
        match written {
            Ok(change) => return Some((change, set)),
            Err(refused) => error = Some(why(&refused)),
        }
    }
}
