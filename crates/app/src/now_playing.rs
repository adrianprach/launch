//! Now playing from Music, Spotify and YouTube Music in a browser, for the notch.
//!
//! macOS's system-wide Now Playing is private (and since macOS 15.4 closed to unentitled apps),
//! so Launch asks the players itself, in-process (no child process, no network):
//!
//! - Music and Spotify answer standard Apple Events (`NSAppleEventDescriptor`) for the track,
//!   play state, position and (Music) artwork, and take previous / play-pause / next. Each
//!   broadcasts a distributed notification when its track or state changes; `notch_host` asks
//!   again only then, so nothing polls.
//! - YouTube Music in a browser: the song comes from its tab title, read through
//!   Accessibility (`launch_macos_ffi::tab_titles`), and the buttons send the media keys, which
//!   macOS routes to the browser. Play state and position aren't knowable that way.
//!
//! Calls block until the app answers (and, the first time, until the person answers macOS's
//! Automation prompt), so callers run them off the main thread.
//!
//! On Windows the system keeps the list itself: every app that plays media (Spotify, browsers,
//! Media Player) has a session in WinRT's media session manager
//! (`launch_macos_ffi::media_sessions`), with its track, play state, position and thumbnail,
//! and takes previous / play-pause / next. `notch_host` hears its change events.

/// A player Launch can read and control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Player {
    Music,
    Spotify,
    /// music.youtube.com in a browser tab.
    YouTubeMusic,
    /// Another app's Windows media session (a browser, Media Player, ...); its name is in
    /// `Track::via` when known. Spotify's session reads as `Spotify`.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Session,
}

/// The players that answer Apple Events and post change notifications.
pub const PLAYERS: [Player; 2] = [Player::Music, Player::Spotify];

/// Browsers whose tabs are searched for YouTube Music, with the name shown on the card.
const BROWSERS: [(&str, &str); 8] = [
    ("app.zen-browser.zen", "Zen"),
    ("org.mozilla.firefox", "Firefox"),
    ("com.google.Chrome", "Chrome"),
    ("com.brave.Browser", "Brave"),
    ("com.apple.Safari", "Safari"),
    ("company.thebrowser.Browser", "Arc"),
    ("com.microsoft.edgemac", "Edge"),
    ("com.vivaldi.Vivaldi", "Vivaldi"),
];

impl Player {
    /// The app answering Apple Events (`None` for a browser tab).
    #[cfg(target_os = "macos")]
    fn bundle_id(self) -> Option<&'static str> {
        match self {
            Player::Music => Some("com.apple.Music"),
            Player::Spotify => Some("com.spotify.client"),
            Player::YouTubeMusic | Player::Session => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Player::Music => "Music",
            Player::Spotify => "Spotify",
            Player::YouTubeMusic => "YouTube Music",
            Player::Session => "Now Playing",
        }
    }

    /// Whether the player hands its artwork over locally: Music on macOS (Spotify gives a web
    /// link), every media session on Windows.
    pub fn local_artwork(self) -> bool {
        if cfg!(target_os = "windows") {
            true
        } else {
            self == Player::Music
        }
    }

    /// The distributed notification the player posts when its track or state changes.
    pub fn changed_notification(self) -> Option<&'static str> {
        match self {
            Player::Music => Some("com.apple.Music.playerInfo"),
            Player::Spotify => Some("com.spotify.client.PlaybackStateChanged"),
            Player::YouTubeMusic | Player::Session => None,
        }
    }

    /// Event class of the player's own commands (`next track`, `playpause`, …).
    #[cfg(target_os = "macos")]
    fn command_class(self) -> [u8; 4] {
        match self {
            Player::Spotify => *b"spfy",
            Player::Music | Player::YouTubeMusic | Player::Session => *b"hook",
        }
    }

    /// Music reports a track's duration in seconds, Spotify in milliseconds.
    #[cfg(any(target_os = "macos", test))]
    fn duration_secs(self, raw: f64) -> f64 {
        match self {
            Player::Spotify => raw / 1000.0,
            Player::Music | Player::YouTubeMusic | Player::Session => raw,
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
    #[cfg(target_os = "macos")]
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
    /// The browser a YouTube Music tab is in.
    pub via: Option<&'static str>,
    /// Whether `playing`, `position` and `duration` are real. A browser tab only gives its
    /// title, so the card shows a combined play/pause button and no time.
    pub exact: bool,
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

/// Which of the players' answers to show: one that is playing, else a YouTube Music tab (its
/// state is unknown), else the player that last changed, else the first with a track. A
/// permission problem shows only when nothing else can.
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
        .or_else(|| tracks.iter().position(|t| !t.exact))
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
    #[cfg(target_os = "windows")]
    {
        platform::lookup_sessions(recent)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut answers: Vec<Lookup> = PLAYERS.iter().map(|&p| platform::lookup(p)).collect();
        answers.push(youtube_music_tab());
        choose(answers, recent)
    }
}

/// The first YouTube Music tab in a running browser.
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn youtube_music_tab() -> Lookup {
    for (bundle_id, browser) in BROWSERS {
        for pid in platform::pids(bundle_id) {
            let found = launch_macos_ffi::tab_titles(pid)
                .iter()
                .find_map(|t| parse_youtube_music(t));
            if let Some((title, artist)) = found {
                return Lookup::Track(Track {
                    player: Player::YouTubeMusic,
                    playing: false,
                    id: format!("{title}\u{1f}{artist}"),
                    title,
                    artist,
                    album: String::new(),
                    duration: 0.0,
                    position: 0.0,
                    via: Some(browser),
                    exact: false,
                });
            }
        }
    }
    Lookup::Nothing
}

/// The song (and artist, when the title has one) in a YouTube Music tab title such as
/// `"Song - YouTube Music"` or `"Song • Artist - YouTube Music"`. `None` for other tabs and for
/// YouTube Music pages with nothing loaded (the title is just `"YouTube Music"`).
pub fn parse_youtube_music(title: &str) -> Option<(String, String)> {
    // Some browsers prefix a tab that plays sound.
    let title = title.trim().trim_start_matches(['▶', '🔊', '🔈']).trim();
    let rest = [
        " - YouTube Music",
        " – YouTube Music",
        " — YouTube Music",
        " | YouTube Music",
    ]
    .iter()
    .find_map(|suffix| title.strip_suffix(suffix))?
    .trim();
    if rest.is_empty() || rest == "YouTube Music" {
        return None;
    }
    Some(match rest.split_once(" • ") {
        Some((song, artist)) => (song.trim().to_owned(), artist.trim().to_owned()),
        None => (rest.to_owned(), String::new()),
    })
}

/// Sends a transport command to `player`.
pub fn control(player: Player, control: Control) {
    if cfg!(test) || rune::is_headless() {
        return;
    }
    match player {
        Player::YouTubeMusic => platform::media_key(control),
        _ => platform::control(player, control),
    }
}

/// The current track's artwork as straight RGBA, at most `max_px` on its longer side, for a
/// player with [`Player::local_artwork`] (Launch makes no network calls).
pub fn artwork(player: Player, max_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    if cfg!(test) || rune::is_headless() || !player.local_artwork() {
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
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSRunningApplication};
    use objc2_core_graphics::{CGEvent, CGEventTapLocation};
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventSendOptions, NSPoint, NSString};

    use super::{Control, Lookup, Player, Track};
    use crate::system_cmd::four_cc;

    /// errAEEventNotPermitted: the person said no (or hasn't been asked and can't be).
    const NOT_PERMITTED: isize = -1743;
    /// How long to wait for a player; the first call also waits for the permission prompt.
    const TIMEOUT_SECS: f64 = 60.0;

    /// Process ids of the running apps with `bundle_id`.
    pub(super) fn pids(bundle_id: &str) -> Vec<i32> {
        autoreleasepool(|_| {
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
                bundle_id,
            ))
            .iter()
            .filter(|app| !app.isTerminated())
            .map(|app| app.processIdentifier())
            .filter(|&pid| pid > 0)
            .collect()
        })
    }

    fn running(player: Player) -> bool {
        player.bundle_id().is_some_and(|id| !pids(id).is_empty())
    }

    /// `NX_KEYTYPE_PLAY`, and the `NX_KEYTYPE_REWIND` / `NX_KEYTYPE_FAST` codes the keyboard's
    /// ⏮ / ⏭ keys send.
    fn media_key_code(control: Control) -> isize {
        match control {
            Control::PlayPause => 16,
            Control::Next => 19,
            Control::Previous => 20,
        }
    }

    /// Presses and releases a media key, as the keyboard's ⏮ ⏯ ⏭ keys do. macOS delivers it to
    /// whatever is playing (a browser tab included). Needs the Accessibility permission Launch
    /// already uses for pasting; without it macOS drops the event.
    pub(super) fn media_key(control: Control) {
        let code = media_key_code(control);
        autoreleasepool(|_| {
            for down in [true, false] {
                let state: isize = if down { 0xA } else { 0xB };
                let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                    NSEventType::SystemDefined,
                    NSPoint::new(0.0, 0.0),
                    NSEventModifierFlags((state << 8) as usize),
                    0.0,
                    0,
                    None,
                    8, // NX_SUBTYPE_AUX_CONTROL_BUTTONS
                    (code << 16) | (state << 8),
                    -1,
                );
                if let Some(cg) = event.and_then(|e| e.CGEvent()) {
                    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&cg));
                }
            }
        });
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
        let Some(bundle_id) = player.bundle_id() else {
            return Sent::Failed;
        };
        let target =
            NSAppleEventDescriptor::descriptorWithBundleIdentifier(&NSString::from_str(bundle_id));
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
                Player::Spotify => *b"ID  ",
                Player::Music | Player::YouTubeMusic | Player::Session => *b"pPIS",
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
                via: None,
                exact: true,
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

/// Separates the app id from the track in a session's [`Track::id`].
#[cfg(any(target_os = "windows", test))]
const ID_SEP: char = '\u{1f}';

/// The player and the app name shown for a Windows media session's AppUserModelID.
#[cfg(any(target_os = "windows", test))]
fn source_of(app_id: &str) -> (Player, Option<&'static str>) {
    /// Lower-case pieces of AppUserModelIDs (desktop apps often use their exe name; Firefox
    /// uses a hash of its install path, which isn't knowable, so only its name matches).
    const APPS: [(&str, &str); 19] = [
        ("msedge", "Edge"),
        ("microsoftedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vivaldi", "Vivaldi"),
        ("zen", "Zen"),
        ("thebrowsercompany", "Arc"),
        ("zunemusic", "Media Player"),
        ("zunevideo", "Films & TV"),
        ("applemusic", "Apple Music"),
        ("itunes", "iTunes"),
        ("vlc", "VLC"),
        ("foobar2000", "foobar2000"),
        ("musicbee", "MusicBee"),
        ("tidal", "TIDAL"),
        ("deezer", "Deezer"),
        ("amazonmusic", "Amazon Music"),
    ];
    let id = app_id.to_ascii_lowercase();
    if id.contains("spotify") {
        return (Player::Spotify, None);
    }
    let name = APPS
        .iter()
        .find(|(piece, _)| id.contains(piece))
        .map(|&(_, name)| name);
    (Player::Session, name)
}

/// A Windows media session as a track (`None` when it has nothing loaded).
#[cfg(any(target_os = "windows", test))]
fn session_track(s: launch_macos_ffi::MediaSession) -> Option<Track> {
    use launch_macos_ffi::MediaStatus;
    if s.status == MediaStatus::Stopped || s.title.trim().is_empty() {
        return None;
    }
    let (player, via) = source_of(&s.app_id);
    Some(Track {
        player,
        playing: s.status == MediaStatus::Playing,
        id: format!(
            "{}{ID_SEP}{}{ID_SEP}{}{ID_SEP}{}",
            s.app_id, s.title, s.artist, s.album
        ),
        title: s.title,
        artist: s.artist,
        album: s.album,
        duration: s.duration_secs,
        position: s.position_secs,
        via,
        exact: true,
    })
}

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::Mutex;

    use launch_macos_ffi::MediaCommand;

    use super::{Control, ID_SEP, Lookup, Player, choose, session_track};

    /// The app id of the session the last lookup chose: the buttons and the artwork are for it.
    static CHOSEN: Mutex<String> = Mutex::new(String::new());

    fn chosen() -> String {
        CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(super) fn lookup_sessions(recent: Option<Player>) -> Lookup {
        let answers = launch_macos_ffi::media_sessions()
            .into_iter()
            .filter_map(session_track)
            .map(Lookup::Track)
            .collect();
        let found = choose(answers, recent);
        *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = match &found {
            Lookup::Track(t) => t.id.split(ID_SEP).next().unwrap_or_default().to_owned(),
            _ => String::new(),
        };
        found
    }

    pub(super) fn control(_player: Player, control: Control) {
        let command = match control {
            Control::Previous => MediaCommand::Previous,
            Control::PlayPause => MediaCommand::PlayPause,
            Control::Next => MediaCommand::Next,
        };
        launch_macos_ffi::media_command(&chosen(), command);
    }

    pub(super) fn media_key(control: Control) {
        self::control(Player::Session, control);
    }

    pub(super) fn pids(_bundle_id: &str) -> Vec<i32> {
        Vec::new()
    }

    pub(super) fn artwork_bytes(_player: Player) -> Option<Vec<u8>> {
        launch_macos_ffi::media_thumbnail(&chosen())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::{Control, Lookup, Player};

    pub(super) fn lookup(_player: Player) -> Lookup {
        Lookup::Nothing
    }

    pub(super) fn control(_player: Player, _control: Control) {}

    pub(super) fn media_key(_control: Control) {}

    pub(super) fn pids(_bundle_id: &str) -> Vec<i32> {
        Vec::new()
    }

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
            via: (player == Player::YouTubeMusic).then_some("Zen"),
            exact: player != Player::YouTubeMusic,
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
    fn a_youtube_music_tab_beats_paused_players_but_not_playing_ones() {
        let tab = || track(Player::YouTubeMusic, false);
        assert_eq!(
            picked(&choose(
                vec![track(Player::Music, false), tab()],
                Some(Player::Music)
            )),
            Some(Player::YouTubeMusic)
        );
        assert_eq!(
            picked(&choose(vec![track(Player::Music, true), tab()], None)),
            Some(Player::Music)
        );
    }

    #[test]
    fn youtube_music_tab_titles() {
        let parse = parse_youtube_music;
        assert_eq!(
            parse("Weightless - YouTube Music"),
            Some(("Weightless".into(), String::new()))
        );
        assert_eq!(
            parse("▶ Song Name • The Artist - YouTube Music"),
            Some(("Song Name".into(), "The Artist".into()))
        );
        // A song title with its own dash stays whole.
        assert_eq!(
            parse("Clair de Lune - Remastered - YouTube Music"),
            Some(("Clair de Lune - Remastered".into(), String::new()))
        );
        assert_eq!(parse("YouTube Music"), None, "home page, nothing loaded");
        assert_eq!(
            parse("Some video - YouTube"),
            None,
            "plain YouTube isn't the player"
        );
        assert_eq!(parse("Inbox (3) - Gmail"), None);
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
    fn windows_sessions_name_their_app() {
        assert_eq!(source_of("Spotify.exe"), (Player::Spotify, None));
        assert_eq!(
            source_of("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            (Player::Spotify, None)
        );
        assert_eq!(source_of("Chrome"), (Player::Session, Some("Chrome")));
        assert_eq!(source_of("MSEdge"), (Player::Session, Some("Edge")));
        assert_eq!(
            source_of("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            (Player::Session, Some("Media Player"))
        );
        assert_eq!(source_of("308046B0AF4A39CB"), (Player::Session, None));
    }

    #[test]
    fn windows_sessions_become_tracks() {
        use launch_macos_ffi::{MediaSession, MediaStatus};
        let session = |status, title: &str| MediaSession {
            app_id: "Chrome".into(),
            status,
            title: title.into(),
            artist: "Artist".into(),
            album: String::new(),
            duration_secs: 180.0,
            position_secs: 42.0,
        };
        let t = session_track(session(MediaStatus::Playing, "Song")).expect("a track");
        assert!(t.playing && t.exact);
        assert_eq!((t.player, t.via), (Player::Session, Some("Chrome")));
        assert_eq!(t.id.split(ID_SEP).next(), Some("Chrome"));
        assert_eq!((t.duration, t.position), (180.0, 42.0));
        let paused = session_track(session(MediaStatus::Paused, "Song")).expect("a track");
        assert!(!paused.playing);
        assert!(session_track(session(MediaStatus::Stopped, "Song")).is_none());
        assert!(session_track(session(MediaStatus::Playing, "  ")).is_none());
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
