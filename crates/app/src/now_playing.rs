//! Now playing from Music and Spotify, for the notch.
//!
//! macOS's system-wide Now Playing is private (and since macOS 15.4 closed to unentitled apps),
//! so Launch asks the two players directly with standard Apple Events (`NSAppleEventDescriptor`,
//! in-process: no child process, no network). Each player broadcasts a distributed notification
//! when its track or play state changes; `notch_host` listens for those and only then asks, so
//! nothing polls. Calls block until the player answers (and, the first time, until the person
//! answers macOS's Automation prompt), so callers run them off the main thread.

/// A player Launch can read and control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Player {
    Music,
    Spotify,
}

pub const PLAYERS: [Player; 2] = [Player::Music, Player::Spotify];

impl Player {
    pub fn bundle_id(self) -> &'static str {
        match self {
            Player::Music => "com.apple.Music",
            Player::Spotify => "com.spotify.client",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Player::Music => "Music",
            Player::Spotify => "Spotify",
        }
    }

    /// The distributed notification the player posts when its track or state changes.
    pub fn changed_notification(self) -> &'static str {
        match self {
            Player::Music => "com.apple.Music.playerInfo",
            Player::Spotify => "com.spotify.client.PlaybackStateChanged",
        }
    }

    /// Event class of the player's own commands (`next track`, `playpause`, …).
    fn command_class(self) -> [u8; 4] {
        match self {
            Player::Music => *b"hook",
            Player::Spotify => *b"spfy",
        }
    }

    /// Music reports a track's duration in seconds, Spotify in milliseconds.
    fn duration_secs(self, raw: f64) -> f64 {
        match self {
            Player::Music => raw,
            Player::Spotify => raw / 1000.0,
        }
    }
}

/// A transport button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Previous,
    PlayPause,
    Next,
}

impl Control {
    fn event_id(self) -> [u8; 4] {
        match self {
            Control::Previous => *b"Prev",
            Control::PlayPause => *b"PlPs",
            Control::Next => *b"Next",
        }
    }
}

/// The track a player has loaded.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub player: Player,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds; 0 when unknown (a radio stream).
    pub duration: f64,
    /// Seconds into the track when it was read.
    pub position: f64,
    /// Stable per track, to fetch artwork only when the track changes.
    pub id: String,
}

/// What asking the players found.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    /// No player running, or none with a track loaded.
    Nothing,
    Track(Track),
    /// macOS blocked Launch from asking this player (Privacy & Security → Automation).
    NotPermitted(Player),
}

/// Which of the players' answers to show: the one playing, else the one that last changed,
/// else the first with a track. A permission problem shows only when nothing else can.
pub fn choose(answers: Vec<Lookup>, recent: Option<Player>) -> Lookup {
    let mut tracks: Vec<Track> = Vec::new();
    let mut blocked = None;
    for answer in answers {
        match answer {
            Lookup::Track(t) => tracks.push(t),
            Lookup::NotPermitted(p) => blocked = blocked.or(Some(p)),
            Lookup::Nothing => {}
        }
    }
    let pick = tracks
        .iter()
        .position(|t| t.playing)
        .or_else(|| tracks.iter().position(|t| Some(t.player) == recent))
        .or(if tracks.is_empty() { None } else { Some(0) });
    match (pick, blocked) {
        (Some(i), _) => Lookup::Track(tracks.swap_remove(i)),
        (None, Some(p)) => Lookup::NotPermitted(p),
        (None, None) => Lookup::Nothing,
    }
}

/// Asks every running player what it has loaded and picks one with [`choose`].
pub fn lookup(recent: Option<Player>) -> Lookup {
    if cfg!(test) || rune::is_headless() {
        return Lookup::Nothing;
    }
    choose(
        PLAYERS.iter().map(|&p| platform::lookup(p)).collect(),
        recent,
    )
}

/// Sends a transport command to `player`.
pub fn control(player: Player, control: Control) {
    if cfg!(test) || rune::is_headless() {
        return;
    }
    platform::control(player, control);
}

/// The current track's artwork as straight RGBA, at most `max_px` on its longer side. Only
/// Music hands artwork over locally (Spotify gives a web link, and Launch makes no network
/// calls).
pub fn artwork(player: Player, max_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    if cfg!(test) || rune::is_headless() || player != Player::Music {
        return None;
    }
    let bytes = platform::artwork_bytes(player)?;
    decode_artwork(&bytes, max_px)
}

fn decode_artwork(bytes: &[u8], max_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > max_px {
        img.thumbnail(max_px, max_px)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventSendOptions, NSString};

    use super::{Control, Lookup, Player, Track};
    use crate::system_cmd::four_cc;

    /// errAEEventNotPermitted: the person said no (or hasn't been asked and can't be).
    const NOT_PERMITTED: isize = -1743;
    /// How long to wait for a player; the first call also waits for the permission prompt.
    const TIMEOUT_SECS: f64 = 60.0;

    fn running(player: Player) -> bool {
        let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(
            &NSString::from_str(player.bundle_id()),
        );
        apps.iter().any(|app| !app.isTerminated())
    }

    /// `property <code> of <from>` (`from` = the application when `None`).
    fn property(
        code: [u8; 4],
        from: Option<&NSAppleEventDescriptor>,
    ) -> Option<Retained<NSAppleEventDescriptor>> {
        let spec = NSAppleEventDescriptor::recordDescriptor();
        spec.setDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithTypeCode(four_cc(*b"prop")),
            four_cc(*b"want"),
        );
        spec.setDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithEnumCode(four_cc(*b"prop")),
            four_cc(*b"form"),
        );
        spec.setDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithTypeCode(four_cc(code)),
            four_cc(*b"seld"),
        );
        let null = NSAppleEventDescriptor::nullDescriptor();
        spec.setDescriptor_forKeyword(from.unwrap_or(&null), four_cc(*b"from"));
        spec.coerceToDescriptorType(four_cc(*b"obj "))
    }

    /// `<class> 1 of <from>`.
    fn first_element(
        class: [u8; 4],
        from: &NSAppleEventDescriptor,
    ) -> Option<Retained<NSAppleEventDescriptor>> {
        let spec = NSAppleEventDescriptor::recordDescriptor();
        spec.setDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithTypeCode(four_cc(class)),
            four_cc(*b"want"),
        );
        spec.setDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithEnumCode(four_cc(*b"indx")),
            four_cc(*b"form"),
        );
        spec.setDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithInt32(1),
            four_cc(*b"seld"),
        );
        spec.setDescriptor_forKeyword(from, four_cc(*b"from"));
        spec.coerceToDescriptorType(four_cc(*b"obj "))
    }

    enum Sent {
        Reply(Option<Retained<NSAppleEventDescriptor>>),
        NotPermitted,
        Failed,
    }

    /// Sends `class`/`id` to `player` with an optional direct object and returns the reply's
    /// direct object.
    fn send(
        player: Player,
        class: [u8; 4],
        id: [u8; 4],
        direct: Option<&NSAppleEventDescriptor>,
    ) -> Sent {
        let target = NSAppleEventDescriptor::descriptorWithBundleIdentifier(&NSString::from_str(
            player.bundle_id(),
        ));
        let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
            four_cc(class),
            four_cc(id),
            Some(&target),
            -1,
            0,
        );
        if let Some(direct) = direct {
            event.setParamDescriptor_forKeyword(direct, four_cc(*b"----"));
        }
        let options = NSAppleEventSendOptions::WaitForReply
            | NSAppleEventSendOptions::CanInteract
            | NSAppleEventSendOptions::DontRecord;
        match event.sendEventWithOptions_timeout_error(options, TIMEOUT_SECS) {
            Ok(reply) => {
                if let Some(err) = reply.paramDescriptorForKeyword(four_cc(*b"errn"))
                    && err.int32Value() != 0
                {
                    return if err.int32Value() as isize == NOT_PERMITTED {
                        Sent::NotPermitted
                    } else {
                        Sent::Failed
                    };
                }
                Sent::Reply(reply.paramDescriptorForKeyword(four_cc(*b"----")))
            }
            Err(err) if err.code() == NOT_PERMITTED => Sent::NotPermitted,
            Err(_) => Sent::Failed,
        }
    }

    fn get(player: Player, spec: &NSAppleEventDescriptor) -> Sent {
        send(player, *b"core", *b"getd", Some(spec))
    }

    fn text(player: Player, code: [u8; 4], of: &NSAppleEventDescriptor) -> String {
        match property(code, Some(of)).map(|spec| get(player, &spec)) {
            Some(Sent::Reply(Some(d))) => {
                d.stringValue().map(|s| s.to_string()).unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    fn number(player: Player, code: [u8; 4], of: Option<&NSAppleEventDescriptor>) -> f64 {
        match property(code, of).map(|spec| get(player, &spec)) {
            Some(Sent::Reply(Some(d))) => {
                let v = d.doubleValue();
                if v.is_finite() { v.max(0.0) } else { 0.0 }
            }
            _ => 0.0,
        }
    }

    pub(super) fn lookup(player: Player) -> Lookup {
        if !running(player) {
            return Lookup::Nothing;
        }
        autoreleasepool(|_| {
            let Some(state_spec) = property(*b"pPlS", None) else {
                return Lookup::Nothing;
            };
            let state = match get(player, &state_spec) {
                Sent::Reply(Some(d)) => d.enumCodeValue(),
                Sent::NotPermitted => return Lookup::NotPermitted(player),
                _ => return Lookup::Nothing,
            };
            let playing = state == four_cc(*b"kPSP")
                || state == four_cc(*b"kPSF")
                || state == four_cc(*b"kPSR");
            if state == four_cc(*b"kPSS") {
                return Lookup::Nothing;
            }
            let Some(track) = property(*b"pTrk", None) else {
                return Lookup::Nothing;
            };
            let title = text(player, *b"pnam", &track);
            if title.is_empty() {
                return Lookup::Nothing;
            }
            let id_code = match player {
                Player::Music => *b"pPIS",
                Player::Spotify => *b"ID  ",
            };
            Lookup::Track(Track {
                player,
                playing,
                artist: text(player, *b"pArt", &track),
                album: text(player, *b"pAlb", &track),
                duration: player.duration_secs(number(player, *b"pDur", Some(&track))),
                position: number(player, *b"pPos", None),
                id: text(player, id_code, &track),
                title,
            })
        })
    }

    pub(super) fn control(player: Player, control: Control) {
        if running(player) {
            autoreleasepool(|_| {
                let _ = send(player, player.command_class(), control.event_id(), None);
            });
        }
    }

    pub(super) fn artwork_bytes(player: Player) -> Option<Vec<u8>> {
        if !running(player) {
            return None;
        }
        autoreleasepool(|_| {
            let track = property(*b"pTrk", None)?;
            let art = first_element(*b"cArt", &track)?;
            let raw = property(*b"pRaw", Some(&art))?;
            match get(player, &raw) {
                Sent::Reply(Some(d)) => {
                    let bytes = d.data().to_vec();
                    (!bytes.is_empty()).then_some(bytes)
                }
                _ => None,
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{Control, Lookup, Player};

    pub(super) fn lookup(_player: Player) -> Lookup {
        Lookup::Nothing
    }

    pub(super) fn control(_player: Player, _control: Control) {}

    pub(super) fn artwork_bytes(_player: Player) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(player: Player, playing: bool) -> Lookup {
        Lookup::Track(Track {
            player,
            playing,
            title: format!("{player:?}"),
            artist: String::new(),
            album: String::new(),
            duration: 200.0,
            position: 10.0,
            id: String::new(),
        })
    }

    fn picked(l: &Lookup) -> Option<Player> {
        match l {
            Lookup::Track(t) => Some(t.player),
            _ => None,
        }
    }

    #[test]
    fn the_playing_player_wins_then_the_most_recent() {
        let both = || vec![track(Player::Music, false), track(Player::Spotify, true)];
        assert_eq!(
            picked(&choose(both(), Some(Player::Music))),
            Some(Player::Spotify)
        );
        let paused = || vec![track(Player::Music, false), track(Player::Spotify, false)];
        assert_eq!(
            picked(&choose(paused(), Some(Player::Spotify))),
            Some(Player::Spotify)
        );
        assert_eq!(picked(&choose(paused(), None)), Some(Player::Music));
    }

    #[test]
    fn permission_problem_shows_only_without_a_track() {
        let blocked = Lookup::NotPermitted(Player::Music);
        assert_eq!(
            choose(vec![blocked.clone(), Lookup::Nothing], None),
            blocked
        );
        assert_eq!(
            picked(&choose(vec![blocked, track(Player::Spotify, false)], None)),
            Some(Player::Spotify)
        );
        assert_eq!(
            choose(vec![Lookup::Nothing, Lookup::Nothing], None),
            Lookup::Nothing
        );
    }

    #[test]
    fn spotify_durations_are_milliseconds() {
        assert_eq!(Player::Spotify.duration_secs(215_000.0), 215.0);
        assert_eq!(Player::Music.duration_secs(215.0), 215.0);
    }

    #[test]
    fn artwork_is_decoded_and_shrunk() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(400, 200, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let (w, h, rgba) = decode_artwork(&png, 128).expect("decodes");
        assert_eq!((w, h), (128, 64));
        assert_eq!(&rgba[..4], &[10, 20, 30, 255]);
        assert!(decode_artwork(b"not an image", 128).is_none());
    }
}
