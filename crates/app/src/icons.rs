use rune::{Color, El, LineCap, Shape, el};

const VIEW_BOX: f32 = 24.0;
const BASE_STROKE_24: f32 = 1.7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Some glyphs are only used by macOS- or Linux-only commands.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub enum Glyph {
    Gear,        // Settings General & Launch Settings
    Palette,     // Themes & Cycle Theme
    Clipboard,   // Clipboard History
    Code,        // Snippets
    Terminal,    // Commands
    Sliders,     // Advanced
    Info,        // About
    Plus,        // New Snippet / Add
    Document,    // File clipboard item
    Link,        // Link clipboard item
    Image,       // Image clipboard item
    TextLines,   // Text clipboard item
    ChevronLeft, // Back button
    Check,       // About privacy guarantees
    Search,      // Settings sidebar search field
    Globe,       // Web search & Quicklinks
    Cup,         // Caffeinate
    Notch,       // Settings → Notch
    Eye,         // Clipboard Preview
    Download,    // Import from Raycast
    Expand,      // Clipboard Quick Look
    Power,       // Shut Down
    Restart,     // Restart
    LogOut,      // Log Out
    Moon,        // Sleep
    Monitor,     // Start Screen Saver
    Trash,       // Empty Trash
    XCircle,     // Quit All Apps
    EyeOff,      // Hide All Apps
    Speaker,     // Notch volume
    SpeakerOff,  // Notch volume, muted
    Sun,         // Notch brightness
    Activity,    // System Monitor
    Play,        // Notch now playing
    Pause,       // Notch now playing
    Previous,    // Notch now playing
    Next,        // Notch now playing
    Music,       // Notch now playing, no artwork
    Book,        // Define Word / Dictionary
    Calendar,    // My Schedule
    /// Search Emoji & Symbols (kept for the glyph sheet; wired when emoji search ships).
    #[allow(dead_code)]
    Smile,
    /// Category grid filter (kept for the glyph sheet; wired when emoji search ships).
    #[allow(dead_code)]
    Grid,
    Sparkle,   // Quick AI
    PlayPause, // Notch now playing, state unknown (browser tab)
    Shield,    // Permissions
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Window, // Hyprland window switcher
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Keyboard, // Hyprland key bindings & keyboard layouts
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Lock, // Linux Lock Screen
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Spaces, // Spaces (yabai desktops)
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Rotate, // Spaces Arrange: rotate
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    FlipH, // Spaces Arrange: flip left and right
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    FlipV, // Spaces Arrange: flip top and bottom
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Balance, // Spaces Arrange: balance sizes
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Split, // Spaces Arrange: change split direction
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Float, // Spaces Arrange: float or tile a window
}

impl Glyph {
    #[cfg(test)]
    const ALL: [Glyph; 55] = [
        Glyph::Gear,
        Glyph::Palette,
        Glyph::Clipboard,
        Glyph::Code,
        Glyph::Terminal,
        Glyph::Sliders,
        Glyph::Info,
        Glyph::Plus,
        Glyph::Document,
        Glyph::Link,
        Glyph::Image,
        Glyph::TextLines,
        Glyph::ChevronLeft,
        Glyph::Check,
        Glyph::Search,
        Glyph::Globe,
        Glyph::Cup,
        Glyph::Notch,
        Glyph::Eye,
        Glyph::Download,
        Glyph::Expand,
        Glyph::Power,
        Glyph::Restart,
        Glyph::LogOut,
        Glyph::Moon,
        Glyph::Monitor,
        Glyph::Trash,
        Glyph::XCircle,
        Glyph::EyeOff,
        Glyph::Speaker,
        Glyph::SpeakerOff,
        Glyph::Sun,
        Glyph::Activity,
        Glyph::Play,
        Glyph::Pause,
        Glyph::Previous,
        Glyph::Next,
        Glyph::Music,
        Glyph::Book,
        Glyph::Calendar,
        Glyph::Smile,
        Glyph::Grid,
        Glyph::Sparkle,
        Glyph::PlayPause,
        Glyph::Shield,
        Glyph::Window,
        Glyph::Keyboard,
        Glyph::Lock,
        Glyph::Spaces,
        Glyph::Rotate,
        Glyph::FlipH,
        Glyph::FlipV,
        Glyph::Balance,
        Glyph::Split,
        Glyph::Float,
    ];
}

/// Builds a crisp 24×24 vector [`Shape`] for `glyph`.
///
/// Rune's `Shape::view_box` stretches path coordinates to the element size while keeping stroke
/// widths in screen points, so `stroke_w` scales with `size` (matching `1.7` at `24×24` and
/// staying legible without smudging at `12–14pt`).
fn glyph_shape(glyph: Glyph, size: f32, color: Color) -> Shape {
    let stroke_w = (size * (BASE_STROKE_24 / VIEW_BOX)).clamp(1.15, 2.2);
    let shape = Shape::new().view_box(VIEW_BOX, VIEW_BOX);

    match glyph {
        Glyph::Gear => shape.stroke_svg(
            "M 15 12 A 3 3 0 1 0 9 12 A 3 3 0 1 0 15 12 Z \
             M 18.2 12 A 6.2 6.2 0 1 0 5.8 12 A 6.2 6.2 0 1 0 18.2 12 Z \
             M 12 3.2 V 5.8 \
             M 12 18.2 V 20.8 \
             M 3.2 12 H 5.8 \
             M 18.2 12 H 20.8 \
             M 5.8 5.8 L 7.6 7.6 \
             M 18.2 5.8 L 16.4 7.6 \
             M 18.2 18.2 L 16.4 16.4 \
             M 5.8 18.2 L 7.6 16.4",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Palette => shape
            .stroke_svg(
                "M 12 3.5 A 8.5 8.5 0 0 0 3.5 12 A 8.5 8.5 0 0 0 12 20.5 \
                 C 13.6 20.5 14.5 19.6 14.5 18.4 \
                 C 14.5 17.7 14.2 17.2 13.9 16.8 \
                 C 13.6 16.3 13.9 15.5 14.8 15.5 \
                 H 16.8 A 3.7 3.7 0 0 0 20.5 11.8 \
                 C 20.5 7.1 16.7 3.5 12 3.5 Z",
                stroke_w,
                LineCap::Round,
                color,
            )
            .fill_svg(&circle_svg(8.2, 10.5, 1.15), color)
            .fill_svg(&circle_svg(11.4, 7.6, 1.15), color)
            .fill_svg(&circle_svg(15.4, 9.5, 1.15), color),
        Glyph::Clipboard => shape.stroke_svg(
            "M 9.2 4.8 C 9.2 3.9 9.9 3.2 10.8 3.2 H 13.2 \
             C 14.1 3.2 14.8 3.9 14.8 4.8 V 5.6 \
             C 14.8 6.4 14.1 7 13.2 7 H 10.8 \
             C 9.9 7 9.2 6.4 9.2 5.6 Z \
             M 14.8 5.2 H 17 C 18 5.2 18.8 6 18.8 7 V 18.8 \
             C 18.8 19.8 18 20.6 17 20.6 H 7 \
             C 6 20.6 5.2 19.8 5.2 18.8 V 7 \
             C 5.2 6 6 5.2 7 5.2 H 9.2 \
             M 8.6 11.5 H 15.4 \
             M 8.6 15.5 H 13.4",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Code => shape.stroke_svg(
            "M 8.2 7.5 L 3.8 12 L 8.2 16.5 \
             M 15.8 7.5 L 20.2 12 L 15.8 16.5 \
             M 13.6 5.5 L 10.4 18.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Terminal => shape.stroke_svg(
            "M 5.5 4.5 H 18.5 C 19.6 4.5 20.5 5.4 20.5 6.5 V 17.5 \
             C 20.5 18.6 19.6 19.5 18.5 19.5 H 5.5 \
             C 4.4 19.5 3.5 18.6 3.5 17.5 V 6.5 \
             C 3.5 5.4 4.4 4.5 5.5 4.5 Z \
             M 7.2 9.5 L 10.2 12 L 7.2 14.5 \
             M 12.2 14.8 H 16.6",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Sliders => shape.stroke_svg(
            "M 4 6.5 H 7.5 M 11.5 6.5 H 20 \
             M 11.5 6.5 A 2 2 0 1 0 7.5 6.5 A 2 2 0 1 0 11.5 6.5 Z \
             M 4 12 H 13 M 17 12 H 20 \
             M 17 12 A 2 2 0 1 0 13 12 A 2 2 0 1 0 17 12 Z \
             M 4 17.5 H 8.5 M 12.5 17.5 H 20 \
             M 12.5 17.5 A 2 2 0 1 0 8.5 17.5 A 2 2 0 1 0 12.5 17.5 Z",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Info => shape
            .stroke_svg(
                "M 20.4 12 A 8.4 8.4 0 1 0 3.6 12 A 8.4 8.4 0 1 0 20.4 12 Z \
                 M 12 11.4 V 16.4",
                stroke_w,
                LineCap::Round,
                color,
            )
            .fill_svg(&circle_svg(12.0, 8.0, 1.15), color),
        Glyph::Plus => shape.stroke_svg(
            "M 12 5.5 V 18.5 M 5.5 12 H 18.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Document => shape.stroke_svg(
            "M 7.2 3.5 H 13.8 L 18.5 8.2 V 18.8 \
             C 18.5 19.7 17.7 20.5 16.8 20.5 H 7.2 \
             C 6.3 20.5 5.5 19.7 5.5 18.8 V 5.2 \
             C 5.5 4.3 6.3 3.5 7.2 3.5 Z \
             M 13.8 3.5 V 8.2 H 18.5 \
             M 8.8 13 H 15.2 \
             M 8.8 16.5 H 13.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Link => shape.stroke_svg(
            "M 9.8 8 H 7.5 A 4 4 0 0 0 7.5 16 H 9.8 \
             M 14.2 8 H 16.5 A 4 4 0 0 1 16.5 16 H 14.2 \
             M 8.5 12 H 15.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Image => shape
            .stroke_svg(
                "M 6 4.5 H 18 C 19.1 4.5 20 5.4 20 6.5 V 17.5 \
                 C 20 18.6 19.1 19.5 18 19.5 H 6 \
                 C 4.9 19.5 4 18.6 4 17.5 V 6.5 \
                 C 4 5.4 4.9 4.5 6 4.5 Z \
                 M 4.4 16.4 L 9.2 11.6 L 13 15.4 L 15.6 12.8 L 19.6 16.8",
                stroke_w,
                LineCap::Round,
                color,
            )
            .fill_svg(&circle_svg(8.6, 8.8, 1.3), color),
        Glyph::TextLines => shape.stroke_svg(
            "M 4.5 7 H 19.5 M 4.5 12 H 19.5 M 4.5 17 H 14",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::ChevronLeft => shape.stroke_svg(
            "M 14.8 5.8 L 8.6 12 L 14.8 18.2",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Check => shape.stroke_svg(
            "M 5.5 12.5 L 10 17 L 18.5 7.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Search => shape.stroke_svg(
            "M 17 10.5 A 6.5 6.5 0 1 0 4 10.5 A 6.5 6.5 0 1 0 17 10.5 Z \
             M 15.3 15.3 L 20 20",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Globe => shape.stroke_svg(
            "M 20.5 12 A 8.5 8.5 0 1 0 3.5 12 A 8.5 8.5 0 1 0 20.5 12 Z \
             M 3.5 12 H 20.5 \
             M 12 3.5 C 9.4 6 8.4 9 8.4 12 C 8.4 15 9.4 18 12 20.5 \
             M 12 3.5 C 14.6 6 15.6 9 15.6 12 C 15.6 15 14.6 18 12 20.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Notch => shape.stroke_svg(
            "M 5.5 5 H 9.2 V 6.3 C 9.2 7.3 9.9 8 10.9 8 H 13.1 C 14.1 8 14.8 7.3 14.8 6.3 V 5 \
             H 18.5 C 19.6 5 20.5 5.9 20.5 7 V 17 C 20.5 18.1 19.6 19 18.5 19 H 5.5 \
             C 4.4 19 3.5 18.1 3.5 17 V 7 C 3.5 5.9 4.4 5 5.5 5 Z",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Cup => shape.stroke_svg(
            "M 5 9.5 H 16 V 14.5 C 16 17.3 13.8 19.5 11 19.5 H 10 \
             C 7.2 19.5 5 17.3 5 14.5 Z \
             M 16 11 H 17.5 C 18.9 11 20 12.1 20 13.5 C 20 14.9 18.9 16 17.5 16 H 15.7 \
             M 8.5 3.8 C 8 4.6 9 5.4 8.5 6.4 \
             M 12 3.8 C 11.5 4.6 12.5 5.4 12 6.4",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Eye => shape.stroke_svg(
            "M 2.5 12 C 5.2 6.8 8.6 4.8 12 4.8 C 15.4 4.8 18.8 6.8 21.5 12 \
             C 18.8 17.2 15.4 19.2 12 19.2 C 8.6 19.2 5.2 17.2 2.5 12 Z \
             M 15 12 A 3 3 0 1 0 9 12 A 3 3 0 1 0 15 12 Z",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Expand => shape.stroke_svg(
            "M 14 4.5 H 19.5 V 10 \
             M 19.5 4.5 L 13.5 10.5 \
             M 10 19.5 H 4.5 V 14 \
             M 4.5 19.5 L 10.5 13.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Speaker => shape.stroke_svg(
            "M 4 9.5 H 7.5 L 12 5.5 V 18.5 L 7.5 14.5 H 4 Z \
             M 15.5 9 C 16.6 10.6 16.6 13.4 15.5 15 \
             M 18.2 6.6 C 20.6 9.8 20.6 14.2 18.2 17.4",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::SpeakerOff => shape.stroke_svg(
            "M 4 9.5 H 7.5 L 12 5.5 V 18.5 L 7.5 14.5 H 4 Z \
             M 15.5 9.5 L 20.5 14.5 \
             M 20.5 9.5 L 15.5 14.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Sun => shape.stroke_svg(
            "M 15.5 12 A 3.5 3.5 0 1 0 8.5 12 A 3.5 3.5 0 1 0 15.5 12 Z \
             M 12 3 V 5 M 12 19 V 21 M 3 12 H 5 M 19 12 H 21 \
             M 5.6 5.6 L 7 7 M 17 17 L 18.4 18.4 M 18.4 5.6 L 17 7 M 7 17 L 5.6 18.4",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Download => shape.stroke_svg(
            "M 12 4.5 V 15 \
             M 7.8 11.2 L 12 15.4 L 16.2 11.2 \
             M 4.5 16.2 V 18.2 C 4.5 19.2 5.3 20 6.3 20 H 17.7 \
             C 18.7 20 19.5 19.2 19.5 18.2 V 16.2",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Power => shape.stroke_svg(
            "M 12 3.5 V 11.5 \
             M 7.2 6.8 A 7.5 7.5 0 1 0 16.8 6.8",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Restart => shape.stroke_svg(
            "M 19.5 12 A 7.5 7.5 0 1 1 17.3 6.7 \
             M 17.5 3.5 V 7.5 H 13.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::LogOut => shape.stroke_svg(
            "M 9.5 4.5 H 6 C 4.9 4.5 4 5.4 4 6.5 V 17.5 C 4 18.6 4.9 19.5 6 19.5 H 9.5 \
             M 15.5 8 L 20 12 L 15.5 16 \
             M 9.5 12 H 19.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Moon => shape.stroke_svg(
            "M 19.2 14.2 A 7.5 7.5 0 0 1 9.8 4.8 A 7.5 7.5 0 1 0 19.2 14.2 Z",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Monitor => shape.stroke_svg(
            "M 4.5 4.5 H 19.5 C 20.3 4.5 21 5.2 21 6 V 15 C 21 15.8 20.3 16.5 19.5 16.5 H 4.5 \
             C 3.7 16.5 3 15.8 3 15 V 6 C 3 5.2 3.7 4.5 4.5 4.5 Z \
             M 12 16.5 V 20 \
             M 8.5 20 H 15.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Trash => shape.stroke_svg(
            "M 4.5 6.5 H 19.5 \
             M 9 6.5 V 4.5 C 9 3.9 9.4 3.5 10 3.5 H 14 C 14.6 3.5 15 3.9 15 4.5 V 6.5 \
             M 6.5 6.5 L 7.4 18.8 C 7.5 19.8 8.3 20.5 9.3 20.5 H 14.7 C 15.7 20.5 16.5 19.8 16.6 18.8 L 17.5 6.5 \
             M 10.2 10.5 V 16.5 \
             M 13.8 10.5 V 16.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::XCircle => shape.stroke_svg(
            "M 20.4 12 A 8.4 8.4 0 1 0 3.6 12 A 8.4 8.4 0 1 0 20.4 12 Z \
             M 9.2 9.2 L 14.8 14.8 \
             M 14.8 9.2 L 9.2 14.8",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Play => shape.fill_svg(
            "M 8 5.2 C 8 4.4 8.9 3.9 9.6 4.4 L 19 10.8 \
             C 19.6 11.2 19.6 12.8 19 13.2 L 9.6 19.6 \
             C 8.9 20.1 8 19.6 8 18.8 Z",
            color,
        ),
        Glyph::Pause => shape.fill_svg(
            "M 6.5 5 H 9.5 C 10 5 10.5 5.5 10.5 6 V 18 C 10.5 18.5 10 19 9.5 19 \
             H 6.5 C 6 19 5.5 18.5 5.5 18 V 6 C 5.5 5.5 6 5 6.5 5 Z \
             M 14.5 5 H 17.5 C 18 5 18.5 5.5 18.5 6 V 18 C 18.5 18.5 18 19 17.5 19 \
             H 14.5 C 14 19 13.5 18.5 13.5 18 V 6 C 13.5 5.5 14 5 14.5 5 Z",
            color,
        ),
        Glyph::Previous => shape.fill_svg(
            "M 12 7 C 12 6.2 11.1 5.8 10.5 6.3 L 4.3 11.2 C 3.8 11.6 3.8 12.4 4.3 12.8 \
             L 10.5 17.7 C 11.1 18.2 12 17.8 12 17 Z \
             M 20.5 7 C 20.5 6.2 19.6 5.8 19 6.3 L 12.8 11.2 C 12.3 11.6 12.3 12.4 12.8 12.8 \
             L 19 17.7 C 19.6 18.2 20.5 17.8 20.5 17 Z",
            color,
        ),
        Glyph::Next => shape.fill_svg(
            "M 12 7 C 12 6.2 12.9 5.8 13.5 6.3 L 19.7 11.2 C 20.2 11.6 20.2 12.4 19.7 12.8 \
             L 13.5 17.7 C 12.9 18.2 12 17.8 12 17 Z \
             M 3.5 7 C 3.5 6.2 4.4 5.8 5 6.3 L 11.2 11.2 C 11.7 11.6 11.7 12.4 11.2 12.8 \
             L 5 17.7 C 4.4 18.2 3.5 17.8 3.5 17 Z",
            color,
        ),
        Glyph::Music => shape
            .stroke_svg(
                "M 9 17.5 V 6.2 L 19 4.2 V 15.5",
                stroke_w,
                LineCap::Round,
                color,
            )
            .fill_svg(&circle_svg(6.8, 17.5, 2.3), color)
            .fill_svg(&circle_svg(16.8, 15.5, 2.3), color),
        Glyph::Book => shape.stroke_svg(
            "M 5 4.8 C 8.2 3.6 10.2 3.6 12 5 C 13.8 3.6 15.8 3.6 19 4.8 V 18.4 \
             C 15.8 17.2 13.8 17.2 12 18.6 C 10.2 17.2 8.2 17.2 5 18.4 Z \
             M 12 5 V 18.6",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Calendar => shape.stroke_svg(
            "M 5 6.5 H 19 V 19.5 H 5 Z \
             M 5 10.5 H 19 \
             M 9 4.5 V 8 \
             M 15 4.5 V 8",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::PlayPause => shape.fill_svg(
            "M 3.5 6.6 C 3.5 5.8 4.4 5.4 5 5.8 L 11.6 10.9 C 12.2 11.3 12.2 12.7 11.6 13.1 \
             L 5 18.2 C 4.4 18.6 3.5 18.2 3.5 17.4 Z \
             M 14.2 6 H 15.8 C 16.2 6 16.6 6.4 16.6 6.8 V 17.2 C 16.6 17.6 16.2 18 15.8 18 \
             H 14.2 C 13.8 18 13.4 17.6 13.4 17.2 V 6.8 C 13.4 6.4 13.8 6 14.2 6 Z \
             M 19.2 6 H 20.8 C 21.2 6 21.6 6.4 21.6 6.8 V 17.2 C 21.6 17.6 21.2 18 20.8 18 \
             H 19.2 C 18.8 18 18.4 17.6 18.4 17.2 V 6.8 C 18.4 6.4 18.8 6 19.2 6 Z",
            color,
        ),
        Glyph::Shield => shape.stroke_svg(
            "M 12 3.5 L 19 6.2 V 11.5 C 19 15.8 16.1 19 12 20.5 C 7.9 19 5 15.8 5 11.5 V 6.2 Z \
             M 9 12 L 11.2 14.2 L 15.2 9.8",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Activity => shape.stroke_svg(
            "M 3 12 H 7 L 9.5 5 L 14.5 19 L 17 12 H 21",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::EyeOff => shape.stroke_svg(
            "M 2.5 12 C 5.2 6.8 8.6 4.8 12 4.8 C 15.4 4.8 18.8 6.8 21.5 12 \
             C 18.8 17.2 15.4 19.2 12 19.2 C 8.6 19.2 5.2 17.2 2.5 12 Z \
             M 4.2 4.2 L 19.8 19.8",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Smile => shape
            .stroke_svg(
                "M 20.5 12 A 8.5 8.5 0 1 0 3.5 12 A 8.5 8.5 0 1 0 20.5 12 Z \
                 M 8.4 14.2 C 9.5 16.4 14.5 16.4 15.6 14.2",
                stroke_w,
                LineCap::Round,
                color,
            )
            .fill_svg(&circle_svg(9.1, 9.8, 1.1), color)
            .fill_svg(&circle_svg(14.9, 9.8, 1.1), color),
        Glyph::Grid => shape.stroke_svg(
            "M 5.6 4.2 H 18.4 C 19.3 4.2 20 4.9 20 5.8 V 18.2 \
             C 20 19.1 19.3 19.8 18.4 19.8 H 5.6 \
             C 4.7 19.8 4 19.1 4 18.2 V 5.8 \
             C 4 4.9 4.7 4.2 5.6 4.2 Z \
             M 9.3 4.2 V 19.8 \
             M 14.7 4.2 V 19.8 \
             M 4 9.4 H 20 \
             M 4 14.6 H 20",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Sparkle => shape.stroke_svg(
            "M 11 4.2 L 13.1 10.1 L 19 12.2 L 13.1 14.3 L 11 20.2 L 8.9 14.3 L 3 12.2 L 8.9 10.1 Z \
             M 18.2 3.5 L 19 5.5 L 21 6.3 L 19 7.1 L 18.2 9.1 L 17.4 7.1 L 15.4 6.3 L 17.4 5.5 Z",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Window => shape.stroke_svg(
            "M 4 6.2 C 4 5.1 4.9 4.2 6 4.2 H 18 C 19.1 4.2 20 5.1 20 6.2 V 17.8 \
             C 20 18.9 19.1 19.8 18 19.8 H 6 C 4.9 19.8 4 18.9 4 17.8 Z \
             M 4 9.2 H 20",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Keyboard => shape.stroke_svg(
            "M 3.8 7.5 C 3.8 6.4 4.7 5.5 5.8 5.5 H 18.2 C 19.3 5.5 20.2 6.4 20.2 7.5 V 16.5 \
             C 20.2 17.6 19.3 18.5 18.2 18.5 H 5.8 C 4.7 18.5 3.8 17.6 3.8 16.5 Z \
             M 7 9.8 H 8.2 M 11.4 9.8 H 12.6 M 15.8 9.8 H 17 \
             M 7 12.8 H 8.2 M 11.4 12.8 H 12.6 M 15.8 12.8 H 17 \
             M 8.5 15.6 H 15.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Spaces => shape.stroke_svg(
            "M 4.8 4.5 H 10.2 C 10.9 4.5 11.2 4.8 11.2 5.5 V 10.5 C 11.2 11.2 10.9 11.5 10.2 11.5 \
             H 4.8 C 4.1 11.5 3.8 11.2 3.8 10.5 V 5.5 C 3.8 4.8 4.1 4.5 4.8 4.5 Z \
             M 13.8 4.5 H 19.2 C 19.9 4.5 20.2 4.8 20.2 5.5 V 10.5 C 20.2 11.2 19.9 11.5 19.2 11.5 \
             H 13.8 C 13.1 11.5 12.8 11.2 12.8 10.5 V 5.5 C 12.8 4.8 13.1 4.5 13.8 4.5 Z \
             M 4.8 13.5 H 10.2 C 10.9 13.5 11.2 13.8 11.2 14.5 V 18.5 C 11.2 19.2 10.9 19.5 10.2 19.5 \
             H 4.8 C 4.1 19.5 3.8 19.2 3.8 18.5 V 14.5 C 3.8 13.8 4.1 13.5 4.8 13.5 Z \
             M 13.8 13.5 H 19.2 C 19.9 13.5 20.2 13.8 20.2 14.5 V 18.5 C 20.2 19.2 19.9 19.5 19.2 19.5 \
             H 13.8 C 13.1 19.5 12.8 19.2 12.8 18.5 V 14.5 C 12.8 13.8 13.1 13.5 13.8 13.5 Z",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Lock => shape.stroke_svg(
            "M 6.5 11 H 17.5 C 18.4 11 19 11.6 19 12.5 V 18.5 C 19 19.4 18.4 20 17.5 20 H 6.5 \
             C 5.6 20 5 19.4 5 18.5 V 12.5 C 5 11.6 5.6 11 6.5 11 Z \
             M 8.5 11 V 8 A 3.5 3.5 0 0 1 15.5 8 V 11",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Rotate => shape.stroke_svg(
            "M 19.5 12 A 7.5 7.5 0 1 1 17.1 6.45 M 19.5 3.75 V 8.25 H 15",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::FlipH => shape.stroke_svg(
            "M 12 3 V 21 M 8.25 7.5 L 3.75 12 L 8.25 16.5 M 15.75 7.5 L 20.25 12 L 15.75 16.5",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::FlipV => shape.stroke_svg(
            "M 3 12 H 21 M 7.5 8.25 L 12 3.75 L 16.5 8.25 M 7.5 15.75 L 12 20.25 L 16.5 15.75",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Balance => shape.stroke_svg(
            "M 3.75 3.75 H 20.25 V 20.25 H 3.75 Z M 12 3.75 V 20.25 M 3.75 12 H 20.25",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Split => shape.stroke_svg(
            "M 3.75 3.75 H 20.25 V 20.25 H 3.75 Z M 12 3.75 V 20.25",
            stroke_w,
            LineCap::Round,
            color,
        ),
        Glyph::Float => shape.stroke_svg(
            "M 3.75 3.75 H 15.75 V 15.75 H 3.75 Z M 9 20.25 H 20.25 V 9",
            stroke_w,
            LineCap::Round,
            color,
        ),
    }
}

fn circle_svg(cx: f32, cy: f32, r: f32) -> String {
    let x0 = cx - r;
    let x1 = cx + r;
    format!("M {x0} {cy} A {r} {r} 0 1 0 {x1} {cy} A {r} {r} 0 1 0 {x0} {cy} Z")
}

/// Renders a standalone vector icon at `size × size` points.
pub fn render_glyph(glyph: Glyph, size: f32, color: Color) -> El {
    el().size(size, size)
        .shrink()
        .shape(glyph_shape(glyph, size, color))
}

/// Renders a rounded icon tile filled with `bg` and a centered `glyph` in `fg`.
pub fn render_tile_glyph(glyph: Glyph, tile_size: f32, radius: f32, bg: Color, fg: Color) -> El {
    let icon_size = (tile_size * 0.62).round().max(8.0);
    el().size(tile_size, tile_size)
        .shrink()
        .radius(radius)
        .fill(bg)
        .center()
        .child(render_glyph(glyph, icon_size, fg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_produces_non_empty_shape_and_elements() {
        for glyph in Glyph::ALL {
            let shape = glyph_shape(glyph, 14.0, Color::WHITE);
            assert!(
                !shape.is_empty(),
                "expected non-empty vector shape for {glyph:?}"
            );
            assert_eq!(shape.view_box, Some([VIEW_BOX, VIEW_BOX]));

            let _standalone = render_glyph(glyph, 14.0, Color::WHITE);
            let _tile = render_tile_glyph(glyph, 22.0, 6.0, Color::BLACK, Color::WHITE);
        }
    }
}
