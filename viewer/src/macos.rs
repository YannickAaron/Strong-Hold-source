//! The macOS menu bar (replaces winit's default app menu) and the quit question as a window sheet. Items AppKit does
//! itself (Hide, Minimize, Full Screen, ...) go to the responder chain; the game's items queue a `Cmd` that
//! ux.rs takes in about_to_wait, so nothing runs inside winit's event handler (no re-entrancy).

use std::{cell::RefCell, sync::Mutex};
use objc2::{declare_class, msg_send_id, mutability, rc::Retained, runtime::{AnyObject, Sel}, sel, ClassType, DeclaredClass};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu, NSMenuItem, NSModalResponse, NSView, NSWindow};
use objc2_foundation::{MainThreadMarker, NSObject, NSString};

use crate::ux::Cmd;
const CMDS: &[Cmd] = &[Cmd::Quit, Cmd::Save, Cmd::Load, Cmd::Options, Cmd::Shortcuts, Cmd::UiBigger, Cmd::UiSmaller, Cmd::UiReset,
    Cmd::PauseInBackground, Cmd::QuitYes, Cmd::QuitNo, Cmd::FullScreen, Cmd::TrackpadPan, Cmd::InputLog, Cmd::MarkInput, Cmd::ShowInputLog, Cmd::Report];

static PENDING: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
/// The check-mark items in Game, View and Help.
#[derive(Clone, Copy)]
pub enum Check { PauseBg, TrackpadPan, InputLog }
thread_local! { static CHECK_ITEMS: RefCell<[Option<Retained<NSMenuItem>>; 3]> = const { RefCell::new([None, None, None]) }; }

fn push(c: Cmd) { PENDING.lock().unwrap().push(c); }
pub fn report() { push(Cmd::Report); }
/// The commands queued since the last call (main thread, about_to_wait).
pub fn take() -> Vec<Cmd> { std::mem::take(&mut *PENDING.lock().unwrap()) }

declare_class!(
    struct Target;
    unsafe impl ClassType for Target {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "ShcMenuTarget";
    }
    impl DeclaredClass for Target {}
    unsafe impl Target {
        #[method(shcMenu:)]
        fn shc_menu(&self, sender: &NSMenuItem) {
            if let Some(&c) = CMDS.get(unsafe { sender.tag() } as usize) { push(c) }
        }
    }
);

const CMD: NSEventModifierFlags = NSEventModifierFlags::NSEventModifierFlagCommand;

/// Our menu bar: app menu (About, Settings… ⌘,, Services, Hide, Quit ⌘Q), Game (Save ⌘S, Load… ⌘O, Pause in
/// Background), View (Toggle Full Screen ⌃⌘F, UI size ⌘= / ⌘- / ⌘0, Keyboard Shortcuts ⌘/), Window (Minimize ⌘M, Zoom,
/// Bring All to Front). `pause_bg` / `trackpad_pan` = the check marks' start state.
pub fn install_menu(pause_bg: bool, trackpad_pan: bool) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    NSWindow::setAllowsAutomaticWindowTabbing(false, mtm); // one game window: no Show Tab Bar items in View
    let target: Retained<Target> = unsafe { msg_send_id![Target::class(), new] };
    let target: &'static Target = Box::leak(Box::new(target)); // menu items hold their target weakly
    let name = "Strong Hold"; // = bundle.sh's CFBundleName (the process itself is shc-viewer)
    let item = |menu: &NSMenu, title: &str, action: Option<Sel>, key: &str, mods: NSEventModifierFlags, cmd: Option<Cmd>| {
        let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), &NSString::from_str(title), action, &NSString::from_str(key)) };
        it.setKeyEquivalentModifierMask(mods);
        if let Some(c) = cmd {
            unsafe {
                it.setAction(Some(sel!(shcMenu:)));
                it.setTarget(Some(target as &AnyObject));
                it.setTag(CMDS.iter().position(|&x| x == c).unwrap() as isize);
            }
        }
        menu.addItem(&it);
        it
    };
    let sep = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(mtm));
    let submenu = |bar: &NSMenu, title: &str| {
        let m = unsafe { NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title)) };
        let top = NSMenuItem::new(mtm);
        top.setSubmenu(Some(&m));
        bar.addItem(&top);
        m
    };
    let bar = NSMenu::new(mtm);
    let none = NSEventModifierFlags::empty();

    let a = submenu(&bar, "");
    item(&a, &format!("About {name}"), Some(sel!(orderFrontStandardAboutPanel:)), "", CMD, None);
    sep(&a);
    item(&a, "Settings…", None, ",", CMD, Some(Cmd::Options));
    sep(&a);
    let services = NSMenu::new(mtm);
    item(&a, "Services", None, "", none, None).setSubmenu(Some(&services));
    sep(&a);
    item(&a, &format!("Hide {name}"), Some(sel!(hide:)), "h", CMD, None);
    item(&a, "Hide Others", Some(sel!(hideOtherApplications:)), "h", CMD | NSEventModifierFlags::NSEventModifierFlagOption, None);
    item(&a, "Show All", Some(sel!(unhideAllApplications:)), "", CMD, None);
    sep(&a);
    item(&a, &format!("Quit {name}"), None, "q", CMD, Some(Cmd::Quit));

    let g = submenu(&bar, "Game");
    item(&g, "Save Game", None, "s", CMD, Some(Cmd::Save));
    item(&g, "Load Game…", None, "o", CMD, Some(Cmd::Load));
    sep(&g);
    let p = item(&g, "Pause in Background", None, "", CMD, Some(Cmd::PauseInBackground));
    unsafe { p.setState(if pause_bg { NSControlStateValueOn } else { NSControlStateValueOff }) };
    CHECK_ITEMS.with(|c| c.borrow_mut()[Check::PauseBg as usize] = Some(p));

    let v = submenu(&bar, "View");
    // main.rs set_windowed: native full screen (its own Space), back to an 80 % window
    item(&v, "Toggle Full Screen", None, "f", CMD | NSEventModifierFlags::NSEventModifierFlagControl, Some(Cmd::FullScreen));
    sep(&v);
    item(&v, "Bigger UI", None, "+", CMD, Some(Cmd::UiBigger));
    let eq = item(&v, "Bigger UI", None, "=", CMD, Some(Cmd::UiBigger)); // ⌘= without Shift on US layouts
    unsafe { eq.setHidden(true); eq.setAllowsKeyEquivalentWhenHidden(true); }
    item(&v, "Smaller UI", None, "-", CMD, Some(Cmd::UiSmaller));
    item(&v, "Actual Size UI", None, "0", CMD, Some(Cmd::UiReset));
    sep(&v);
    // off: a two-finger scroll (Magic Mouse too) steps the zoom like the original's wheel (gestures::pans)
    let t = item(&v, "Trackpad Scrolling Pans", None, "", CMD, Some(Cmd::TrackpadPan));
    unsafe { t.setState(if trackpad_pan { NSControlStateValueOn } else { NSControlStateValueOff }) };
    CHECK_ITEMS.with(|c| c.borrow_mut()[Check::TrackpadPan as usize] = Some(t));
    sep(&v);
    item(&v, "Keyboard Shortcuts", None, "/", CMD, Some(Cmd::Shortcuts));

    let w = submenu(&bar, "Window");
    item(&w, "Minimize", Some(sel!(performMiniaturize:)), "m", CMD, None);
    item(&w, "Zoom", Some(sel!(performZoom:)), "", CMD, None);
    sep(&w);
    item(&w, "Bring All to Front", Some(sel!(arrangeInFront:)), "", CMD, None);

    let h = submenu(&bar, "Help");
    item(&h, "Keyboard Shortcuts (F1)", None, "", CMD, Some(Cmd::Shortcuts));
    sep(&h);
    let shift = CMD | NSEventModifierFlags::NSEventModifierFlagShift;
    item(&h, "Report a Problem…", None, "r", shift, Some(Cmd::Report));
    let log = item(&h, "Record Diagnostics", None, "i", shift, Some(Cmd::InputLog));
    CHECK_ITEMS.with(|c| c.borrow_mut()[Check::InputLog as usize] = Some(log));
    item(&h, "Mark Problem", None, "b", shift, Some(Cmd::MarkInput));
    item(&h, "Show Latest Diagnostic Log", None, "", none, Some(Cmd::ShowInputLog));

    app.setMainMenu(Some(&bar));
    unsafe {
        app.setServicesMenu(Some(&services));
        app.setWindowsMenu(Some(&w));
        app.setHelpMenu(Some(&h));
    }
}

/// NSApp.presentationOptions as bits (SHC_TRACE `P` lines: does AppKit keep ours after a transition?).
pub fn presentation_bits() -> usize {
    MainThreadMarker::new().map_or(0, |mtm| NSApplication::sharedApplication(mtm).presentationOptions().bits())
}

fn game_view(window: &winit::window::Window) -> Option<&NSView> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(h) = window.window_handle().ok()?.as_raw() else { return None };
    Some(unsafe { h.ns_view.cast().as_ref() })
}

/// Sample the current pointer independently of queued winit events, in the same flipped view coordinates.
/// Only used in the foreground. Clip to the view (plus one point to indicate which side it left).
pub fn pointer(window: &winit::window::Window) -> Option<([f32; 2], usize)> {
    let view = game_view(window)?;
    let win = view.window()?;
    if !win.isKeyWindow() { return None; }
    let p = view.convertPoint_fromView(unsafe { win.mouseLocationOutsideOfEventStream() }, None);
    let s = view.bounds().size;
    Some(([p.x.clamp(-1., s.width + 1.) as f32, p.y.clamp(-1., s.height + 1.) as f32],
        unsafe { objc2_app_kit::NSEvent::pressedMouseButtons() }))
}

thread_local! { static MOUSE_MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) }; }

/// Quartz's event source state can differ for reposted clicks. Keep just the
/// category; never query a process ID, device identifier or another window.
fn source_state(event: &objc2_app_kit::NSEvent) -> &'static str {
    use objc2::encode::{Encoding, RefEncode};
    #[repr(C)]
    struct CGEvent { _opaque: [u8; 0] }
    // NSEvent.CGEvent is a nullable, borrowed ^{__CGEvent=} in AppKit.
    unsafe impl RefEncode for CGEvent {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" { fn CGEventGetIntegerValueField(event: *const CGEvent, field: u32) -> i64; }
    // Read the event synchronously inside its autorelease pool.
    let cg: *mut CGEvent = unsafe { objc2::msg_send![event, CGEvent] };
    if cg.is_null() { return "unknown"; }
    const SOURCE_STATE_ID: u32 = 45; // kCGEventSourceStateID (CGEventTypes.h)
    match unsafe { CGEventGetIntegerValueField(cg, SOURCE_STATE_ID) } {
        -1 => "private", 0 => "session", 1 => "hid", _ => "unknown",
    }
}

#[test]
fn local_mouse_event_source() {
    use objc2_app_kit::{NSEvent, NSEventType};
    objc2::rc::autoreleasepool(|_| {
        // Construct, never post, a mouse event.
        let e = unsafe { NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseDown, objc2_foundation::NSPoint::new(0., 0.), NSEventModifierFlags::empty(), 1., 0, None, 1, 1, 1.) }.unwrap();
        assert_eq!(source_state(&e), "session");
    });
}

/// Observe only this window's mouse events before winit translates them. Always return the
/// original event. No global monitor, keyboard events or Accessibility permission.
pub fn monitor_mouse(window: &winit::window::Window) -> Option<()> {
    use objc2_app_kit::{NSEvent, NSEventMask as M, NSEventType as T};
    let view = game_view(window)?.retain();
    let mask = M::MouseMoved | M::LeftMouseDragged | M::LeftMouseDown | M::LeftMouseUp
        | M::RightMouseDown | M::RightMouseUp | M::RightMouseDragged | M::OtherMouseDown | M::OtherMouseUp | M::OtherMouseDragged;
    let previous = std::cell::Cell::new(None::<f64>);
    input_log!("mouse coalescing={} double_click_ms={:.1}", unsafe { NSEvent::isMouseCoalescingEnabled() },
        unsafe { NSEvent::doubleClickInterval() } * 1000.);
    let block = block2::RcBlock::new(move |ptr: std::ptr::NonNull<NSEvent>| {
        // AppKit runs local monitors on the main thread. The event is valid throughout this call.
        unsafe {
            let e = ptr.as_ref();
            if view.window().is_some_and(|w| w.windowNumber() == e.windowNumber()) {
                let kind = match e.r#type() {
                    T::LeftMouseDown => "down", T::LeftMouseUp => "up", T::LeftMouseDragged => "drag",
                    T::RightMouseDown => "right_down", T::RightMouseUp => "right_up", T::RightMouseDragged => "right_drag",
                    T::OtherMouseDown => "other_down", T::OtherMouseUp => "other_up", T::OtherMouseDragged => "other_drag",
                    _ => "move",
                };
                let p = view.convertPoint_fromView(e.locationInWindow(), None);
                let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut ts);
                let uptime = ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9;
                // Keep delivery order even when AppKit timestamps go backwards (e.g.
                // a buffered drag). Compare source spacing with the log's elapsed time.
                let stamp = e.timestamp();
                let gap = previous.replace(Some(stamp)).map(|last| ((stamp - last) * 1e6).round() as i64);
                let delta = if kind == "move" || kind.ends_with("drag") { (e.deltaX(), e.deltaY()) } else { (0., 0.) };
                input_log!("appkit {kind} {} {} delta={},{} age_ms={:.3} source_gap_us={gap:?} mask={}",
                    p.x, p.y, delta.0, delta.1, (uptime - stamp) * 1000., NSEvent::pressedMouseButtons());
                if kind.ends_with("down") || kind.ends_with("up") {
                    input_log!("appkit_button {kind} clicks={} pressure={:.3} source_state={}", e.clickCount(), e.pressure(), source_state(e));
                }
            }
        }
        ptr.as_ptr()
    });
    let token = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) }?;
    MOUSE_MONITOR.with(|m| *m.borrow_mut() = Some(token));
    Some(())
}

pub fn stop_monitor_mouse() {
    if let Some(token) = MOUSE_MONITOR.with(|m| m.borrow_mut().take()) {
        unsafe { objc2_app_kit::NSEvent::removeMonitor(&token) }
    }
}

/// Saving never contacts GitHub. Only the explicit draft button opens the browser.
pub fn report_sheet(window: &winit::window::Window, review: bool, has_log: bool) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(win) = game_view(window).and_then(|v| v.window()) else { return };
    let (title, info, primary, second) = if review && has_log {
        ("Share your diagnostic log",
         "Show the log in Finder to review it or send it privately.\n\nDraft GitHub Issue opens a public issue form with the game version, timing, event counts and problem marks. Drag the log from Finder into the form to attach it. Review everything before posting.",
         ("Show in Finder", Cmd::ShowInputLog), Some(("Draft GitHub Issue", Cmd::DraftIssue)))
    } else {
        ("Report a problem",
         "Record up to two minutes of gameplay, controls, performance and system details on this Mac. No screenshots, typed text or chat. Nothing is sent automatically.\n\nReproduce the problem. Press ⌘⇧B when it happens, then ⌘⇧I to finish. You can also return to this menu to finish.",
         ("Start Recording", Cmd::InputLog), has_log.then_some(("Use Latest Log", Cmd::ReviewLog)))
    };
    unsafe {
        if win.attachedSheet().is_some() { return; }
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(info));
        alert.addButtonWithTitle(&NSString::from_str(primary.0));
        if let Some((label, _)) = second { alert.addButtonWithTitle(&NSString::from_str(label)); }
        alert.addButtonWithTitle(&NSString::from_str(if review { "Done" } else { "Cancel" }));
        let done = block2::RcBlock::new(move |r: NSModalResponse| {
            if r == NSAlertFirstButtonReturn { push(primary.1); }
            else if r == NSAlertFirstButtonReturn + 1 { if let Some((_, cmd)) = second { push(cmd); } }
        });
        alert.beginSheetModalForWindow_completionHandler(&win, Some(&done));
    }
}

/// A check-mark item's state.
pub fn set_check(which: Check, on: bool) {
    CHECK_ITEMS.with(|c| if let Some(it) = &c.borrow()[which as usize] { unsafe { it.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff }) } });
}

/// "Quit while a game is running?" as a sheet on the game window; the answer arrives later as Cmd::QuitYes / QuitNo.
/// false = no window to attach it to (the caller quits).
pub fn ask_quit(window: &winit::window::Window) -> bool {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Some(mtm) = MainThreadMarker::new() else { return false };
    // the game window itself: keyWindow / mainWindow are nil while the app is in the background (⌘Q from the menu bar)
    let Ok(RawWindowHandle::AppKit(h)) = window.window_handle().map(|h| h.as_raw()) else { return false };
    let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
    let Some(win) = view.window() else { return false };
    unsafe {
        if win.isMiniaturized() { win.deminiaturize(None); }
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Quit the game?"));
        alert.setInformativeText(&NSString::from_str("The running game is lost unless you save it first (⌘S)."));
        alert.addButtonWithTitle(&NSString::from_str("Quit"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        let done = block2::RcBlock::new(|r: NSModalResponse| push(if r == NSAlertFirstButtonReturn { Cmd::QuitYes } else { Cmd::QuitNo }));
        alert.beginSheetModalForWindow_completionHandler(&win, Some(&done));
    }
    true
}
