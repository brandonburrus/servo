//! A file that is dragged out of the window, as from the Finder.

use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, ProtocolObject},
};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSImage, NSStringDrawing, NSWindow, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSFileManager, NSObjectProtocol, NSPoint, NSProcessInfo, NSRect, NSSize,
    NSString, NSURL,
};
use std::cell::OnceCell;

/// What is drawn under the pointer: an icon and the name, with this much around them.
const AROUND: f64 = 8.0;
const ICON: f64 = 16.0;
const HEIGHT: f64 = 28.0;
const TEXT: f64 = 13.0;

thread_local! {
    // It has to outlive each drag.
    static SOURCE: OnceCell<Retained<Source>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject may be subclassed, and this class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ServoDragSource"]
    struct Source;

    // SAFETY: NSObjectProtocol asks for nothing.
    unsafe impl NSObjectProtocol for Source {}

    // SAFETY: the method has the signature of the protocol.
    unsafe impl NSDraggingSource for Source {
        /// The file stays where it is, wherever it is dropped.
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn allows(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

/// Go on with the drag that began in `window` as one of the file at `path`. Nothing happens when the button of
/// the mouse is up again.
pub fn drag(main: MainThreadMarker, window: &NSWindow, path: &str) {
    let Some(view) = window.contentView() else {
        return;
    };
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        return;
    }
    let at = window.mouseLocationOutsideOfEventStream();
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDragged,
        at,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    );
    let Some(event) = event else {
        return;
    };
    let path = NSString::from_str(path);
    let file = NSURL::fileURLWithPath(&path);
    let image = drawn(&path);
    let item = NSDraggingItem::initWithPasteboardWriter(
        NSDraggingItem::alloc(),
        ProtocolObject::from_ref(&*file),
    );
    let size = image.size();
    let at = view.convertPoint_fromView(at, None);
    let frame = NSRect::new(NSPoint::new(at.x + 6.0, at.y - size.height / 2.0), size);
    // SAFETY: an image is one of the things that it draws.
    unsafe { item.setDraggingFrame_contents(frame, Some(&image)) };
    SOURCE.with(|source| {
        let source = source.get_or_init(|| {
            // SAFETY: `init` of NSObject takes nothing and answers the object.
            unsafe { msg_send![super(Source::alloc(main).set_ivars(())), init] }
        });
        view.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&[item]),
            &event,
            ProtocolObject::from_ref(&**source),
        );
    });
}

/// The icon and the name of the file, on a ground that can be read over any window.
// What takes its place needs a block, which `lockFocus` does without.
#[allow(deprecated)]
fn drawn(path: &NSString) -> Retained<NSImage> {
    let name = NSFileManager::defaultManager().displayNameAtPath(path);
    let font = NSFont::systemFontOfSize(TEXT);
    let color = NSColor::labelColor();
    // SAFETY: both names are constants of AppKit, and each has a value of the kind that it wants.
    let look = unsafe {
        NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[&*font, &*color],
        )
    };
    // SAFETY: as above.
    let text = unsafe { name.sizeWithAttributes(Some(&look)) };
    let width = AROUND + ICON + AROUND + text.width.ceil() + AROUND;
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(width, HEIGHT));
    image.lockFocus();
    NSColor::windowBackgroundColor().setFill();
    let all = NSRect::new(NSPoint::ZERO, NSSize::new(width, HEIGHT));
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(all, AROUND, AROUND).fill();
    let icon = NSWorkspace::sharedWorkspace().iconForFile(path);
    icon.drawInRect(NSRect::new(
        NSPoint::new(AROUND, (HEIGHT - ICON) / 2.0),
        NSSize::new(ICON, ICON),
    ));
    let at = NSPoint::new(AROUND + ICON + AROUND, (HEIGHT - text.height) / 2.0);
    // SAFETY: as above.
    unsafe { name.drawAtPoint_withAttributes(at, Some(&look)) };
    image.unlockFocus();
    image
}
