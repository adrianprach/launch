//! Linux output volume: the default sink over the PulseAudio native protocol (`pulseaudio`, pure
//! Rust, no libpulse). PipeWire serves the same protocol through `pipewire-pulse`, so this works
//! on both. The first call on a thread opens the local socket (`$PULSE_SERVER` or
//! `$XDG_RUNTIME_DIR/pulse/native`) and authenticates with the cookie if there is one; later
//! calls reuse it until [`release`]. No child process, no network.

use std::ffi::CString;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use pulseaudio::protocol::{self, ChannelVolume, Command, Volume};

/// How long one request may wait on the sound server.
const TIMEOUT: Duration = Duration::from_millis(800);
/// PulseAudio resolves this name to the current default sink.
const DEFAULT_SINK: &str = "@DEFAULT_SINK@";

struct Session {
    sock: BufReader<UnixStream>,
    version: u16,
    seq: u32,
}

impl Session {
    fn open() -> Option<Self> {
        let path = pulseaudio::socket_path_from_env()?;
        let stream = UnixStream::connect(path).ok()?;
        stream.set_read_timeout(Some(TIMEOUT)).ok()?;
        stream.set_write_timeout(Some(TIMEOUT)).ok()?;
        let mut sock = BufReader::new(stream);
        let cookie = pulseaudio::cookie_path_from_env()
            .and_then(|path| std::fs::read(path).ok())
            .unwrap_or_default();
        let auth = protocol::AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        };
        protocol::write_command_message(
            sock.get_mut(),
            0,
            &Command::Auth(auth),
            protocol::MAX_VERSION,
        )
        .ok()?;
        let (_, reply) =
            protocol::read_reply_message::<protocol::AuthReply>(&mut sock, protocol::MAX_VERSION)
                .ok()?;
        let version = protocol::MAX_VERSION.min(reply.version);
        let mut props = protocol::Props::new();
        props.set(
            protocol::Prop::ApplicationName,
            CString::new("Launch").ok()?,
        );
        protocol::write_command_message(sock.get_mut(), 1, &Command::SetClientName(props), version)
            .ok()?;
        protocol::read_reply_message::<protocol::SetClientNameReply>(&mut sock, version).ok()?;
        Some(Self {
            sock,
            version,
            seq: 2,
        })
    }

    fn next_seq(&mut self) -> u32 {
        let seq = self.seq;
        self.seq += 1;
        seq
    }

    fn default_sink(&mut self) -> Option<protocol::SinkInfo> {
        let seq = self.next_seq();
        let cmd = Command::GetSinkInfo(protocol::GetSinkInfo {
            index: None,
            name: Some(CString::new(DEFAULT_SINK).ok()?),
        });
        protocol::write_command_message(self.sock.get_mut(), seq, &cmd, self.version).ok()?;
        let (_, info) =
            protocol::read_reply_message::<protocol::SinkInfo>(&mut self.sock, self.version)
                .ok()?;
        Some(info)
    }

    fn send_ack(&mut self, cmd: &Command) -> bool {
        let seq = self.next_seq();
        protocol::write_command_message(self.sock.get_mut(), seq, cmd, self.version).is_ok()
            && protocol::read_ack_message(&mut self.sock).is_ok()
    }
}

/// The level shown for a sink: the loudest channel, as a fraction of 100 % (0 dB). Volumes
/// above 100 % read as full.
fn level_of(volume: &ChannelVolume) -> Option<f32> {
    let loudest = volume.channels().iter().map(Volume::as_u32).max()?;
    Some((loudest as f32 / Volume::NORM.as_u32() as f32).clamp(0.0, 1.0))
}

/// Every channel at `level` (0..=1 of 100 %).
fn channels_at(level: f32, channels: usize) -> ChannelVolume {
    let raw = (level.clamp(0.0, 1.0) * Volume::NORM.as_u32() as f32).round() as u32;
    let mut out = ChannelVolume::empty();
    for _ in 0..channels.max(1) {
        out.push(Volume::from_u32_clamped(raw));
    }
    out
}

thread_local! {
    /// This thread's connection, kept between calls so a slider drag doesn't authenticate on
    /// every step. [`release`] closes it (the notch's media worker does when it goes idle).
    static SESSION: std::cell::RefCell<Option<Session>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` on this thread's connection, opening one when needed. A kept connection that has
/// gone stale (the sound server restarted) is replaced once.
fn with_session<T>(f: impl Fn(&mut Session) -> Option<T>) -> Option<T> {
    SESSION.with_borrow_mut(|slot| {
        if let Some(session) = slot.as_mut() {
            if let Some(v) = f(session) {
                return Some(v);
            }
            *slot = None;
        }
        let mut session = Session::open()?;
        let v = f(&mut session);
        if v.is_some() {
            *slot = Some(session);
        }
        v
    })
}

/// Closes this thread's kept connection, if any.
pub(crate) fn release() {
    SESSION.with_borrow_mut(|slot| *slot = None);
}

pub(crate) fn volume() -> Option<(f32, bool)> {
    let info = with_session(Session::default_sink)?;
    Some((level_of(&info.cvolume)?, info.muted))
}

pub(crate) fn set_volume(level: f32) -> bool {
    with_session(|session| {
        let info = session.default_sink()?;
        let channels = info.cvolume.channels().len();
        session
            .send_ack(&Command::SetSinkVolume(protocol::SetDeviceVolumeParams {
                device_index: Some(info.index),
                device_name: None,
                volume: channels_at(level, channels),
            }))
            .then_some(())
    })
    .is_some()
}

pub(crate) fn set_muted(muted: bool) -> bool {
    with_session(|session| {
        let name = CString::new(DEFAULT_SINK).ok()?;
        session
            .send_ack(&Command::SetSinkMute(protocol::SetDeviceMuteParams {
                device_index: None,
                device_name: Some(name),
                mute: muted,
            }))
            .then_some(())
    })
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_round_trip_and_clamp() {
        let v = channels_at(0.5, 2);
        assert_eq!(v.channels().len(), 2);
        assert!((level_of(&v).expect("level") - 0.5).abs() < 0.001);
        assert_eq!(level_of(&channels_at(1.7, 1)), Some(1.0));
        assert_eq!(level_of(&channels_at(-1.0, 1)), Some(0.0));
        assert_eq!(level_of(&ChannelVolume::empty()), None);
        // Above 100 % (pavucontrol allows 150 %) still reads as full.
        let mut loud = ChannelVolume::empty();
        loud.push(Volume::from_u32_clamped(Volume::NORM.as_u32() * 3 / 2));
        assert_eq!(level_of(&loud), Some(1.0));
    }

    /// Changes the real default sink, so only by hand: `cargo test -p launch-macos-ffi --
    /// --ignored live_default_sink`.
    #[test]
    #[ignore = "changes the session's default sink volume"]
    fn live_default_sink_round_trip() {
        let (before, muted) = volume().expect("a PulseAudio/PipeWire sink");
        assert!(set_volume(0.25));
        assert!((volume().expect("volume").0 - 0.25).abs() < 0.01);
        assert!(set_muted(!muted));
        assert_eq!(volume().expect("volume").1, !muted);
        assert!(set_muted(muted));
        assert!(set_volume(before));
    }
}
