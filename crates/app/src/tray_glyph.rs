//! The menu bar glyph: the app icon's eclipse reduced to one colour.
//!
//! A corona ring that is heaviest at the lower left and thinnest at the upper right (the offset
//! inner edge reads as a crescent lit from the top right), with a four-point sparkle sitting in a
//! clear gap in the ring. It is drawn analytically at any pixel size, so there is no asset to
//! ship, and handed to macOS as a *template* image: only the alpha matters, and the system tints
//! it white on a dark menu bar and black on a light one.

use rune::TrayIcon;

/// Pixels per side. macOS scales the image to the bar's height, so this only sets sharpness
/// (88 px is 2× a 44 pt-tall status item and stays crisp on 3× displays).
pub const SIZE: u32 = 88;

// Everything below is in unit coordinates: 0..1 across the canvas, y down.
const RING_CENTER: (f32, f32) = (0.435, 0.565);
const RING_OUTER: f32 = 0.335;
const RING_INNER: f32 = 0.215;
/// The inner edge moves towards the sparkle, thinning the ring there.
const INNER_SHIFT: (f32, f32) = (0.04, -0.04);
const STAR_CENTER: (f32, f32) = (0.795, 0.215);
const STAR_RADIUS: f32 = 0.125;
/// Radius of the clear gap cut out of the ring around the sparkle.
const STAR_CLEARANCE: f32 = 0.195;

fn smooth(edge_distance_px: f32) -> f32 {
    (edge_distance_px + 0.5).clamp(0.0, 1.0)
}

/// Coverage (0..1) of the glyph at the unit-space point `(u, v)` for a canvas `px` pixels wide.
fn coverage(u: f32, v: f32, px: f32) -> f32 {
    // Distances are converted to pixels so every edge gets ~1 px of anti-aliasing.
    let to_px = px;

    let (dx, dy) = (u - RING_CENTER.0, v - RING_CENTER.1);
    let outer = (RING_OUTER - (dx * dx + dy * dy).sqrt()) * to_px;
    let (ix, iy) = (dx - INNER_SHIFT.0, dy - INNER_SHIFT.1);
    let inner = ((ix * ix + iy * iy).sqrt() - RING_INNER) * to_px;
    let mut ring = smooth(outer.min(inner));

    // The gap around the sparkle.
    let (sx, sy) = (u - STAR_CENTER.0, v - STAR_CENTER.1);
    let gap = ((sx * sx + sy * sy).sqrt() - STAR_CLEARANCE) * to_px;
    ring = ring.min(smooth(gap));

    // Four-point sparkle: a concave astroid, |x|^(2/3) + |y|^(2/3) <= r^(2/3). The implicit
    // value is turned into a distance by dividing by its gradient length, which is exact enough
    // for a one-pixel edge.
    let (ax, ay) = (sx.abs().max(1e-6), sy.abs().max(1e-6));
    let p = 2.0_f32 / 3.0;
    let f = ax.powf(p) + ay.powf(p) - STAR_RADIUS.powf(p);
    let grad = p * (ax.powf(p - 1.0).powi(2) + ay.powf(p - 1.0).powi(2)).sqrt();
    let star = smooth(-f / grad.max(1e-6) * to_px);

    ring.max(star)
}

/// Straight (non-premultiplied) RGBA pixels, white with the glyph in the alpha channel.
#[cfg_attr(not(test), allow(dead_code))]
pub fn pixels(size: u32) -> Vec<u8> {
    pixels_tinted(size, [255, 255, 255])
}

/// Straight (non-premultiplied) RGBA pixels tinted with `rgb` and the glyph in alpha.
pub fn pixels_tinted(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let px = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    // 3×3 supersampling keeps the thin crescent end and the star tips smooth.
    const SS: u32 = 3;
    for y in 0..size {
        for x in 0..size {
            let mut acc = 0.0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / px;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / px;
                    acc += coverage(u, v, px);
                }
            }
            let alpha = (acc / (SS * SS) as f32 * 255.0).round() as u8;
            let i = ((y * size + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
        }
    }
    out
}

/// The status item icon (template: macOS picks black or white for the menu bar; Windows adapts
/// to `SystemUsesLightTheme` so the glyph stays visible on light taskbars too).
pub fn tray_icon() -> TrayIcon {
    #[cfg(target_os = "windows")]
    let rgb = if launch_macos_ffi::windows_taskbar_is_light() {
        [24, 24, 28]
    } else {
        [255, 255, 255]
    };
    #[cfg(not(target_os = "windows"))]
    let rgb = [255, 255, 255];
    TrayIcon::rgba(SIZE, SIZE, pixels_tinted(SIZE, rgb)).template(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(px: &[u8], size: u32, u: f32, v: f32) -> u8 {
        let x = ((u * size as f32) as u32).min(size - 1);
        let y = ((v * size as f32) as u32).min(size - 1);
        px[((y * size + x) * 4 + 3) as usize]
    }

    #[test]
    fn glyph_has_a_ring_a_hole_a_gap_and_a_sparkle() {
        let px = pixels(SIZE);
        // Heavy lower-left of the ring is solid; the hole in the middle is clear.
        assert_eq!(alpha_at(&px, SIZE, 0.435 - 0.2, 0.565 + 0.2), 255);
        assert_eq!(alpha_at(&px, SIZE, 0.45, 0.58), 0);
        // The sparkle's centre and tips are solid, and the gap around it is clear.
        assert_eq!(alpha_at(&px, SIZE, STAR_CENTER.0, STAR_CENTER.1), 255);
        assert_eq!(
            alpha_at(&px, SIZE, STAR_CENTER.0, STAR_CENTER.1 - 0.06),
            255
        );
        // The ring is bitten away where it faces the sparkle: its outer edge there is clear,
        // while the same radius on the far side is solid.
        let (tx, ty) = (STAR_CENTER.0 - RING_CENTER.0, STAR_CENTER.1 - RING_CENTER.1);
        let len = (tx * tx + ty * ty).sqrt();
        let at = |r: f32, sign: f32| {
            alpha_at(
                &px,
                SIZE,
                RING_CENTER.0 + sign * tx / len * r,
                RING_CENTER.1 + sign * ty / len * r,
            )
        };
        assert_eq!(
            at(RING_OUTER - 0.012, 1.0),
            0,
            "ring is cut near the sparkle"
        );
        assert_eq!(
            at(RING_OUTER - 0.04, -1.0),
            255,
            "and solid on the far side"
        );
        // Nothing outside the canvas margin.
        for edge in [0.0_f32, 0.99] {
            assert_eq!(alpha_at(&px, SIZE, edge, 0.5), 0);
            assert_eq!(alpha_at(&px, SIZE, 0.5, edge), 0);
        }
    }

    #[test]
    fn glyph_is_tinted_by_alpha_only_and_roughly_centred() {
        let px = pixels(SIZE);
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (SIZE, 0, SIZE, 0);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = ((y * SIZE + x) * 4) as usize;
                assert_eq!(
                    &px[i..i + 3],
                    &[255, 255, 255],
                    "template colour is irrelevant"
                );
                if px[i + 3] > 40 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        let centre_x = (min_x + max_x) as f32 / 2.0 / SIZE as f32;
        let centre_y = (min_y + max_y) as f32 / 2.0 / SIZE as f32;
        assert!((centre_x - 0.5).abs() < 0.04, "x centre {centre_x}");
        assert!((centre_y - 0.5).abs() < 0.04, "y centre {centre_y}");
        let width = (max_x - min_x) as f32 / SIZE as f32;
        assert!(
            (0.7..0.9).contains(&width),
            "fills most of the height: {width}"
        );
    }

    /// `LAUNCH_TRAY_DUMP=/path/out.rgba cargo test -p launch-app dump_glyph -- --ignored`
    #[test]
    #[ignore = "writes raw pixels for design review"]
    fn dump_glyph() {
        if let Ok(path) = std::env::var("LAUNCH_TRAY_DUMP") {
            std::fs::write(path, pixels(SIZE)).expect("write dump");
        }
    }
}
