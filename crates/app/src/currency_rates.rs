//! Keeps the calculator's currency rates current: ECB's, and ExchangeRate-API's for the
//! currencies ECB doesn't publish.
//!
//! The calculator reads only the rates saved in the data folder. When currency conversion is
//! on and the user types a conversion, [`FxRates::after_evaluate`] checks whether ECB should
//! have published newer rates since the saved ones (it publishes once per working day) and,
//! if so, downloads them off the UI thread. ExchangeRate-API's file is only fetched once the
//! user types a currency ECB lacks (VND, …), and again after its own next-update time. When a
//! download fails the saved rates keep working and the card says they're the last saved copy;
//! it tries again after a while.

use std::path::Path;
use std::time::{Duration, Instant};

use jiff::ZonedDateTime;
use jiff::civil::Date;
use launch_search::currency::{self, ExtraRates, RateTable};
use rune::{Latest, Waker};

/// How long to wait before trying again after a failed download.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(10 * 60);

type FetchResult = Result<(String, RateTable), String>;
type ExtraFetchResult = Result<(String, ExtraRates), String>;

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
    /// ExchangeRate-API: the download, the saved copy, and when to try again after a failure.
    extra_fetch: Latest<ExtraFetchResult>,
    extra_saved: Option<ExtraRates>,
    extra_in_flight: bool,
    extra_retry_after: Option<Instant>,
}

impl FxRates {
    pub(crate) fn set_waker(&self, waker: Waker) {
        self.fetch.set_waker(waker.clone());
        self.extra_fetch.set_waker(waker);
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
            if let Some(extra) = currency::load_cached_extra(data_dir) {
                self.extra_saved = Some(extra.clone());
                currency::set_extra_rates(extra);
            }
        }
    }

    /// Call after evaluating a query. If the calculator met a currency and the saved rates
    /// are out of date, starts one background download. `allow_network` is false in
    /// headless runs and tests.
    pub(crate) fn after_evaluate(&mut self, now: &ZonedDateTime, allow_network: bool) {
        let wanted_extra = currency::take_wanted_extra();
        if wanted_extra && allow_network {
            self.refresh_extra(now);
        }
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

    /// Starts one ExchangeRate-API download if the saved copy is missing or past its update.
    fn refresh_extra(&mut self, now: &ZonedDateTime) {
        if self.extra_in_flight
            || self
                .extra_saved
                .as_ref()
                .is_some_and(|r| !r.is_stale(now.timestamp()))
            || self.extra_retry_after.is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        self.extra_in_flight = true;
        self.extra_fetch.request((), |()| currency::fetch_er_api());
    }

    /// Call from `poll`. Returns true when a download finished and the answer card should be
    /// recomputed (new rates, or now marked as the last saved copy).
    pub(crate) fn take_landed(&mut self, data_dir: &Path, now: &ZonedDateTime) -> bool {
        let extra_landed = self.take_extra_landed(data_dir);
        let Some(result) = self.fetch.take() else {
            return extra_landed;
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

    /// Saves and installs a finished ExchangeRate-API download. True when one finished.
    fn take_extra_landed(&mut self, data_dir: &Path) -> bool {
        let Some(result) = self.extra_fetch.take() else {
            return false;
        };
        self.extra_in_flight = false;
        match result {
            Ok((json, rates)) => {
                self.extra_retry_after = None;
                // A failed save only costs a re-download next launch.
                let _ = currency::save_extra_cache(data_dir, &json);
                self.extra_saved = Some(rates.clone());
                currency::set_extra_rates(rates);
                currency::set_offline(false);
            }
            Err(_) => {
                self.extra_retry_after = Some(Instant::now() + RETRY_AFTER_FAILURE);
                currency::set_offline(true);
            }
        }
        true
    }
}
