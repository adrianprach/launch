//! Keeps the calculator's ECB currency rates current.
//!
//! The calculator reads only the rates saved in the data folder. When currency conversion is
//! on and the user types a conversion, [`FxRates::after_evaluate`] checks whether ECB should
//! have published newer rates since the saved ones (it publishes once per working day) and,
//! if so, downloads them off the UI thread. When the download fails the saved rates keep
//! working and the card says they're the last saved copy; it tries again after a while.

use std::path::Path;
use std::time::{Duration, Instant};

use jiff::ZonedDateTime;
use jiff::civil::Date;
use launch_search::currency::{self, RateTable};
use rune::{Latest, Waker};

/// How long to wait before trying again after a failed download.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(10 * 60);

type FetchResult = Result<(String, RateTable), String>;

#[derive(Default)]
pub(crate) struct FxRates {
    fetch: Latest<FetchResult>,
    /// Date of the saved rates, if any.
    saved: Option<Date>,
    loaded_cache: bool,
    in_flight: bool,
    /// The ECB publication a download already succeeded for. ECB skips holidays, so a
    /// download can succeed and still return older rates; this stops it asking again
    /// until the next working day.
    checked_for: Option<Date>,
    retry_after: Option<Instant>,
}

impl FxRates {
    pub(crate) fn set_waker(&self, waker: Waker) {
        self.fetch.set_waker(waker);
    }

    /// Applies the preference and, the first time it's on, loads the saved rates.
    pub(crate) fn sync_enabled(&mut self, enabled: bool, data_dir: &Path) {
        currency::set_enabled(enabled);
        if enabled && !self.loaded_cache {
            self.loaded_cache = true;
            if let Some(table) = currency::load_cached(data_dir) {
                self.saved = Some(table.date());
                currency::set_rates(table);
            }
        }
    }

    /// Call after evaluating a query. If the calculator met a currency and the saved rates
    /// are out of date, starts one background download. `allow_network` is false in
    /// headless runs and tests.
    pub(crate) fn after_evaluate(&mut self, now: &ZonedDateTime, allow_network: bool) {
        if !currency::take_wanted() || !allow_network || self.in_flight {
            return;
        }
        let expected = currency::latest_publication(now);
        let fresh = self.saved.is_some_and(|d| d >= expected);
        if fresh || self.checked_for == Some(expected) {
            return;
        }
        if self.retry_after.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.in_flight = true;
        self.fetch.request((), |()| currency::fetch_ecb());
    }

    /// Call from `poll`. Returns true when a download finished and the answer card should be
    /// recomputed (new rates, or now marked as the last saved copy).
    pub(crate) fn take_landed(&mut self, data_dir: &Path, now: &ZonedDateTime) -> bool {
        let Some(result) = self.fetch.take() else {
            return false;
        };
        self.in_flight = false;
        match result {
            Ok((xml, table)) => {
                self.checked_for = Some(currency::latest_publication(now));
                self.retry_after = None;
                // A failed save only costs a re-download next launch.
                let _ = currency::save_cache(data_dir, &xml);
                self.saved = Some(table.date());
                currency::set_rates(table);
                currency::set_offline(false);
            }
            Err(_) => {
                self.retry_after = Some(Instant::now() + RETRY_AFTER_FAILURE);
                currency::set_offline(true);
            }
        }
        true
    }
}
