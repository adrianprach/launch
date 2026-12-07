//! The macOS dictionary (signed off in WS "Dictionary"): `DCSCopyTextDefinition` from
//! CoreServices' Dictionary Services, the public call behind Look Up. It searches the
//! dictionaries the user has turned on in Dictionary.app and returns the entry as plain text.
//! Read-only and offline (the dictionaries are on disk), safe from any thread, no retained
//! state.

use objc2_core_foundation::{CFRange, CFString};
use objc2_core_services::DCSCopyTextDefinition;

/// Longest term passed to Dictionary Services, in UTF-16 units.
const MAX_TERM_UTF16: usize = 256;

pub(crate) fn define(term: &str) -> Option<String> {
    let term = term.trim();
    let len = term.encode_utf16().count();
    if len == 0 || len > MAX_TERM_UTF16 {
        return None;
    }
    let text = CFString::from_str(term);
    let range = CFRange {
        location: 0,
        length: len as isize,
    };
    // SAFETY: `text` is a live `CFString` of exactly `len` UTF-16 units, so `range` lies inside
    // it; a null dictionary means "the user's active dictionaries". The call returns a +1
    // retained string (or null), which the binding wraps in `CFRetained`.
    #[allow(unsafe_code)]
    let definition = unsafe { DCSCopyTextDefinition(None, &text, range) }?;
    let definition = definition.to_string();
    (!definition.trim().is_empty()).then_some(definition)
}
