//! README demos for Launch: the real launcher, recorded headless (see `demos/record.sh`),
//! framed on a quiet backdrop with a one-line caption and the keys being pressed.
//!
//! One binary, one demo per run: `--demo answers|clipboard|snippets|define|emoji|system|ports|themes`.
//! The keycaps come from the same input scripts the recordings were made with
//! (`demos/scripts/*.json`), so they always land on the frame where the UI reacts.
use fframes::{
    AudioMap, Clip, Color, Duration, FFramesContext, FFramesSyncedVideoFrame, Frame, Svgr,
    Transform, Video,
    animation::{AnimationRuntime, Easing},
    include_media_dir,
};

// Fonts and theme stills are compiled in; the recordings (footage/*.mp4) are read at
// runtime in main.rs, since compiled-in media can't hold video.
include_media_dir!(pub struct LaunchDemosMedia, "media");

pub const WIDTH: usize = 1200;
pub const HEIGHT: usize = 750;

const FONT: &str = "DM Sans";
const WEIGHT: u16 = 500;

/// The recordings are the launcher window at 2x: 750 x 474 points.
const REC_W: f32 = 1500.0;
const REC_H: f32 = 948.0;
const WIN_W: f32 = 900.0;
const WIN_H: f32 = WIN_W * REC_H / REC_W;
const WIN_X: f32 = (WIDTH as f32 - WIN_W) / 2.0;
const WIN_Y: f32 = 104.0;
const WIN_R: f32 = 9.0;
/// Caption block, left-aligned with the window.
const KICKER_Y: f32 = 46.0;
const HEADLINE_Y: f32 = 82.0;
/// Centre line of the keycap row under the window.
const CAPS_Y: f32 = WIN_Y + WIN_H + 36.0;

/// The recordings start 0.1 s into their scripts (`--start 0.1` in record.sh).
const REC_START: f32 = 0.1;
/// ⌥Space summons the window; the recording starts once it has landed.
const INTRO: f32 = 0.75;
/// Esc dismisses it, and the GIF loops back to the summon.
const OUTRO: f32 = 0.85;

/// Tokyo Night, Launch's default theme.
const BG: Theme = Theme { bg: (0x1a, 0x1b, 0x26), fg: (0xc0, 0xca, 0xf5), accent: (0x7a, 0xa2, 0xf7) };

#[derive(Clone, Copy, Debug)]
struct Theme {
    bg: (u8, u8, u8),
    fg: (u8, u8, u8),
    accent: (u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demo {
    Answers,
    Clipboard,
    Snippets,
    Define,
    Emoji,
    System,
    Ports,
    Themes,
}

impl Demo {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "answers" => Demo::Answers,
            "clipboard" => Demo::Clipboard,
            "snippets" => Demo::Snippets,
            "define" => Demo::Define,
            "emoji" => Demo::Emoji,
            "system" => Demo::System,
            "ports" => Demo::Ports,
            "themes" => Demo::Themes,
            _ => return None,
        })
    }

    fn file(self) -> &'static str {
        match self {
            Demo::Answers => "answers.mp4",
            Demo::Clipboard => "clipboard.mp4",
            Demo::Snippets => "snippets.mp4",
            Demo::Define => "define.mp4",
            Demo::Emoji => "emoji.mp4",
            Demo::System => "system.mp4",
            Demo::Ports => "ports.mp4",
            Demo::Themes => "",
        }
    }

    fn script(self) -> &'static str {
        match self {
            Demo::Answers => include_str!("../../scripts/answers.json"),
            Demo::Clipboard => include_str!("../../scripts/clipboard.json"),
            Demo::Snippets => include_str!("../../scripts/snippets.json"),
            Demo::Define => include_str!("../../scripts/define.json"),
            Demo::Emoji => include_str!("../../scripts/emoji.json"),
            Demo::System => include_str!("../../scripts/system.json"),
            Demo::Ports => include_str!("../../scripts/ports.json"),
            Demo::Themes => r#"{"events": []}"#,
        }
    }

    /// (kicker, headline): what it is, then what you'd say about it to a friend.
    fn caption(self) -> (&'static str, &'static str) {
        match self {
            Demo::Answers => ("ANSWERS", "Math, units, currency and dates as you type"),
            Demo::Clipboard => ("CLIPBOARD HISTORY", "Everything you copied, with a preview"),
            Demo::Snippets => ("SNIPPETS", "Saved text with keywords, dates and placeholders"),
            Demo::Define => ("DICTIONARY", "Look a word up without leaving the keyboard"),
            Demo::Emoji => ("EMOJI & SYMBOLS", "Find any emoji by name"),
            Demo::System => ("SYSTEM MONITOR", "What's using your CPU and memory"),
            Demo::Ports => ("OPEN PORTS", "What's listening, and who owns it"),
            Demo::Themes => ("THEMES", ""),
        }
    }
}

/// One drawn key: an SVG glyph (24-unit box) or a short word.
#[derive(Clone, Copy, Debug)]
enum Cap {
    Glyph(&'static str),
    Word(&'static str),
}

// Glyph outlines from Lucide (ISC licence), 24 x 24, stroked.
const G_CMD: &str = "M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3";
const G_OPTION: &str = "M3 3h6l6 18h6 M14 3h7";
const G_DOWN: &str = "M12 5v14 M19 12l-7 7-7-7";
const G_UP: &str = "M12 19V5 M5 12l7-7 7 7";
const G_RIGHT: &str = "M5 12h14 M12 5l7 7-7 7";
const G_LEFT: &str = "M19 12H5 M12 19l-7-7 7-7";
const G_RETURN: &str = "M20 4v7a4 4 0 0 1-4 4H4 M9 10l-5 5 5 5";
const G_DELETE: &str = "M10 5a2 2 0 0 0-1.344.519l-6.328 5.74a1 1 0 0 0 0 1.481l6.328 5.741A2 2 0 0 0 10 19h10a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2z M12 9l6 6 M18 9l-6 6";

/// Keys pressed at one moment of the GIF.
#[derive(Clone, Debug)]
struct Press {
    at: f32,
    caps: Vec<Cap>,
}

fn key_caps(event: &serde_json::Value) -> Option<Vec<Cap>> {
    let name = event["name"].as_str()?;
    let mut caps = Vec::new();
    if event["cmd"].as_bool() == Some(true) {
        caps.push(Cap::Glyph(G_CMD));
    }
    caps.push(match name {
        "Down" => Cap::Glyph(G_DOWN),
        "Up" => Cap::Glyph(G_UP),
        "Right" => Cap::Glyph(G_RIGHT),
        "Left" => Cap::Glyph(G_LEFT),
        "Enter" => Cap::Glyph(G_RETURN),
        "Backspace" => Cap::Glyph(G_DELETE),
        "Escape" => Cap::Word("esc"),
        "a" => Cap::Word("A"),
        _ => return None,
    });
    Some(caps)
}

/// Eased 0 -> 1 progress of a tween that starts at a time only known at runtime.
struct Tween {
    runtime: AnimationRuntime,
}

impl Tween {
    fn new(duration: f32, easing: Easing) -> Self {
        Self { runtime: AnimationRuntime::new(duration, &easing) }
    }

    fn at(&self, elapsed: f32) -> f32 {
        if elapsed <= 0.0 {
            0.0
        } else if elapsed >= self.runtime.get_duration() {
            1.0
        } else {
            self.runtime.solve(&elapsed)
        }
    }
}

const SPRING_SNAPPY: Easing = Easing::Spring { mass: 1.0, stiffness: 300.0, damping: 24.0 };

pub struct LaunchDemosVideo<'a> {
    pub media: &'a LaunchDemosMedia,
    demo: Demo,
    clip: Clip<'static>,
    /// Seconds the recording plays.
    clip_len: f32,
    presses: Vec<Press>,
    land: Tween,
    leave: Tween,
    pop: Tween,
    fade: Tween,
    swap: Tween,
}

impl std::fmt::Debug for LaunchDemosVideo<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchDemosVideo").field("demo", &self.demo).finish()
    }
}

/// The theme tour: each bundled theme, as Launch draws it.
const THEMES: [(&str, &str, Theme); 5] = [
    ("theme-root.png", "Tokyo Night", BG),
    ("theme-night-city.png", "Night City", Theme { bg: (0x0a, 0x0a, 0x12), fg: (0xe6, 0xe8, 0xf5), accent: (0xff, 0x2a, 0x6d) }),
    ("theme-light.png", "Light", Theme { bg: (0xf4, 0xf4, 0xf5), fg: (0x1d, 0x1d, 0x20), accent: (0x2f, 0x6f, 0xd6) }),
    ("theme-graphite.png", "Graphite", Theme { bg: (0x1e, 0x1e, 0x21), fg: (0xed, 0xed, 0xef), accent: (0x7a, 0xa2, 0xff) }),
    ("theme-adventure.png", "Adventure", Theme { bg: (0x04, 0x04, 0x04), fg: (0xfe, 0xff, 0xff), accent: (0xee, 0xbb, 0x6e) }),
];
const THEME_HOLD: f32 = 1.7;
const THEME_SWAP: f32 = 0.45;

impl<'a> LaunchDemosVideo<'a> {
    pub fn new(media: &'a LaunchDemosMedia, demo: Demo) -> Self {
        let script: serde_json::Value =
            serde_json::from_str(demo.script()).unwrap_or(serde_json::Value::Null);
        let events = script["events"].as_array().cloned().unwrap_or_default();
        let end = events
            .iter()
            .find(|e| e["type"] == "mark" && e["name"] == "end")
            .and_then(|e| e["t"].as_f64())
            .unwrap_or(1.0) as f32;
        // One frame short of the file's end, so the last frame always decodes.
        let clip_len = (end - REC_START - 1.0 / 30.0).max(0.0);

        let mut presses = vec![Press { at: 0.05, caps: vec![Cap::Glyph(G_OPTION), Cap::Word("space")] }];
        let mut last_at = f32::NEG_INFINITY;
        for e in &events {
            if e["type"] != "key" {
                continue;
            }
            let t = e["t"].as_f64().unwrap_or(0.0) as f32;
            // Before the recording starts (clearing the scene's query) or a chord's second key.
            if t < REC_START || t - last_at < 0.1 {
                continue;
            }
            if let Some(caps) = key_caps(e) {
                presses.push(Press { at: INTRO + t - REC_START, caps });
                last_at = t;
            }
        }
        if demo != Demo::Themes {
            presses.push(Press { at: INTRO + clip_len + 0.05, caps: vec![Cap::Word("esc")] });
        }

        Self {
            media,
            demo,
            clip: Clip::new(demo.file(), 0.0..f64::from(clip_len)).at(INTRO),
            clip_len,
            presses,
            land: Tween::new(0.6, Easing::Spring { mass: 1.0, stiffness: 220.0, damping: 22.0 }),
            leave: Tween::new(0.26, Easing::EaseIn),
            pop: Tween::new(0.35, SPRING_SNAPPY),
            fade: Tween::new(0.18, Easing::EaseIn),
            swap: Tween::new(THEME_SWAP, Easing::EaseInOut),
        }
    }

    fn total(&self) -> f32 {
        if self.demo == Demo::Themes {
            THEME_HOLD * THEMES.len() as f32
        } else {
            INTRO + self.clip_len + OUTRO
        }
    }

    fn backdrop(&self, t: f32, theme: Theme) -> Svgr<'_> {
        // One slow orbit per loop, so the last frame meets the first.
        let phase = std::f32::consts::TAU * t / self.total();
        let (gx, gy) = (WIDTH as f32 * 0.72 + 70.0 * phase.cos(), HEIGHT as f32 * 0.18 + 40.0 * phase.sin());
        let base = hex(mix(theme.bg, (0, 0, 0), if luma(theme.bg) > 0.5 { 0.04 } else { 0.28 }));
        let glow = hex(theme.accent);
        fframes::svgr!(
            <g>
                <defs>
                    <radialGradient id="glow" cx="0.5" cy="0.5" r="0.5">
                        <stop offset="0" stop-color={glow.clone()} stop-opacity="0.22" />
                        <stop offset="1" stop-color={glow.clone()} stop-opacity="0" />
                    </radialGradient>
                </defs>
                <rect width={WIDTH} height={HEIGHT} fill={base.clone()} />
                <circle cx={gx} cy={gy} r="560" fill="url(#glow)" />
            </g>
        )
    }

    fn caption(&self, kicker: &'a str, headline: &'a str, theme: Theme, opacity: f32) -> Svgr<'a> {
        let accent = hex(theme.accent);
        let fg = hex(theme.fg);
        fframes::svgr!(
            <g opacity={opacity}>
                <text x={WIN_X + 2.0} y={KICKER_Y} font-family={FONT} font-size="15" font-weight={WEIGHT}
                    letter-spacing="2.6" fill={accent}>
                    {kicker}
                </text>
                <text x={WIN_X} y={HEADLINE_Y} font-family={FONT} font-size="27" font-weight={WEIGHT}
                    letter-spacing="-0.3" fill={fg}>
                    {headline}
                </text>
            </g>
        )
    }

    /// The launcher window: its shadow, the image clipped to rounded corners, a hairline edge.
    fn window(&self, href: Svgr<'a>, scale: f32, lift: f32, opacity: f32, light: bool) -> Svgr<'a> {
        let (cx, cy) = (WIN_X + WIN_W / 2.0, WIN_Y + WIN_H / 2.0);
        let transform = scale_about(cx, cy, scale, lift);
        let edge = if light { "#00000022" } else { "#ffffff1f" };
        fframes::svgr!(
            <g transform={transform} opacity={opacity}>
                <defs>
                    <filter id="shadow" x="-20%" y="-20%" width="140%" height="150%">
                        <feDropShadow dx="0" dy="18" stdDeviation="22" flood-color="#000" flood-opacity="0.5" />
                    </filter>
                    <clipPath id="win">
                        <rect x={WIN_X} y={WIN_Y} width={WIN_W} height={WIN_H} rx={WIN_R} />
                    </clipPath>
                </defs>
                <rect x={WIN_X} y={WIN_Y} width={WIN_W} height={WIN_H} rx={WIN_R} fill="#000" filter="url(#shadow)" />
                <g clip-path="url(#win)">{href}</g>
                <rect x={WIN_X + 0.5} y={WIN_Y + 0.5} width={WIN_W - 1.0} height={WIN_H - 1.0} rx={WIN_R}
                    fill="none" stroke={edge} stroke-width="1" />
            </g>
        )
    }

    fn keycaps(&self, t: f32, theme: Theme) -> Vec<Svgr<'a>> {
        let mut out = Vec::new();
        for (i, press) in self.presses.iter().enumerate() {
            let since = t - press.at;
            if since < 0.0 {
                continue;
            }
            // Shown until the next press arrives, at most 0.9 s, then a quick fade.
            let next = self.presses.get(i + 1).map_or(f32::INFINITY, |n| n.at);
            let gone_at = (press.at + 0.9).min(next - 0.02);
            let fade = 1.0 - self.fade.at(t - gone_at);
            if fade <= 0.0 {
                continue;
            }
            let pop = self.pop.at(since);
            let opacity = (pop * 1.6).min(1.0) * fade;
            let scale = 0.82 + 0.18 * pop;
            out.push(cap_row(&press.caps, scale, opacity, theme));
        }
        out
    }
}

fn cap_width(cap: Cap) -> f32 {
    match cap {
        Cap::Glyph(_) => 44.0,
        Cap::Word(w) => 26.0 + 10.5 * w.len() as f32,
    }
}

fn cap_row<'a>(caps: &[Cap], scale: f32, opacity: f32, theme: Theme) -> Svgr<'a> {
    const H: f32 = 44.0;
    const GAP: f32 = 8.0;
    let total: f32 = caps.iter().map(|c| cap_width(*c)).sum::<f32>() + GAP * (caps.len() as f32 - 1.0);
    let light = luma(theme.bg) > 0.5;
    let face = hex(if light { (0xff, 0xff, 0xff) } else { mix(theme.bg, (0xff, 0xff, 0xff), 0.08) });
    let rim = hex(if light { (0xc8, 0xc8, 0xce) } else { mix(theme.bg, (0xff, 0xff, 0xff), 0.2) });
    let base = hex(if light { (0xb4, 0xb4, 0xbc) } else { mix(theme.bg, (0, 0, 0), 0.45) });
    let ink = hex(theme.fg);
    let mut x = WIDTH as f32 / 2.0 - total / 2.0;
    let mut keys = Vec::new();
    for cap in caps {
        let w = cap_width(*cap);
        let label = match cap {
            Cap::Glyph(d) => fframes::svgr!(
                <path d={*d} transform={Transform { scale: (20.0_f32 / 24.0).into(), ..Transform::translate(x + w / 2.0 - 10.0, CAPS_Y - H / 2.0 + 10.0) }}
                    fill="none" stroke={ink.clone()} stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" />
            ),
            Cap::Word(word) => fframes::svgr!(
                <text x={x + w / 2.0} y={CAPS_Y + 6.0} font-family={FONT} font-size="17" font-weight={WEIGHT}
                    fill={ink.clone()} text-anchor="middle">
                    {*word}
                </text>
            ),
        };
        keys.push(fframes::svgr!(
            <g>
                <rect x={x} y={CAPS_Y - H / 2.0 + 3.0} width={w} height={H} rx="9" fill={base.clone()} />
                <rect x={x} y={CAPS_Y - H / 2.0} width={w} height={H} rx="9" fill={face.clone()} stroke={rim.clone()} stroke-width="1" />
                {label}
            </g>
        ));
        x += w + GAP;
    }
    let (cx, cy) = (WIDTH as f32 / 2.0, CAPS_Y);
    let transform = scale_about(cx, cy, scale, 0.0);
    fframes::svgr!(<g transform={transform} opacity={opacity}>{keys}</g>)
}

/// Scales by `s` around (cx, cy), then moves down by `lift` (SVG applies translate, then scale).
fn scale_about(cx: f32, cy: f32, s: f32, lift: f32) -> Transform {
    Transform { scale: s.into(), ..Transform::translate(cx * (1.0 - s), cy * (1.0 - s) + lift) }
}

fn mix(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let l = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    (l(a.0, b.0), l(a.1, b.1), l(a.2, b.2))
}

fn mix_theme(a: Theme, b: Theme, t: f32) -> Theme {
    Theme { bg: mix(a.bg, b.bg, t), fg: mix(a.fg, b.fg, t), accent: mix(a.accent, b.accent, t) }
}

fn luma(c: (u8, u8, u8)) -> f32 {
    (0.2126 * f32::from(c.0) + 0.7152 * f32::from(c.1) + 0.0722 * f32::from(c.2)) / 255.0
}

fn hex(c: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

impl Video for LaunchDemosVideo<'_> {
    const FPS: usize = 20;
    const WIDTH: usize = WIDTH;
    const HEIGHT: usize = HEIGHT;
    const BACKGROUND_COLOR: Color = Color::BLACK;

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::none()
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(self.total())
    }

    fn render_frame<'a>(&'a self, frame: Frame, ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        if self.demo == Demo::Themes {
            return self.render_themes(&frame, ctx, t);
        }

        // The recording: frozen on its first frame while the window lands, playing, then
        // frozen on its last frame while it leaves.
        let image = if t < INTRO {
            frame.video_frame_at(ctx, self.demo.file(), 0.0, None).map(|f| f.into_image())
        } else if t < INTRO + self.clip_len {
            self.clip.image(&frame, ctx)
        } else {
            frame
                .video_frame_at(ctx, self.demo.file(), f64::from(self.clip_len), None)
                .map(|f| f.into_image())
        };
        let shot = image.map(|img| {
            fframes::svgr!(<image href={img.href()} x={WIN_X} y={WIN_Y} width={WIN_W} height={WIN_H} />)
        });

        let land = self.land.at(t - 0.12);
        let leave = self.leave.at(t - (INTRO + self.clip_len + 0.12));
        let scale = (0.955 + 0.045 * land) - 0.025 * leave;
        let lift = 22.0 * (1.0 - land) - 10.0 * leave;
        let opacity = (land * 1.4).min(1.0) * (1.0 - leave);

        let (kicker, headline) = self.demo.caption();
        let caption_in = frame.animate(&fframes::timeline!(at 0.2 => 0.6, animate 0.0_f32 => 1.0, Easing::EaseOut));

        let backdrop = self.backdrop(t, BG);
        let caption = self.caption(kicker, headline, BG, caption_in);
        let window = self.window(shot.unwrap_or_default(), scale, lift, opacity, false);
        let caps = self.keycaps(t, BG);
        fframes::svgr!(
            <svg xmlns="http://www.w3.org/2000/svg" viewBox={format!("0 0 {WIDTH} {HEIGHT}")} width={WIDTH} height={HEIGHT}>
                {backdrop}
                {caption}
                {window}
                {caps}
            </svg>
        )
    }
}

impl<'v> LaunchDemosVideo<'v> {
    fn render_themes<'a>(&'a self, _frame: &Frame, ctx: &FFramesContext<'a, '_>, t: f32) -> Svgr<'a> {
        let n = THEMES.len();
        let slot = ((t / THEME_HOLD) as usize).min(n - 1);
        let into = t - slot as f32 * THEME_HOLD;
        // The last THEME_SWAP seconds of each hold cross-fade into the next theme (the last
        // one back into the first, so the GIF loops).
        let swap = self.swap.at(into - (THEME_HOLD - THEME_SWAP));
        let (cur, next) = (THEMES[slot], THEMES[(slot + 1) % n]);
        let theme = mix_theme(cur.2, next.2, swap);

        let shot = |file: &'a str, opacity: f32| -> Svgr<'a> {
            match ctx.get_image(file) {
                Some(img) => fframes::svgr!(
                    <image href={img.href()} x={WIN_X} y={WIN_Y} width={WIN_W} height={WIN_H} opacity={opacity} />
                ),
                None => Svgr::empty(),
            }
        };
        let images = fframes::svgr!(<g>{shot(cur.0, 1.0)}{shot(next.0, swap)}</g>);
        // A small settle as each theme arrives.
        let scale = 1.0 - 0.012 * (swap * std::f32::consts::PI).sin();

        let backdrop = self.backdrop(t, theme);
        let kicker = self.caption("THEMES", "", theme, 1.0);
        let fg = hex(theme.fg);
        let names = fframes::svgr!(
            <g font-family={FONT} font-size="27" font-weight={WEIGHT} letter-spacing="-0.3" fill={fg.clone()}>
                <text x={WIN_X} y={HEADLINE_Y - 14.0 * swap} opacity={1.0 - swap}>{cur.1}</text>
                <text x={WIN_X} y={HEADLINE_Y + 14.0 * (1.0 - swap)} opacity={swap}>{next.1}</text>
            </g>
        );
        let note = fframes::svgr!(
            <text x={WIN_X + WIN_W} y={HEADLINE_Y} font-family={FONT} font-size="16" font-weight={WEIGHT}
                fill={fg.clone()} opacity="0.6" text-anchor="end">
                "or any Ghostty theme"
            </text>
        );
        let accent = hex(theme.accent);
        let dots: Vec<Svgr<'a>> = (0..n)
            .map(|i| {
                let on = if i == slot { 1.0 - swap } else if i == (slot + 1) % n { swap } else { 0.0 };
                let x = WIDTH as f32 / 2.0 + (i as f32 - (n as f32 - 1.0) / 2.0) * 22.0;
                let w = 8.0 + 14.0 * on;
                fframes::svgr!(
                    <g>
                        <rect x={x - w / 2.0} y={CAPS_Y - 4.0} width={w} height="8" rx="4" fill={fg.clone()} opacity={0.25 * (1.0 - on)} />
                        <rect x={x - w / 2.0} y={CAPS_Y - 4.0} width={w} height="8" rx="4" fill={accent.clone()} opacity={on} />
                    </g>
                )
            })
            .collect();
        let window = self.window(images, scale, 0.0, 1.0, luma(theme.bg) > 0.5);
        fframes::svgr!(
            <svg xmlns="http://www.w3.org/2000/svg" viewBox={format!("0 0 {WIDTH} {HEIGHT}")} width={WIDTH} height={HEIGHT}>
                {backdrop}
                {kicker}
                {names}
                {note}
                {window}
                {dots}
            </svg>
        )
    }
}
