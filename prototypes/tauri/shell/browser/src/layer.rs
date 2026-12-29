//! The view that Chromium draws in, right under the page, and who gets the pointer.
//!
//! The page covers the whole window, so AppKit would give it every click. `hitTest:` of the page says
//! "not me" over the opening, and AppKit goes on to the view below. While the page has a menu or a
//! dialog open it keeps everything, as a click beside a menu closes it.

use objc2::{
    MainThreadMarker, MainThreadOnly, Message, ffi, msg_send,
    rc::Retained,
    runtime::{AnyClass, Imp, Sel},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSEvent, NSView, NSWindowOrderingMode,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};
use objc2_quartz_core::CACornerMask;
use std::{
    cell::{Cell, RefCell},
    sync::OnceLock,
};

/// Where the opening is, in the page's own measure from its top left.
#[derive(Clone, Copy)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub is_shown: bool,
    /// The page has something open that takes every click.
    pub is_covered: bool,
}

struct Under {
    view: Retained<NSView>,
    page: Retained<NSView>,
}

/// What Tauri's web view inherits from. It is kept, because the class of the page itself changes when
/// something observes it.
static ABOVE: OnceLock<&AnyClass> = OnceLock::new();

thread_local! {
    static UNDER: RefCell<Option<Under>> = const { RefCell::new(None) };
    static IS_COVERED: Cell<bool> = const { Cell::new(false) };
}

/// The web view of the app's one window.
pub fn page(main: MainThreadMarker) -> Option<Retained<NSView>> {
    fn find(view: Retained<NSView>, class: &AnyClass) -> Option<Retained<NSView>> {
        if view.isKindOfClass(class) {
            return Some(view);
        }
        view.subviews().into_iter().find_map(|it| find(it, class))
    }
    let class = AnyClass::get(c"WKWebView")?;
    let windows = NSApplication::sharedApplication(main).windows();
    windows
        .into_iter()
        .find_map(|it| find(it.contentView()?, class))
}

pub fn put_under(page: &NSView, main: MainThreadMarker) -> Result<Retained<NSView>, String> {
    if let Some(view) = UNDER.with_borrow(|it| it.as_ref().map(|it| it.view.clone())) {
        return Ok(view);
    }
    // SAFETY: the page is in a window.
    let above = unsafe { page.superview() }.ok_or("The page is in no window")?;
    // Chromium wants a size to start with.
    let size = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(640.0, 480.0));
    let view = NSView::initWithFrame(NSView::alloc(main), size);
    view.setWantsLayer(true);
    view.setHidden(true);
    if let Some(layer) = view.layer() {
        layer.setMasksToBounds(true);
    }
    // The panel keeps to the right side, so the view moves with the window before the page has even
    // heard of the new size.
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    above.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(page));
    let_through(page);
    UNDER.set(Some(Under {
        view: view.clone(),
        page: page.retain(),
    }));
    Ok(view)
}

pub fn place(at: Place, _: MainThreadMarker) {
    IS_COVERED.set(at.is_covered);
    UNDER.with_borrow(|it| {
        let Some(Under { view, page }) = it else {
            return;
        };
        let own = NSRect::new(NSPoint::new(at.x, at.y), NSSize::new(at.width, at.height));
        // SAFETY: both are in the same window.
        let frame = page.convertRect_toView(own, unsafe { page.superview() }.as_deref());
        if view.frame() != frame && at.width > 0.0 {
            view.setFrame(frame);
        }
        if let Some(layer) = view.layer() {
            layer.setCornerRadius(at.radius);
            // The bar is above it, so only the lower ones are round.
            layer.setMaskedCorners(
                CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMaxXMinYCorner,
            );
        }
        view.setHidden(!at.is_shown);
    });
}

/// Whether a point of the window's content belongs to the browser.
fn is_through(point: NSPoint) -> bool {
    !IS_COVERED.get()
        && UNDER.with_borrow(|it| {
            it.as_ref().is_some_and(|it| {
                let at = it.view.frame();
                !it.view.isHidden()
                    && (at.origin.x..at.origin.x + at.size.width).contains(&point.x)
                    && (at.origin.y..at.origin.y + at.size.height).contains(&point.y)
            })
        })
}

unsafe extern "C-unwind" fn hit_test(own: &NSView, _: Sel, point: NSPoint) -> *mut NSView {
    if is_through(point) {
        return std::ptr::null_mut();
    }
    // SAFETY: the class above has this method, as every view does.
    unsafe { msg_send![super(own, above()), hitTest: point] }
}

/// The page hears of every movement in its window, also over the browser, and would set the pointer's
/// shape there.
unsafe extern "C-unwind" fn mouse_moved(own: &NSView, _: Sel, event: &NSEvent) {
    // SAFETY: as in `hit_test`.
    unsafe {
        let point = own
            .superview()
            .map(|it| it.convertPoint_fromView(event.locationInWindow(), None));
        if !point.is_some_and(is_through) {
            let _: () = msg_send![super(own, above()), mouseMoved: event];
        }
    }
}

fn above() -> &'static AnyClass {
    ABOVE.get().expect("it is set before the methods are added")
}

fn let_through(page: &NSView) {
    // SAFETY: every object answers with the class it was made as, which has neither method. The functions have the arguments that AppKit gives these methods.
    unsafe {
        let own: &'static AnyClass = msg_send![page, class];
        let _ = ABOVE.set(own.superclass().expect("a web view is a view"));
        let class = std::ptr::from_ref(own).cast_mut();
        let hit: Imp = std::mem::transmute(
            hit_test as unsafe extern "C-unwind" fn(&'static NSView, Sel, NSPoint) -> *mut NSView,
        );
        let moved: Imp = std::mem::transmute(
            mouse_moved as unsafe extern "C-unwind" fn(&'static NSView, Sel, &'static NSEvent),
        );
        ffi::class_addMethod(class, sel!(hitTest:), hit, c"@@:{CGPoint=dd}".as_ptr());
        ffi::class_addMethod(class, sel!(mouseMoved:), moved, c"v@:@".as_ptr());
    }
}
