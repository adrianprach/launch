//! Tab titles of another app's windows, through the Accessibility API.
//!
//! Used to find a browser's YouTube Music tab. Only the window chrome is walked: web page
//! content (`AXWebArea`) is skipped, and the walk stops after a fixed number of elements, so a
//! call costs a few hundred cross-process messages at most. Needs Launch to be trusted for
//! Accessibility (it already is for pasting); untrusted, every call returns nothing.

use std::ptr::NonNull;

use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement};
use objc2_core_foundation::{CFArray, CFRetained, CFString, CFType};

/// Elements visited per call at most.
const MAX_NODES: usize = 3000;
/// How deep below a window the walk goes.
const MAX_DEPTH: usize = 40;
/// Seconds to wait for the app to answer one request.
const MESSAGING_TIMEOUT: f32 = 0.5;

pub(crate) fn trusted() -> bool {
    // SAFETY: AXIsProcessTrusted takes no arguments and only reads this process's TCC state.
    #[allow(unsafe_code)]
    unsafe {
        AXIsProcessTrusted()
    }
}

/// The value of `attribute` on `element`, if it has one.
fn attribute(element: &AXUIElement, attribute: &str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_str(attribute);
    let mut out: *const CFType = std::ptr::null();
    // SAFETY: `out` is a valid, writable pointer for the duration of the call. On success it
    // holds a +1 (Copy rule) reference, which `from_raw` below takes ownership of.
    #[allow(unsafe_code)]
    let err = unsafe { element.copy_attribute_value(&name, NonNull::from(&mut out)) };
    if err != AXError::Success {
        return None;
    }
    let ptr = NonNull::new(out.cast_mut())?;
    // SAFETY: a non-null value from a successful Copy call is an owned, retained CFType.
    #[allow(unsafe_code)]
    Some(unsafe { CFRetained::from_raw(ptr) })
}

fn string(element: &AXUIElement, name: &str) -> Option<String> {
    attribute(element, name)?
        .downcast::<CFString>()
        .ok()
        .map(|s| s.to_string())
}

/// The elements in an array-valued attribute (`AXWindows`, `AXChildren`).
fn elements(element: &AXUIElement, name: &str) -> Vec<CFRetained<AXUIElement>> {
    let Some(array) = attribute(element, name).and_then(|v| v.downcast::<CFArray>().ok()) else {
        return Vec::new();
    };
    // SAFETY: an Accessibility array attribute holds CF objects; treating its items as
    // `CFType` only lets us retain them and check their type before use.
    #[allow(unsafe_code)]
    let array = unsafe { array.cast_unchecked::<CFType>() };
    (0..array.len())
        .filter_map(|i| array.get(i))
        .filter_map(|item| item.downcast::<AXUIElement>().ok())
        .collect()
}

/// Titles of the tab buttons in the windows of process `pid`, in tree order. Firefox-based
/// browsers build their accessibility tree lazily, the first time anyone asks, so until then
/// this falls back to the window titles (each window's active tab).
pub(crate) fn tab_titles(pid: i32) -> Vec<String> {
    if !trusted() {
        return Vec::new();
    }
    // SAFETY: AXUIElementCreateApplication accepts any pid; for a pid that isn't running the
    // element simply answers every request with an error.
    #[allow(unsafe_code)]
    let app = unsafe { AXUIElement::new_application(pid) };
    // SAFETY: plain setter on a valid element.
    #[allow(unsafe_code)]
    let _ = unsafe { app.set_messaging_timeout(MESSAGING_TIMEOUT) };

    let windows = elements(&app, "AXWindows");
    let window_titles: Vec<String> = windows
        .iter()
        .filter_map(|w| string(w, "AXTitle"))
        .filter(|t| !t.is_empty())
        .collect();
    let mut titles = Vec::new();
    let mut stack: Vec<(CFRetained<AXUIElement>, usize)> =
        windows.into_iter().rev().map(|w| (w, 0)).collect();
    let mut visited = 0;
    while let Some((element, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES {
            break;
        }
        let role = string(&element, "AXRole").unwrap_or_default();
        if role == "AXWebArea" {
            continue;
        }
        let tab = role == "AXRadioButton"
            || string(&element, "AXSubrole").is_some_and(|s| s == "AXTabButton");
        if tab {
            if let Some(title) = string(&element, "AXTitle").filter(|t| !t.is_empty()) {
                titles.push(title);
            }
            continue;
        }
        if depth < MAX_DEPTH {
            let children = elements(&element, "AXChildren");
            stack.extend(children.into_iter().rev().map(|c| (c, depth + 1)));
        }
    }
    if titles.is_empty() {
        window_titles
    } else {
        titles
    }
}
