//! The windows and how they look. What the owner chose for the app alone is kept here for every window,
//! so that there is one of it: the shell uses `glass` and `theme`, and the page all of it.

use crate::{canvases, commands::keep, menu::Marks};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSToolbar, NSVisualEffectView, NSWindow, NSWindowAnimationBehavior,
    NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::NSString;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, Theme, TitleBarStyle, Webview, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, Window,
    http::{HeaderValue, Request, Response},
    utils::config::BackgroundThrottlingPolicy,
    window::{Effect, EffectState, EffectsBuilder},
};
use tauri_plugin_liquid_glass::{LiquidGlassConfig, LiquidGlassExt};

/// Where the canvas has the first window button: 32 from the left edge of the window to its middle, and 30
/// from the top. Tauri measures from elsewhere, and a toolbar moves that by 24 (measured on macOS 26.6).
const BUTTONS: LogicalPosition<f64> = LogicalPosition { x: 25.0, y: 56.0 };

/// How strong the blur under the glass is: halfway between none and all of it, as the owner chose.
const UNDER_GLASS: f64 = 0.5;

/// From how solid a window on its blur is whole, in percent, with glass and without.
const SOLID: (f64, f64) = (45.0, 80.0);

/// What stays of the blur at 0, since macOS gives clicks on nothing to what is behind.
const LEAST_BLUR: f64 = 0.06;

/// How far the windows can be zoomed. The page has the steps between.
const ZOOM: (f64, f64) = (0.75, 2.0);

/// How long a window waits for its page to draw. The page itself opens it sooner, also when it has nothing yet.
/// This is for one that never does.
const DRAWS: Duration = Duration::from_secs(5);

/// The names of the windows.
pub const MAIN: &str = "main";
pub const SETTINGS: &str = "settings";
const TITLE: &str = "Servo";
const SETTINGS_TITLE: &str = "Settings";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub glass: bool,
    pub lights: String,
    /// `light`, `dark`, or the system's.
    pub theme: String,
    /// What only the page reads.
    #[serde(flatten)]
    pub page: Map<String, Value>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            glass: true,
            lights: "monotone".into(),
            theme: "system".into(),
            page: Map::new(),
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

    /// This with `change` in it, where `null` takes a value out.
    fn with(&self, change: Map<String, Value>) -> serde_json::Result<Self> {
        let mut all: Map<String, Value> = serde_json::from_value(serde_json::to_value(self)?)?;
        for (name, value) in change {
            if value.is_null() {
                all.remove(&name);
            } else {
                all.insert(name, value);
            }
        }
        serde_json::from_value(Value::Object(all))
    }

    /// Light or dark, in the title bar, the glass, and what the page is told of the system.
    pub fn color(&self, app: &AppHandle) {
        app.set_theme(match self.theme.as_str() {
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        });
    }

    /// How strong the whole blur is, and from how solid a window on it is whole.
    fn usual(&self) -> (f64, f64) {
        if self.glass {
            (UNDER_GLASS, SOLID.0)
        } else {
            (1.0, SOLID.1)
        }
    }

    /// How strong the blur is. It goes away with the ground that the owner takes from the window.
    fn blur(&self) -> f64 {
        let (all, usual) = self.usual();
        let solid = self.page.get("solid").and_then(Value::as_f64);
        (all * (solid.unwrap_or(usual) / usual).min(1.0)).max(LEAST_BLUR)
    }

    /// How large everything in a window is, beside what it is by itself.
    pub fn zoom(&self) -> f64 {
        let zoom = self.page.get("zoom").and_then(Value::as_f64);
        zoom.unwrap_or(1.0).clamp(ZOOM.0, ZOOM.1)
    }

    /// Zoom the page of a window as a browser does. It stays readable without it.
    pub fn scale(&self, window: &WebviewWindow) {
        if let Err(error) = window.set_zoom(self.zoom()) {
            eprintln!("The window has no zoom: {error}");
        }
    }

    /// Give the blur of every window its strength, which Tauri has no way to say. The settings keep all
    /// of theirs, since they stand over the main window, whose text would show through.
    fn fade(&self, app: &AppHandle) -> tauri::Result<()> {
        let (strength, usual) = (self.blur(), self.usual().0);
        app.run_on_main_thread(move || {
            let Some(main) = MainThreadMarker::new() else {
                return;
            };
            for window in NSApplication::sharedApplication(main).windows() {
                let strength = match window.title().to_string() == SETTINGS_TITLE {
                    true => usual,
                    false => strength,
                };
                for view in window.contentView().iter().flat_map(|it| it.subviews()) {
                    if let Ok(blur) = view.downcast::<NSVisualEffectView>() {
                        blur.setAlphaValue(strength);
                    }
                }
            }
        })
    }

    pub fn show(&self, window: &WebviewWindow) -> Result<(), Box<dyn std::error::Error>> {
        let effect = if self.glass {
            Effect::HudWindow
        } else {
            Effect::UnderWindowBackground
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
        // Tauri adds the blur's view on the main thread, before this runs.
        self.fade(window.app_handle())?;
        Ok(())
    }
}

/// Give the windows the rounder corner that macOS 26 has for one with a toolbar, 26 instead of 16, so that
/// it has one center with those of the sidebar in it. The toolbar is empty, and gone in full screen, where
/// macOS would draw it over the page.
pub fn corners(app: &AppHandle) -> tauri::Result<()> {
    let page = app.clone();
    app.run_on_main_thread(move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        for window in NSApplication::sharedApplication(main).windows() {
            let label = match window.title().to_string().as_str() {
                TITLE => MAIN,
                SETTINGS_TITLE => SETTINGS,
                // The dialogs of macOS stay as they are.
                _ => continue,
            };
            let shows = !window.styleMask().contains(NSWindowStyleMask::FullScreen);
            match window.toolbar() {
                Some(bar) if bar.isVisible() == shows => continue,
                Some(bar) => {
                    bar.setVisible(shows);
                    // The window's buttons go too, and the page closes their gap.
                    let _ = page.emit_to(label, "full", !shows);
                }
                None => {
                    window.setToolbarStyle(NSWindowToolbarStyle::Unified);
                    window.setToolbar(Some(&NSToolbar::new(main)));
                }
            }
            // AppKit moved the window's buttons, and Tauri puts them back as it draws.
            if let Some(view) = window.contentView() {
                view.setNeedsDisplay(true);
                view.subviews()
                    .iter()
                    .for_each(|it| it.setNeedsDisplay(true));
            }
        }
    })
}

/// Change what the owner chose, keep it, and show it in every window.
pub fn change(app: &AppHandle, change: Map<String, Value>) -> Result<(), String> {
    let (old, new) = {
        let state = app.state::<Mutex<Look>>();
        let mut look = state.lock().map_err(|error| error.to_string())?;
        let new = look.with(change).map_err(|error| error.to_string())?;
        (std::mem::replace(&mut *look, new.clone()), new)
    };
    if old.glass != new.glass {
        for window in [MAIN, SETTINGS]
            .iter()
            .filter_map(|it| app.get_webview_window(it))
        {
            new.show(&window).map_err(|error| error.to_string())?;
        }
    } else if old.blur() != new.blur() {
        new.fade(app).map_err(|error| error.to_string())?;
    }
    if old.zoom() != new.zoom() {
        for window in app.webview_windows().values() {
            new.scale(window);
        }
    }
    if old.theme != new.theme {
        new.color(app);
    }
    app.state::<Marks>().set(&new);
    crate::quick::follow(app, &new);
    // Another change may have come meanwhile, so the last one to get here keeps and shows what is chosen now.
    let state = app.state::<Mutex<Look>>();
    let look = state.lock().map_err(|error| error.to_string())?;
    look.save(app);
    app.emit("look", &*look).map_err(|error| error.to_string())
}

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    Some(app.path().app_data_dir().ok()?.join("look.json"))
}

/// Tauri gives its policy only with a page, and a worker has none but that of its own script.
const OF_SCRIPTS: &str = include_str!("../script-policy.txt");

/// Give each script of the app the policy that a worker needs. A page heeds only its own.
pub fn guard(_: Request<Vec<u8>>, response: &mut Response<Cow<'static, [u8]>>) {
    let policy = "content-security-policy";
    if !response.headers().contains_key(policy) {
        let value = HeaderValue::from_static(OF_SCRIPTS.trim_ascii_end());
        response.headers_mut().insert(policy, value);
    }
}

pub fn window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let window = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::default())
        .title(TITLE)
        .inner_size(1080.0, 760.0)
        .min_inner_size(380.0, 320.0)
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(BUTTONS)
        .transparent(true)
        .visible(false)
        // Notifications and the menu bar come from this page, also while its window is closed. macOS would
        // stop its timers some minutes after that.
        .background_throttling(BackgroundThrottlingPolicy::Disabled)
        // The page is its own and never leaves for another one.
        .on_navigation(canvases::is_own)
        .proxy_url(canvases::nowhere())
        .initialization_script_for_all_frames(canvases::NO_DIRECT)
        .on_web_resource_request(guard)
        .build()?;
    open_anyway(&window);
    Ok(window)
}

/// The `NSWindow` of the window called `label`, on the main thread.
pub fn native(label: &str) -> Option<Retained<NSWindow>> {
    let title = title(label);
    let windows = NSApplication::sharedApplication(MainThreadMarker::new()?).windows();
    windows.iter().find(|it| it.title().to_string() == title)
}

fn title(label: &str) -> &'static str {
    if label == MAIN { TITLE } else { SETTINGS_TITLE }
}

/// Nobody sees a window that is as faint as this, but macOS counts it as one on the screen, so its page is painted.
const FAINT: f64 = 0.01;

/// Whether the main window was on the screen since the app started.
static IS_OPEN: AtomicBool = AtomicBool::new(false);
static STAYS_SHUT: AtomicBool = AtomicBool::new(false);

/// Leave the main window hidden until somebody asks for it, when it was not on the screen yet.
pub fn stay_shut() {
    if !IS_OPEN.load(Ordering::Relaxed) {
        STAYS_SHUT.store(true, Ordering::Relaxed);
    }
}

/// Put the main window on the screen for the first time, once its page has something to show or takes too long
/// for that. WebKit paints nothing while a window is hidden, so it is faint until [`reveal`].
pub fn open(window: &WebviewWindow) -> tauri::Result<()> {
    // Another app started this one only for the quick window.
    if STAYS_SHUT.load(Ordering::Relaxed) || IS_OPEN.swap(true, Ordering::Relaxed) {
        return Ok(());
    }
    let it = window.clone();
    window.run_on_main_thread(move || {
        if let Some(window) = native(MAIN) {
            window.setAlphaValue(FAINT);
            // It gets its size while it is hidden, since macOS would show how it grows. Its button brings
            // back the size it was made with.
            if !window.setFrameUsingName(&NSString::from_str(MAIN)) && !window.isZoomed() {
                window.zoom(None);
            }
        }
        let _ = it.show();
        let _ = it.set_focus();
    })
}

/// Have the main window seen, once its page is painted.
pub fn reveal(window: &WebviewWindow) -> tauri::Result<()> {
    window.run_on_main_thread(|| {
        if let Some(window) = native(MAIN) {
            window.setAlphaValue(1.0);
        }
    })
}

/// A page that fails to draw must not leave its window hidden.
fn open_anyway(window: &WebviewWindow) {
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(DRAWS);
        let _ = open(&window);
        let _ = reveal(&window);
    });
}

/// Have macOS keep where the owner put the main window, for the next start. As large as the screen lets it
/// be is what it is by itself, so nothing is kept of that.
pub fn remember(app: &AppHandle) -> tauri::Result<()> {
    app.run_on_main_thread(|| {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some(window) = native(MAIN) else {
            return;
        };
        if !window.isVisible() || window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return;
        }
        let name = NSString::from_str(MAIN);
        if window.isZoomed() {
            NSWindow::removeFrameUsingName(&name, main);
        } else {
            window.saveFrameUsingName(&name);
        }
    })
}

/// Bring the main window to the front, also when it was closed.
pub fn front(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        if STAYS_SHUT.swap(false, Ordering::Relaxed) {
            let _ = open(&window);
            let _ = reveal(&window);
        }
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// What the settings were opened on, while their window is seen. An empty one is where they begin.
#[derive(Default)]
pub struct Opened(Mutex<Option<String>>);

impl Opened {
    fn set(&self, page: Option<String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = page;
    }

    pub fn page(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Have the window of the settings ready before somebody asks for it: to make it and to read its page takes far
/// longer than to show it.
pub fn prepare(app: &AppHandle) -> tauri::Result<()> {
    let it = app.clone();
    // All that is done with this window is done there, so that it is never made twice.
    app.run_on_main_thread(move || {
        if let Err(error) = settings_window(&it) {
            eprintln!("The settings are not ready yet: {error}");
        }
    })
}

/// The window of the settings, which nobody sees yet. It is as large as the canvas has it.
fn settings_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        return Ok(window);
    }
    let window = WebviewWindowBuilder::new(
        app,
        SETTINGS,
        WebviewUrl::App("index.html?settings=".into()),
    )
    .title(SETTINGS_TITLE)
    .inner_size(940.0, 780.0)
    .min_inner_size(780.0, 480.0)
    .maximizable(false)
    .minimizable(false)
    .center()
    .title_bar_style(TitleBarStyle::Overlay)
    .hidden_title(true)
    .traffic_light_position(BUTTONS)
    .transparent(true)
    .visible(false)
    // Else its page would bring the app to the front, over the one that the owner went to in the meantime.
    .focused(false)
    // It has to be there at once, however long ago it was seen.
    .background_throttling(BackgroundThrottlingPolicy::Disabled)
    .on_navigation(|url| url.scheme() == "tauri")
    .on_web_resource_request(guard)
    .build()?;
    // macOS would have it grow for a fifth of a second.
    if let Some(window) = native(SETTINGS) {
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    }
    corners(app)?;
    let look = app
        .state::<Mutex<Look>>()
        .lock()
        .map(|it| it.clone())
        .unwrap_or_default();
    look.scale(&window);
    // It can be read without its glass too.
    if let Err(error) = look.show(&window) {
        eprintln!("The settings have no glass: {error}");
    }
    Ok(window)
}

/// Open the settings on `page`, or bring their window to the front.
pub fn settings(app: &AppHandle, page: Option<String>) -> tauri::Result<()> {
    let it = app.clone();
    app.run_on_main_thread(move || {
        if let Err(error) = open_settings(&it, page) {
            eprintln!("The settings do not open: {error}");
        }
    })
}

fn open_settings(app: &AppHandle, page: Option<String>) -> tauri::Result<()> {
    let window = settings_window(app)?;
    let opened = app.state::<Opened>();
    if opened.page().is_none() {
        let page = page.unwrap_or_default();
        opened.set(Some(page.clone()));
        window.emit_to(SETTINGS, "opens", page)?;
    } else if let Some(page) = page {
        window.emit_to(SETTINGS, "picked", format!("page-{page}"))?;
    }
    // The window is seen at once, also before its page is drawn. What it shows follows a moment later.
    window.unminimize()?;
    window.show()?;
    window.set_focus()?;
    // The window has the keyboard now, and its page has to have it too.
    AsRef::<Webview>::as_ref(&window).set_focus()
}

/// The owner closed the settings. Their window goes, and stays ready for the next time.
pub fn close_settings(window: &Window) -> tauri::Result<()> {
    window.hide()?;
    window.state::<Opened>().set(None);
    window.emit_to(SETTINGS, "opens", None::<String>)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn of(value: Value) -> Map<String, Value> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_change_keeps_the_rest_and_null_takes_it_back() {
        let look = Look::default();
        let changed = look
            .with(of(
                json!({"theme": "dark", "font": "Charter", "size": 1.15}),
            ))
            .unwrap();
        assert_eq!((changed.glass, changed.theme.as_str()), (true, "dark"));
        assert_eq!(changed.page["font"], "Charter");
        let back = changed
            .with(of(json!({"theme": null, "font": null, "size": null})))
            .unwrap();
        assert_eq!(back, look);
    }

    #[test]
    fn a_value_of_the_wrong_kind_changes_nothing() {
        assert!(Look::default().with(of(json!({"glass": "maybe"}))).is_err());
    }

    #[test]
    fn the_blur_goes_away_with_the_ground() {
        let at = |look| Look::default().with(of(look)).unwrap().blur();
        assert_eq!(Look::default().blur(), UNDER_GLASS);
        assert_eq!(at(json!({"solid": 100})), UNDER_GLASS);
        assert_eq!(at(json!({"solid": 0})), LEAST_BLUR);
        assert_eq!(at(json!({"solid": 40, "glass": false})), 0.5);
    }

    #[test]
    fn a_window_is_never_zoomed_out_of_reach() {
        let at = |look| Look::default().with(of(look)).unwrap().zoom();
        assert_eq!(Look::default().zoom(), 1.0);
        assert_eq!(at(json!({"zoom": 1.25})), 1.25);
        assert_eq!((at(json!({"zoom": 0})), at(json!({"zoom": 90}))), ZOOM);
        assert_eq!(at(json!({"zoom": "large"})), 1.0);
    }

    #[test]
    fn what_an_earlier_version_kept_is_read() {
        let look: Look = serde_json::from_str(r#"{"glass":false,"lights":"none"}"#).unwrap();
        assert_eq!((look.glass, look.theme.as_str()), (false, "system"));
    }
}
