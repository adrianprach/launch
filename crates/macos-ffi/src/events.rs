//! Calendar events via EventKit (signed off: My Schedule / Raycast-style agenda).
//!
//! Read-only: authorization status, a one-shot access request, and fetching events in a
//! date range from the calendars the user has enabled. No create/edit/delete. Safe from any
//! thread once access is granted; the access prompt itself is asynchronous.

use std::sync::Mutex;

use block2::RcBlock;
use objc2::available;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_app_kit::{NSColor, NSColorSpace};
use objc2_event_kit::{EKAuthorizationStatus, EKCalendarItem, EKEntityType, EKEvent, EKEventStore};
use objc2_foundation::{NSDate, NSError};

use crate::{CalendarAccess, CalendarEvent};

fn new_store() -> Retained<EKEventStore> {
    // SAFETY: `EKEventStore::init` returns a +1 retained store. A fresh store per call is
    // fine for read-only queries (we do not observe `EKEventStoreChangedNotification`).
    #[allow(unsafe_code)]
    unsafe {
        EKEventStore::new()
    }
}

pub(crate) fn access() -> CalendarAccess {
    // SAFETY: class method; `EKEntityType::Event` is a valid entity type.
    #[allow(unsafe_code)]
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    match status {
        EKAuthorizationStatus::NotDetermined => CalendarAccess::NotDetermined,
        EKAuthorizationStatus::Restricted => CalendarAccess::Restricted,
        EKAuthorizationStatus::Denied => CalendarAccess::Denied,
        EKAuthorizationStatus::WriteOnly => CalendarAccess::WriteOnly,
        EKAuthorizationStatus::FullAccess => CalendarAccess::Full,
        other => {
            if other.0 == EKAuthorizationStatus::FullAccess.0 {
                CalendarAccess::Full
            } else {
                CalendarAccess::Denied
            }
        }
    }
}

/// Asks for Calendar access if needed. `on_done(true)` when the user grants full read access.
/// The completion may run on a background queue.
pub(crate) fn request_access(on_done: impl FnOnce(bool) + Send + 'static) {
    match access() {
        CalendarAccess::Full => {
            on_done(true);
            return;
        }
        CalendarAccess::Denied | CalendarAccess::Restricted | CalendarAccess::WriteOnly => {
            on_done(false);
            return;
        }
        CalendarAccess::NotDetermined => {}
    }

    let store = new_store();
    let store_for_block = store.clone();
    let on_done = Mutex::new(Some(on_done));
    let block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
        // Keep the store alive until the prompt finishes (Apple ties the request to it).
        let _store = &store_for_block;
        let ok = granted.as_bool() && matches!(access(), CalendarAccess::Full);
        if let Ok(mut slot) = on_done.lock()
            && let Some(cb) = slot.take()
        {
            cb(ok);
        }
    });

    // SAFETY: `block` is a valid completion handler; EventKit copies it during the call for
    // the async reply. Pre-macOS 14 uses the deprecated entity-type request.
    #[allow(unsafe_code, deprecated)]
    unsafe {
        let ptr = RcBlock::as_ptr(&block);
        if available!(macos = 14.0) {
            store.requestFullAccessToEventsWithCompletion(ptr);
        } else {
            store.requestAccessToEntityType_completion(EKEntityType::Event, ptr);
        }
    }
    // EventKit has copied the block; dropping our retain is fine. The store lives in the block.
    drop(block);
}

/// Events overlapping `[start_unix, end_unix)` from every calendar, unordered.
/// Empty when access is missing or the range is empty. Safe from any thread.
pub(crate) fn events(start_unix: i64, end_unix: i64) -> Vec<CalendarEvent> {
    if end_unix <= start_unix || !matches!(access(), CalendarAccess::Full) {
        return Vec::new();
    }
    let store = new_store();
    let start = NSDate::dateWithTimeIntervalSince1970(start_unix as f64);
    let end = NSDate::dateWithTimeIntervalSince1970(end_unix as f64);

    // SAFETY: dates are valid `NSDate`s; `calendars: None` means all event calendars. The
    // returned array holds retained `EKEvent`s for this call.
    #[allow(unsafe_code)]
    let raw = unsafe {
        let predicate = store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None);
        store.eventsMatchingPredicate(&predicate)
    };

    let mut out = Vec::with_capacity(raw.count());
    for event in raw.iter() {
        if let Some(parsed) = parse_event(&event) {
            out.push(parsed);
        }
    }
    out
}

fn parse_event(event: &EKEvent) -> Option<CalendarEvent> {
    // SAFETY: `event` is a live `EKEvent` from `eventsMatchingPredicate`.
    #[allow(unsafe_code)]
    unsafe {
        let id = event.eventIdentifier()?.to_string();
        let title = EKCalendarItem::title(event).to_string();
        let start = event.startDate();
        let end = event.endDate();
        let all_day = event.isAllDay();
        let calendar = EKCalendarItem::calendar(event);
        let calendar_name = calendar
            .as_ref()
            .map(|c| c.title().to_string())
            .unwrap_or_default();
        let color_rgba = calendar
            .as_ref()
            .map(|c| rgba_from_nscolor(&c.color()))
            .unwrap_or([0.4, 0.55, 0.95, 1.0]);
        let location = EKCalendarItem::location(event)
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty());
        let url = EKCalendarItem::URL(event).and_then(|u| {
            let s = u.absoluteString()?.to_string();
            (!s.is_empty()).then_some(s)
        });
        Some(CalendarEvent {
            id,
            title: if title.trim().is_empty() {
                "Untitled".to_owned()
            } else {
                title
            },
            start_unix: start.timeIntervalSince1970() as i64,
            end_unix: end.timeIntervalSince1970() as i64,
            all_day,
            calendar_name,
            color_rgba,
            location,
            url,
        })
    }
}

fn rgba_from_nscolor(color: &NSColor) -> [f32; 4] {
    let space = NSColorSpace::sRGBColorSpace();
    let Some(converted) = color.colorUsingColorSpace(&space) else {
        return [0.4, 0.55, 0.95, 1.0];
    };
    [
        converted.redComponent() as f32,
        converted.greenComponent() as f32,
        converted.blueComponent() as f32,
        converted.alphaComponent() as f32,
    ]
}
