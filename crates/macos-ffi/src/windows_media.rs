//! Windows now playing: WinRT's `GlobalSystemMediaTransportControlsSessionManager`, the same
//! sessions the volume flyout's media controls show (Spotify, browsers playing YouTube Music or
//! anything else, Media Player, ...). It works in unpackaged apps. The manager's
//! `SessionsChanged` / `CurrentSessionChanged` and each session's `MediaPropertiesChanged` /
//! `PlaybackInfoChanged` are the "player changed" signal, so nothing polls. No child process,
//! no network: thumbnails are streamed from the session itself.
//!
//! Async WinRT calls are waited on (`join`), so callers stay off the UI thread; event handlers
//! run on WinRT's thread pool.
//!
//! The pure helpers compile everywhere so their tests run on any host.

use crate::MediaStatus;

/// `GlobalSystemMediaTransportControlsSessionPlaybackStatus` as a [`MediaStatus`].
pub(crate) fn status_from_raw(raw: i32) -> MediaStatus {
    match raw {
        4 => MediaStatus::Playing,
        5 => MediaStatus::Paused,
        // Opened (1) and Changing (2): a track is loaded, switching.
        1 | 2 => MediaStatus::Changing,
        // Closed (0), Stopped (3), anything newer.
        _ => MediaStatus::Stopped,
    }
}

/// 100 ns ticks per second (WinRT `TimeSpan` / `DateTime`).
const TICKS: f64 = 10_000_000.0;
/// Seconds from 1601-01-01 (WinRT `DateTime`) to 1970-01-01.
const EPOCH_1601_TO_1970: i64 = 11_644_473_600;

/// `(duration, position)` in seconds from a session's timeline (all 100 ns ticks). While it
/// plays, the position runs on from `updated` (when the app last reported it) to `now`. An
/// end before the start means the app reports no length (a stream): duration 0.
pub(crate) fn timeline_secs(
    start: i64,
    end: i64,
    position: i64,
    updated: i64,
    now: i64,
    playing: bool,
) -> (f64, f64) {
    let duration = if end > start {
        (end - start) as f64 / TICKS
    } else {
        0.0
    };
    let mut pos = (position - start).max(0) as f64 / TICKS;
    if playing && updated > 0 && now > updated {
        pos += (now - updated) as f64 / TICKS;
    }
    if duration > 0.0 {
        pos = pos.min(duration);
    }
    (duration, pos)
}

/// The current time as a WinRT `DateTime` (100 ns ticks since 1601).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn now_ticks() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (since.as_secs() as i64 + EPOCH_1601_TO_1970) * 10_000_000
        + i64::from(since.subsec_nanos() / 100)
}

/// Thumbnails bigger than this are skipped (a session could hand over anything).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const MAX_THUMBNAIL_BYTES: u64 = 8 * 1024 * 1024;

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::{Arc, Mutex};

    use windows::Foundation::TypedEventHandler;
    use windows::Media::Control::{
        CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        MediaPropertiesChangedEventArgs, PlaybackInfoChangedEventArgs, SessionsChangedEventArgs,
    };
    use windows::Storage::Streams::{DataReader, InputStreamOptions};
    use windows::core::Ref;

    use super::{MAX_THUMBNAIL_BYTES, MediaStatus, now_ticks, status_from_raw, timeline_secs};
    use crate::{MediaCommand, MediaSession};

    fn manager() -> Option<Manager> {
        // WinRT joins the MTA implicitly, but say so explicitly on this thread.
        crate::windows_com::ensure();
        Manager::RequestAsync().ok()?.join().ok()
    }

    /// Every session, the manager's current one first.
    fn sessions(manager: &Manager) -> Vec<Session> {
        let current = manager
            .GetCurrentSession()
            .ok()
            .and_then(|s| s.SourceAppUserModelId().ok());
        let mut out: Vec<Session> = manager
            .GetSessions()
            .map(|list| list.into_iter().collect())
            .unwrap_or_default();
        if let Some(current) = current {
            out.sort_by_key(|s| s.SourceAppUserModelId().ok().as_ref() != Some(&current));
        }
        out
    }

    fn read(session: &Session) -> Option<MediaSession> {
        let app_id = session.SourceAppUserModelId().ok()?.to_string();
        let status = session
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .map_or(MediaStatus::Stopped, |s| status_from_raw(s.0));
        let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
        let (duration_secs, position_secs) = session
            .GetTimelineProperties()
            .map(|t| {
                timeline_secs(
                    t.StartTime().map_or(0, |v| v.Duration),
                    t.EndTime().map_or(0, |v| v.Duration),
                    t.Position().map_or(0, |v| v.Duration),
                    t.LastUpdatedTime().map_or(0, |v| v.UniversalTime),
                    now_ticks(),
                    status == MediaStatus::Playing,
                )
            })
            .unwrap_or((0.0, 0.0));
        Some(MediaSession {
            app_id,
            status,
            title,
            artist: props.Artist().map(|s| s.to_string()).unwrap_or_default(),
            album: props
                .AlbumTitle()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            duration_secs,
            position_secs,
        })
    }

    pub(crate) fn list() -> Vec<MediaSession> {
        let Some(manager) = manager() else {
            return Vec::new();
        };
        sessions(&manager).iter().filter_map(read).collect()
    }

    fn find(app_id: &str) -> Option<Session> {
        let manager = manager()?;
        let all = sessions(&manager);
        all.iter()
            .find(|s| s.SourceAppUserModelId().is_ok_and(|id| id == app_id))
            .or(all.first())
            .cloned()
    }

    pub(crate) fn command(app_id: &str, command: MediaCommand) -> bool {
        let Some(session) = find(app_id) else {
            return false;
        };
        let op = match command {
            MediaCommand::Previous => session.TrySkipPreviousAsync(),
            MediaCommand::PlayPause => session.TryTogglePlayPauseAsync(),
            MediaCommand::Next => session.TrySkipNextAsync(),
        };
        op.and_then(|op| op.join()).unwrap_or(false)
    }

    pub(crate) fn thumbnail(app_id: &str) -> Option<Vec<u8>> {
        let session = find(app_id)?;
        let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
        let size = stream.Size().ok()?;
        if size == 0 || size > MAX_THUMBNAIL_BYTES {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        reader
            .SetInputStreamOptions(InputStreamOptions::None)
            .ok()?;
        let loaded = reader.LoadAsync(size as u32).ok()?.join().ok()?;
        let mut bytes = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        let _ = reader.Close();
        (!bytes.is_empty()).then_some(bytes)
    }

    type OnChange = Arc<dyn Fn() + Send + Sync>;

    /// The subscriptions an [`ObserverInner`] holds.
    #[derive(Default)]
    struct Subscriptions {
        stopped: bool,
        manager: Option<(Manager, i64, i64)>,
        sessions: Vec<(Session, i64, i64)>,
    }

    impl Subscriptions {
        fn drop_sessions(&mut self) {
            for (session, props, playback) in self.sessions.drain(..) {
                let _ = session.RemoveMediaPropertiesChanged(props);
                let _ = session.RemovePlaybackInfoChanged(playback);
            }
        }

        fn clear(&mut self) {
            self.stopped = true;
            if let Some((manager, sessions, current)) = self.manager.take() {
                let _ = manager.RemoveSessionsChanged(sessions);
                let _ = manager.RemoveCurrentSessionChanged(current);
            }
            self.drop_sessions();
        }
    }

    /// Listens to every session the manager has now (dropping the old listeners).
    fn watch_sessions(subs: &Mutex<Subscriptions>, manager: &Manager, on_change: &OnChange) {
        let list = sessions(manager);
        let mut subs = subs.lock().unwrap_or_else(|e| e.into_inner());
        if subs.stopped {
            return;
        }
        subs.drop_sessions();
        for session in list {
            let f = Arc::clone(on_change);
            let props = session.MediaPropertiesChanged(&TypedEventHandler::new(
                move |_: Ref<'_, Session>, _: Ref<'_, MediaPropertiesChangedEventArgs>| {
                    f();
                    Ok(())
                },
            ));
            let f = Arc::clone(on_change);
            let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(
                move |_: Ref<'_, Session>, _: Ref<'_, PlaybackInfoChangedEventArgs>| {
                    f();
                    Ok(())
                },
            ));
            match (props, playback) {
                (Ok(p), Ok(b)) => subs.sessions.push((session, p, b)),
                (Ok(p), Err(_)) => {
                    let _ = session.RemoveMediaPropertiesChanged(p);
                }
                (Err(_), Ok(b)) => {
                    let _ = session.RemovePlaybackInfoChanged(b);
                }
                (Err(_), Err(_)) => {}
            }
        }
    }

    /// Keeps the WinRT subscriptions; dropping it removes them.
    pub(crate) struct ObserverInner {
        subs: Arc<Mutex<Subscriptions>>,
    }

    impl Drop for ObserverInner {
        fn drop(&mut self) {
            self.subs.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }

    /// Subscribes on a short-lived thread (asking for the manager waits), then calls
    /// `on_change` once so the first state is read.
    pub(crate) fn observe(on_change: OnChange) -> Option<ObserverInner> {
        let subs = Arc::new(Mutex::new(Subscriptions::default()));
        let shared = Arc::clone(&subs);
        std::thread::Builder::new()
            .name("launch-media-sessions".to_owned())
            .spawn(move || {
                let Some(manager) = manager() else {
                    return;
                };
                let (s, f) = (Arc::clone(&shared), Arc::clone(&on_change));
                let sessions_changed = manager.SessionsChanged(&TypedEventHandler::new(
                    move |m: Ref<'_, Manager>, _: Ref<'_, SessionsChangedEventArgs>| {
                        if let Some(m) = m.as_ref() {
                            watch_sessions(&s, m, &f);
                        }
                        f();
                        Ok(())
                    },
                ));
                let f = Arc::clone(&on_change);
                let current_changed = manager.CurrentSessionChanged(&TypedEventHandler::new(
                    move |_: Ref<'_, Manager>, _: Ref<'_, CurrentSessionChangedEventArgs>| {
                        f();
                        Ok(())
                    },
                ));
                {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    match (sessions_changed, current_changed) {
                        (Ok(a), Ok(b)) if !guard.stopped => {
                            guard.manager = Some((manager.clone(), a, b));
                        }
                        (a, b) => {
                            if let Ok(a) = a {
                                let _ = manager.RemoveSessionsChanged(a);
                            }
                            if let Ok(b) = b {
                                let _ = manager.RemoveCurrentSessionChanged(b);
                            }
                            return;
                        }
                    }
                }
                watch_sessions(&shared, &manager, &on_change);
                on_change();
            })
            .ok()?;
        Some(ObserverInner { subs })
    }
}

#[cfg(target_os = "windows")]
pub(crate) use imp::{ObserverInner, command, list, observe, thumbnail};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_status_values() {
        assert_eq!(status_from_raw(4), MediaStatus::Playing);
        assert_eq!(status_from_raw(5), MediaStatus::Paused);
        assert_eq!(status_from_raw(1), MediaStatus::Changing);
        assert_eq!(status_from_raw(2), MediaStatus::Changing);
        assert_eq!(status_from_raw(0), MediaStatus::Stopped);
        assert_eq!(status_from_raw(3), MediaStatus::Stopped);
        assert_eq!(status_from_raw(42), MediaStatus::Stopped);
    }

    #[test]
    fn timeline_runs_on_while_playing() {
        const S: i64 = 10_000_000;
        // Paused: as reported.
        assert_eq!(
            timeline_secs(0, 200 * S, 30 * S, 1_000 * S, 1_005 * S, false),
            (200.0, 30.0)
        );
        // Playing: five seconds since the app reported it.
        assert_eq!(
            timeline_secs(0, 200 * S, 30 * S, 1_000 * S, 1_005 * S, true),
            (200.0, 35.0)
        );
        // Never past the end.
        assert_eq!(
            timeline_secs(0, 200 * S, 198 * S, 1_000 * S, 1_010 * S, true),
            (200.0, 200.0)
        );
        // A stream: no length, position still counts.
        assert_eq!(timeline_secs(0, 0, 12 * S, 0, 0, true), (0.0, 12.0));
        // Offset start.
        assert_eq!(
            timeline_secs(10 * S, 110 * S, 35 * S, 0, 0, false),
            (100.0, 25.0)
        );
    }

    #[test]
    fn now_is_after_2020_in_winrt_ticks() {
        // 2020-01-01 as a WinRT DateTime.
        assert!(now_ticks() > (1_577_836_800 + EPOCH_1601_TO_1970) * 10_000_000);
    }
}
