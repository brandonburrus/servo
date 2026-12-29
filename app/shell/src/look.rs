//! How the window looks: with glass or with the blur that every Mac app can have, and which lights the
//! message field has.

use crate::commands::keep;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSVisualEffectView};
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, LogicalPosition, Manager, TitleBarStyle, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
    window::{Effect, EffectState, EffectsBuilder},
};
use tauri_plugin_liquid_glass::{LiquidGlassConfig, LiquidGlassExt};

/// Where the canvas has the first window button, from the edges of the window to its middle.
const BUTTONS: LogicalPosition<f64> = LogicalPosition { x: 25.0, y: 32.0 };

/// How strong the blur under the glass is: halfway between none and all of it, as the owner chose.
const UNDER_GLASS: f64 = 0.5;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub glass: bool,
    pub lights: String,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            glass: true,
            lights: "monotone".into(),
        }
    }
}

impl Look {
    pub fn load(app: &AppHandle) -> Self {
        let read = || serde_json::from_str(&std::fs::read_to_string(path(app)?).ok()?).ok();
        read().unwrap_or_default()
    }

    pub fn save(&self, app: &AppHandle) {
        if let (Some(path), Ok(text)) = (path(app), serde_json::to_string(self)) {
            let _ = keep(&path, &text);
        }
    }

    pub fn show(&self, window: &WebviewWindow) -> Result<(), Box<dyn std::error::Error>> {
        let (effect, strength) = if self.glass {
            (Effect::HudWindow, UNDER_GLASS)
        } else {
            (Effect::UnderWindowBackground, 1.0)
        };
        let blur = EffectsBuilder::new()
            .effect(effect)
            .state(EffectState::FollowsWindowActiveState)
            .build();
        window.liquid_glass().set_effect(
            window,
            LiquidGlassConfig {
                enabled: self.glass,
                ..Default::default()
            },
        )?;
        // Each layer goes under all that are there, so this one is under the glass, which blurs too
        // little by itself.
        window.set_effects(blur)?;
        // Tauri has no strength for a blur, and adds its view on the main thread, before this runs.
        window.run_on_main_thread(move || {
            let Some(main) = MainThreadMarker::new() else {
                return;
            };
            for window in NSApplication::sharedApplication(main).windows() {
                for view in window.contentView().iter().flat_map(|it| it.subviews()) {
                    if let Ok(blur) = view.downcast::<NSVisualEffectView>() {
                        blur.setAlphaValue(strength);
                    }
                }
            }
        })?;
        Ok(())
    }
}

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    Some(app.path().app_data_dir().ok()?.join("look.json"))
}

pub fn window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("Servo")
        .inner_size(1080.0, 760.0)
        .min_inner_size(380.0, 320.0)
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(BUTTONS)
        .transparent(true)
        // The page is its own and never leaves for another one.
        .on_navigation(|url| url.scheme() == "tauri")
        .build()
}
