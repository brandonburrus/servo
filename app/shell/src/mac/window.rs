//! What only macOS has about the windows.

use crate::look::{MAIN, SETTINGS, SETTINGS_TITLE, TITLE};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSToolbar, NSWindow, NSWindowAnimationBehavior, NSWindowStyleMask,
    NSWindowToolbarStyle,
};
use objc2_foundation::NSString;
use tauri::{
    AppHandle, Emitter, LogicalPosition, TitleBarStyle, WebviewWindow, WebviewWindowBuilder, Wry,
};

/// Where the canvas has the first window button: 32 from the left edge of the window to its middle, and 30
/// from the top. Tauri measures from elsewhere, and a toolbar moves that by 24 (measured on macOS 26.6).
const BUTTONS: LogicalPosition<f64> = LogicalPosition { x: 25.0, y: 56.0 };

/// The page has no tab to close, so its window goes.
#[tauri::command]
pub async fn close_window(window: WebviewWindow) -> Result<(), String> {
    window.close().map_err(|error| error.to_string())
}

/// A window without a title bar of its own, under the buttons of macOS.
pub fn dressed<'a>(
    window: WebviewWindowBuilder<'a, Wry, AppHandle>,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    window
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(BUTTONS)
}

/// The window of the settings was made.
pub fn settings_made(app: &AppHandle) -> tauri::Result<()> {
    // macOS would have it grow for a fifth of a second.
    if let Some(window) = native(SETTINGS) {
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    }
    corners(app)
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

/// Put the main window on the screen for the first time. WebKit paints nothing while a window is hidden, so it is
/// faint until [`reveal`].
pub fn appears(window: &WebviewWindow) -> tauri::Result<()> {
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
