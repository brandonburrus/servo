//! What Servo has outside of its windows: the item in the menu bar, and a small panel over whatever app is
//! in front. The panel is one page, which draws the quick window or the menu of the item. All it knows
//! comes from the main window's page, which stays there when that window is closed.
//!
//! Tauri makes plain windows, and one of those doesn't come over an app that fills the screen, and brings
//! Servo's other windows along. So the page moves from a window of Tauri, which nobody sees, into a panel.

use crate::{
    keys::{self, Refusal},
    look::{self, Look, MAIN, SETTINGS},
};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEvent,
    NSGlassEffectView, NSPanel, NSScreen, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowButton, NSWindowCollectionBehavior, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    cell::OnceCell,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, include_image,
    tray::{MouseButtonState, TrayIconBuilder, TrayIconEvent},
    utils::config::BackgroundThrottlingPolicy,
};
use tauri_plugin_global_shortcut::GlobalShortcutExt;

pub const QUICK: &str = "quick";
const TITLE: &str = "Servo's panel";
const ITEM: &str = "servo";

/// The panel has room around what the page draws, for its shadow. These are the sizes of `quick.css`.
const WIDTH: f64 = 800.0;
const MENU: NSSize = NSSize::new(376.0, 660.0);
/// Where the quick window begins, as a part of the screen from its top, and the room above it.
const FROM_TOP: f64 = 0.2;
const ABOVE: f64 = 20.0;
/// How near the panel's edge may come to that of the screen. What it draws stays in view.
const OVER: f64 = 22.0;

/// Over the Dock and other panels, as the menus of macOS are.
const LEVEL: isize = 101;

/// What the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Shows {
    Quick,
    Menu,
}

/// What it shows now. `None` when it is closed.
static SHOWS: Mutex<Option<Shows>> = Mutex::new(None);
/// Whether the page is there and hears what it should show. Before that, the panel would open with nothing on it.
static HEARS: AtomicBool = AtomicBool::new(false);
/// Whether the quick window is to open once it is.
static WAITS: AtomicBool = AtomicBool::new(false);
/// The window in which the owner presses the keys of a new shortcut, which then are no command to the app.
static RECORDS: Mutex<Option<String>> = Mutex::new(None);

struct Panel {
    panel: Retained<NSPanel>,
    glass: Retained<NSGlassEffectView>,
    page: Retained<NSView>,
}

thread_local! {
    // It lives on the main thread, for as long as the app does.
    static PANEL: OnceCell<Panel> = const { OnceCell::new() };
}

fn shows() -> Option<Shows> {
    *SHOWS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn is_open() -> bool {
    shows().is_some()
}

pub fn is_recording() -> bool {
    recording().is_some()
}

fn recording() -> MutexGuard<'static, Option<String>> {
    RECORDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The window begins to listen for a shortcut, or does no more, as when it goes. Only it can end that.
pub fn records(window: &str, is_on: bool) {
    let mut now = recording();
    if is_on {
        *now = Some(window.to_owned());
    } else if now.as_deref() == Some(window) {
        *now = None;
    }
}

pub fn set_up(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    let page = WebviewWindowBuilder::new(app, QUICK, WebviewUrl::App("index.html?quick".into()))
        .title(TITLE)
        .inner_size(WIDTH, MENU.height)
        .decorations(false)
        .transparent(true)
        .focused(false)
        .visible(false)
        // It has to answer a shortcut at once, however long ago the last one was.
        .background_throttling(BackgroundThrottlingPolicy::Disabled)
        .on_navigation(|url| url.scheme() == "tauri")
        .on_web_resource_request(look::guard)
        .build()?;
    look.scale(&page);
    app.run_on_main_thread(|| {
        let panel = MainThreadMarker::new().and_then(Panel::new);
        if let Some(panel) = panel {
            PANEL.with(|it| it.set(panel).ok());
        }
    })?;
    TrayIconBuilder::with_id(ITEM)
        .icon_templated(include_image!("icons/bar.png"))
        .tooltip("Servo")
        .on_tray_icon_event(|item, event| {
            if let TrayIconEvent::Click {
                button_state: MouseButtonState::Down,
                ..
            } = event
            {
                flip(item.app_handle(), Shows::Menu);
            }
        })
        .build(app)?;
    follow(app, look);
    if let Some(key) = key_of(look)
        && let Err(error) = app.global_shortcut().register(key)
    {
        eprintln!("The shortcut {key} is not there: {error}");
    }
    Ok(())
}

/// Show or hide the item, as the owner chose.
pub fn follow(app: &AppHandle, look: &Look) {
    let is_shown = look.page.get("bar").and_then(Value::as_bool) != Some(false);
    if let Some(item) = app.tray_by_id(ITEM) {
        let _ = item.set_visible(is_shown);
    }
}

fn key_of(look: &Look) -> Option<&str> {
    look.page.get("quick").and_then(Value::as_str)
}

/// The owner pressed the shortcut.
pub fn pressed(app: &AppHandle) {
    if !is_recording() {
        flip(app, Shows::Quick);
    }
}

/// Open the panel with `what`, or close it when it shows that.
fn flip(app: &AppHandle, what: Shows) {
    if shows() == Some(what) {
        // The page goes away in its own time, and then has the panel closed.
        let _ = app.emit_to(QUICK, "opens", None::<Shows>);
    } else {
        open(app, what);
    }
}

fn open(app: &AppHandle, what: Shows) {
    if !HEARS.load(Ordering::Relaxed) {
        return;
    }
    let zoom = app
        .state::<Mutex<Look>>()
        .lock()
        .map_or(1.0, |look| look.zoom());
    let item = (what == Shows::Menu).then(|| item_at(app)).flatten();
    let page = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some((screen, whole)) = screen_at(main, item) else {
            return;
        };
        let frame = match item {
            Some(item) => under(item, screen, zoom),
            None => over(screen, whole, zoom),
        };
        let is_there = PANEL.with(|it| it.get().map(|it| it.show(frame))).is_some();
        if is_there {
            *SHOWS.lock().unwrap_or_else(PoisonError::into_inner) = Some(what);
            let _ = page.emit_to(QUICK, "opens", what);
        }
    });
}

/// Where the item is: the middle of its lower edge.
fn item_at(app: &AppHandle) -> Option<NSPoint> {
    let at = app.tray_by_id(ITEM)?.with_inner_tray_icon(|item| {
        let main = MainThreadMarker::new()?;
        let frame = item.ns_status_item()?.button(main)?.window()?.frame();
        Some((frame.origin.x + frame.size.width / 2.0, frame.origin.y))
    });
    at.ok().flatten().map(|(x, y)| NSPoint::new(x, y))
}

/// What the menu bar and the Dock leave of the screen with `at` or else the pointer, and all of it.
fn screen_at(main: MainThreadMarker, at: Option<NSPoint>) -> Option<(NSRect, NSRect)> {
    let at = at.unwrap_or_else(NSEvent::mouseLocation);
    let screens = NSScreen::screens(main);
    let screen = screens
        .iter()
        .find(|it| has(it.frame(), at))
        .or_else(|| NSScreen::mainScreen(main))?;
    Some((screen.visibleFrame(), screen.frame()))
}

fn has(rect: NSRect, at: NSPoint) -> bool {
    let (x, y) = (at.x - rect.origin.x, at.y - rect.origin.y);
    (0.0..=rect.size.width).contains(&x) && (0.0..=rect.size.height).contains(&y)
}

/// The place of the quick window: in the middle, and a fifth from the top. macOS counts from below.
fn over(screen: NSRect, whole: NSRect, zoom: f64) -> NSRect {
    let width = (WIDTH * zoom).min(screen.size.width);
    let top = whole.origin.y + whole.size.height * (1.0 - FROM_TOP) + ABOVE * zoom;
    NSRect::new(
        NSPoint::new(
            screen.origin.x + (screen.size.width - width) / 2.0,
            screen.origin.y,
        ),
        NSSize::new(width, (top - screen.origin.y).max(200.0)),
    )
}

/// The place of the menu: below the item, and moved along until all of it is in view.
fn under(item: NSPoint, screen: NSRect, zoom: f64) -> NSRect {
    let width = MENU.width * zoom;
    let height = (MENU.height * zoom).min((item.y - screen.origin.y).max(200.0));
    let right = screen.origin.x + screen.size.width + OVER * zoom - width;
    let left = screen.origin.x - OVER * zoom;
    let x = (item.x - width / 2.0).min(right).max(left);
    NSRect::new(NSPoint::new(x, item.y - height), NSSize::new(width, height))
}

impl Panel {
    fn new(main: MainThreadMarker) -> Option<Self> {
        let windows = NSApplication::sharedApplication(main).windows();
        let window = windows.iter().find(|it| it.title().to_string() == TITLE)?;
        let page = window.contentView()?;
        // Tauri expects its window to have some view.
        window.setContentView(Some(&NSView::new(main)));
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, MENU.height));
        // Without a title it could not have the keyboard.
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::FullSizeContentView
            | NSWindowStyleMask::NonactivatingPanel;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(main),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitlebarAppearsTransparent(true);
        panel.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        for it in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = panel.standardWindowButton(it) {
                button.setHidden(true);
            }
        }
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        // The page draws its own, which follows its shape.
        panel.setHasShadow(false);
        panel.setMovable(false);
        panel.setFloatingPanel(true);
        panel.setHidesOnDeactivate(false);
        panel.setLevel(LEVEL);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let all = NSView::new(main);
        let glass = NSGlassEffectView::new(main);
        glass.setHidden(true);
        all.addSubview(&glass);
        all.addSubview(&page);
        panel.setContentView(Some(&all));
        page.setFrame(all.bounds());
        page.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        Some(Self { panel, glass, page })
    }

    fn show(&self, frame: NSRect) {
        self.glass.setHidden(true);
        self.panel.setFrame_display(frame, true);
        self.panel.orderFrontRegardless();
        self.panel.makeKeyWindow();
        // The page itself is in a view that Tauri puts around it.
        if let Some(page) = self.page.subviews().iter().next() {
            let panel: &NSWindow = &self.panel;
            panel.makeFirstResponder(Some(&page));
        }
    }
}

/// What the page tells another one: the panel's and that of the settings the main window's, and the other
/// way around. All are Servo's own, and the shell reads nothing of it.
#[tauri::command]
pub async fn pass_on(app: AppHandle, window: WebviewWindow, said: Value) -> Result<(), String> {
    let to: &[&str] = if window.label() == MAIN {
        &[QUICK, SETTINGS]
    } else {
        &[MAIN]
    };
    for to in to {
        app.emit_to(*to, "told", &said)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// How many sessions need the owner, and whether any works, on the item in the menu bar.
#[tauri::command]
pub async fn menu_bar(app: AppHandle, needs: u32, is_working: bool) -> Result<(), String> {
    let Some(item) = app.tray_by_id(ITEM) else {
        return Ok(());
    };
    let icon = if needs == 0 && is_working {
        include_image!("icons/bar-working.png")
    } else {
        include_image!("icons/bar.png")
    };
    let hint = match (needs, is_working) {
        (0, false) => "Servo".into(),
        (0, true) => "Servo, working".into(),
        (1, _) => "Servo, 1 session needs you".into(),
        _ => format!("Servo, {needs} sessions need you"),
    };
    // An item without a number has no title, so nothing makes it wider.
    let count = (needs > 0).then(|| needs.to_string());
    item.set_icon_templated(Some(icon))
        .and_then(|()| item.set_title(count))
        .and_then(|()| item.set_tooltip(Some(hint)))
        .map_err(|error| error.to_string())
}

/// A part of the page, in its own points from the top left.
#[derive(Deserialize)]
pub struct Part {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    corner: f64,
}

/// Put glass under a part of the page, or take it away.
#[tauri::command]
pub async fn quick_ground(app: AppHandle, part: Option<Part>) -> Result<(), String> {
    let (zoom, has_glass) = app
        .state::<Mutex<Look>>()
        .lock()
        .map(|look| (look.zoom(), look.glass))
        .map_err(|error| error.to_string())?;
    app.run_on_main_thread(move || {
        PANEL.with(|it| {
            let Some(it) = it.get() else {
                return;
            };
            let part = part.filter(|_| has_glass);
            it.glass.setHidden(part.is_none());
            if let Some(part) = part {
                let height = it.panel.frame().size.height;
                it.glass.setCornerRadius(part.corner * zoom);
                it.glass.setFrame(NSRect::new(
                    NSPoint::new(part.x * zoom, height - (part.y + part.height) * zoom),
                    NSSize::new(part.width * zoom, part.height * zoom),
                ));
            }
        });
    })
    .map_err(|error| error.to_string())
}

/// Open the quick window, as from the menu of the item.
#[tauri::command]
pub async fn quick_open(app: AppHandle) {
    WAITS.store(true, Ordering::Relaxed);
    if HEARS.load(Ordering::Relaxed) && WAITS.swap(false, Ordering::Relaxed) {
        open(&app, Shows::Quick);
    }
}

/// The page shows nothing any more, or nothing yet, so the panel goes, and the keyboard is where it was before.
#[tauri::command]
pub async fn quick_hide(app: AppHandle) -> Result<(), String> {
    HEARS.store(true, Ordering::Relaxed);
    if WAITS.swap(false, Ordering::Relaxed) {
        open(&app, Shows::Quick);
        return Ok(());
    }
    records(QUICK, false);
    app.run_on_main_thread(|| {
        *SHOWS.lock().unwrap_or_else(PoisonError::into_inner) = None;
        PANEL.with(|it| {
            if let Some(it) = it.get() {
                it.glass.setHidden(true);
                it.panel.orderOut(None);
            }
        });
    })
    .map_err(|error| error.to_string())
}

/// The owner begins or stops to press the keys of a new shortcut.
#[tauri::command]
pub async fn quick_records(window: WebviewWindow, is_on: bool) {
    records(window.label(), is_on);
}

/// Take `key` for the quick window, such as `Alt+Cmd+KeyS`, or none. It says why it can't be that one.
#[tauri::command]
pub async fn quick_key(app: AppHandle, key: Option<String>) -> Result<Option<Refusal>, String> {
    let old = {
        let look = app.state::<Mutex<Look>>();
        let look = look.lock().map_err(|error| error.to_string())?;
        key_of(&look).map(str::to_owned)
    };
    if old == key {
        return Ok(None);
    }
    let shortcuts = app.global_shortcut();
    if let Some(key) = &key {
        if let Some(refusal) = keys::refusal(key, &keys::of_macos()) {
            return Ok(Some(refusal));
        }
        if let Err(error) = shortcuts.register(key.as_str()) {
            eprintln!("macOS did not take {key}: {error}");
            return Ok(Some(Refusal::Other));
        }
    }
    if let Some(old) = old {
        // It may never have been taken.
        let _ = shortcuts.unregister(old.as_str());
    }
    look::change(
        &app,
        Map::from_iter([("quick".to_owned(), key.map_or(Value::Null, Value::from))]),
    )?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
    }

    #[test]
    fn only_the_window_that_listens_for_a_shortcut_ends_that() {
        records(SETTINGS, true);
        records(MAIN, false);
        assert!(is_recording());
        records(SETTINGS, false);
        assert!(!is_recording());
    }

    #[test]
    fn the_quick_window_is_a_fifth_from_the_top() {
        let place = over(
            rect(0.0, 70.0, 1500.0, 900.0),
            rect(0.0, 0.0, 1500.0, 1000.0),
            1.0,
        );
        assert_eq!(place, rect(350.0, 70.0, 800.0, 750.0));
    }

    #[test]
    fn the_menu_stays_on_its_screen() {
        let screen = rect(0.0, 0.0, 1500.0, 970.0);
        let place = under(NSPoint::new(1000.0, 970.0), screen, 1.0);
        assert_eq!(place, rect(812.0, 310.0, 376.0, 660.0));
        let place = under(NSPoint::new(1490.0, 970.0), screen, 1.0);
        assert_eq!(place.origin.x + place.size.width, 1522.0);
        // The screen can be left of the first one, and lower than the menu is long.
        let place = under(
            NSPoint::new(-1490.0, 500.0),
            rect(-1500.0, 0.0, 1500.0, 500.0),
            1.0,
        );
        assert_eq!((place.origin.x, place.size.height), (-1522.0, 500.0));
    }
}
