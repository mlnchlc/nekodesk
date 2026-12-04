//! Double-clicking the title bar. macOS can miss it in a window whose title bar shows no title,
//! notably when set to Fill, so nekodesk watches for it too: if a double-click on the title bar left
//! the window as it was, it does what System Settings › Desktop & Dock asks, a moment later.

use std::{ffi::c_void, ptr::NonNull, thread, time::Duration};

use block2::RcBlock;
use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::{NSColorSpace, NSEvent, NSEventMask, NSWindow, NSWindowTitleVisibility};
use objc2_foundation::{NSString, NSUserDefaults};
use tauri::{AppHandle, Manager, WebviewWindow};

/// Long enough for macOS's own zoom or fill to have moved the window.
const SETTLE: Duration = Duration::from_millis(700);
/// The close, minimise and zoom buttons, which take their own clicks.
const BUTTONS_WIDTH: f64 = 80.0;

/// Where the window is and how big, to see whether anything happened.
type Frame = Option<(i32, i32, u32, u32)>;

fn frame(window: &WebviewWindow) -> Frame {
    let at = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    Some((at.x, at.y, size.width, size.height))
}

pub fn watch(app: &AppHandle, label: &'static str) {
    let app = app.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit hands the monitor a live event.
        let ev = unsafe { event.as_ref() };
        if let Some(window) = double_click_on_title_bar(&app, label, ev) {
            let before = frame(&window);
            let app = app.clone();
            thread::spawn(move || {
                thread::sleep(SETTLE);
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || act_if_unmoved(&handle, label, before));
            });
        }
        event.as_ptr()
    });
    // SAFETY: the handler returns the event it was given, which is a valid pointer.
    let monitor =
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseUp, &handler) };
    // for as long as the app runs
    std::mem::forget(monitor);
}

fn double_click_on_title_bar(app: &AppHandle, label: &str, ev: &NSEvent) -> Option<WebviewWindow> {
    let mtm = MainThreadMarker::new()?;
    if ev.clickCount() != 2 {
        return None;
    }
    let ns_window = ev.window(mtm)?;
    let window = app.get_webview_window(label)?;
    if Retained::as_ptr(&ns_window) as *mut c_void != window.ns_window().ok()? {
        return None;
    }
    // window coordinates start at the bottom; the title bar is above the content
    let at = ev.locationInWindow();
    let content = ns_window.contentLayoutRect();
    let on_title_bar = at.y >= content.origin.y + content.size.height && at.x > BUTTONS_WIDTH;
    on_title_bar.then_some(window)
}

fn act_if_unmoved(app: &AppHandle, label: &str, before: Frame) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let busy = window.is_fullscreen().unwrap_or(true) || window.is_minimized().unwrap_or(true);
    if busy || before.is_none() || frame(&window) != before {
        return;
    }
    let result = match double_click_action().as_deref() {
        Some("Minimize") => window.minimize(),
        Some("None") => Ok(()),
        // Fill, Zoom ("Maximize") or never set
        _ if window.is_maximized().unwrap_or(false) => window.unmaximize(),
        _ => window.maximize(),
    };
    crate::log::line(format!(
        "title bar: double-click left the window as it was; nekodesk acted for it: {result:?}"
    ));
}

/// What AppKit has for the window's title bar, for the log.
pub fn describe(window: &WebviewWindow) -> String {
    let Ok(ptr) = window.ns_window() else {
        return "no window".into();
    };
    if MainThreadMarker::new().is_none() {
        return "(not on the main thread)".into();
    }
    // SAFETY: Tauri's pointer to the window's NSWindow, which lives as long as `window`.
    let ns: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
    let bg = ns
        .backgroundColor()
        .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
        .map(|c| {
            let v = |x: f64| (x * 255.0).round();
            format!(
                "rgba({}, {}, {}, {:.2})",
                v(c.redComponent()),
                v(c.greenComponent()),
                v(c.blueComponent()),
                c.alphaComponent()
            )
        })
        .unwrap_or_else(|| "not an sRGB colour".into());
    format!(
        "window background {bg}, title bar transparent: {}, title hidden: {}, double-click setting: {}",
        ns.titlebarAppearsTransparent(),
        ns.titleVisibility().0 == NSWindowTitleVisibility::Hidden.0,
        double_click_action().unwrap_or_else(|| "(not set)".into()),
    )
}

/// The system setting for a title bar double-click.
fn double_click_action() -> Option<String> {
    let key = NSString::from_str("AppleActionOnDoubleClick");
    let value = NSUserDefaults::standardUserDefaults().stringForKey(&key)?;
    Some(value.to_string())
}
