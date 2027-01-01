//! Software picture adjustments: brightness, contrast, gamma and colour temperature as one
//! curve per colour channel, for the graphics card's gamma table. Pure.

/// The darkest software brightness, so the screen always stays readable.
pub const MIN_BRIGHTNESS: f32 = 0.1;
/// The colour temperature that leaves colours alone.
pub const NEUTRAL_KELVIN: u32 = 6500;
pub const MIN_KELVIN: u32 = 2500;
pub const MAX_KELVIN: u32 = 9500;
pub const MIN_GAMMA: f32 = 0.5;
pub const MAX_GAMMA: f32 = 2.0;

/// A software adjustment of one display's picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// [`MIN_BRIGHTNESS`]..=1; 1 changes nothing.
    pub brightness: f32,
    /// 0..=1; 0.5 changes nothing.
    pub contrast: f32,
    /// [`MIN_GAMMA`]..=[`MAX_GAMMA`]; above 1 lifts the mid-tones, 1 changes nothing.
    pub gamma: f32,
    /// [`MIN_KELVIN`]..=[`MAX_KELVIN`]; lower is warmer, [`NEUTRAL_KELVIN`] changes nothing.
    pub kelvin: u32,
}

impl Default for Tone {
    fn default() -> Self {
        Self {
            brightness: 1.0,
            contrast: 0.5,
            gamma: 1.0,
            kelvin: NEUTRAL_KELVIN,
        }
    }
}

/// `v` within `min..=max`, or `fallback` when it isn't a number (a damaged settings file).
fn within(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

impl Tone {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    /// The same adjustment with every value inside its range.
    pub fn clamped(self) -> Self {
        Self {
            brightness: within(self.brightness, MIN_BRIGHTNESS, 1.0, 1.0),
            contrast: within(self.contrast, 0.0, 1.0, 0.5),
            gamma: within(self.gamma, MIN_GAMMA, MAX_GAMMA, 1.0),
            kelvin: self.kelvin.clamp(MIN_KELVIN, MAX_KELVIN),
        }
    }

    /// Output level of each channel (red, green, blue) for an input level, all 0..=1.
    pub fn apply(&self, input: f32) -> [f32; 3] {
        let t = self.clamped();
        // 0.6× to 1.4× around middle grey.
        let slope = 0.6 + 0.8 * t.contrast;
        let contrasted = ((input.clamp(0.0, 1.0) - 0.5) * slope + 0.5).clamp(0.0, 1.0);
        let level = contrasted.powf(1.0 / t.gamma) * t.brightness;
        white_point(t.kelvin).map(|gain| (level * gain).clamp(0.0, 1.0))
    }
}

/// Red, green and blue curves, equally long, 0..=1.
pub(crate) type Curves = [Vec<f32>; 3];

/// How much of each channel a white of `kelvin` keeps, relative to [`NEUTRAL_KELVIN`]
/// (Tanner Helland's approximation of black-body colour).
fn white_point(kelvin: u32) -> [f32; 3] {
    fn black_body(kelvin: f32) -> [f32; 3] {
        let t = kelvin / 100.0;
        let red = if t <= 66.0 {
            255.0
        } else {
            329.698_73 * (t - 60.0).powf(-0.133_204_76)
        };
        let green = if t <= 66.0 {
            99.470_8 * t.ln() - 161.119_57
        } else {
            288.122_17 * (t - 60.0).powf(-0.075_514_85)
        };
        let blue = if t >= 66.0 {
            255.0
        } else if t <= 19.0 {
            0.0
        } else {
            138.517_73 * (t - 10.0).ln() - 305.044_8
        };
        [red, green, blue].map(|c| c.clamp(0.0, 255.0) / 255.0)
    }
    if kelvin == NEUTRAL_KELVIN {
        return [1.0; 3];
    }
    let neutral = black_body(NEUTRAL_KELVIN as f32);
    let wanted = black_body(kelvin as f32);
    let gains = [0, 1, 2].map(|i| wanted[i] / neutral[i]);
    // Never ask a channel for more than it has: scale so the strongest one stays at full.
    let peak = gains.iter().copied().fold(1.0f32, f32::max);
    gains.map(|g| g / peak)
}

/// `table` (a display's calibrated curves, equally long) seen through `tone`.
pub(crate) fn over(tone: &Tone, table: &Curves) -> Curves {
    let wanted = curves(tone, table[0].len());
    [0, 1, 2].map(|c| wanted[c].iter().map(|v| sample(&table[c], *v)).collect())
}

/// The value of `curve` at `at` (0..=1), between its entries.
fn sample(curve: &[f32], at: f32) -> f32 {
    let Some(last) = curve.len().checked_sub(1) else {
        return at;
    };
    let x = at.clamp(0.0, 1.0) * last as f32;
    let i = (x as usize).min(last);
    let next = curve[(i + 1).min(last)];
    curve[i] + (next - curve[i]) * (x - i as f32)
}

/// Three curves of `size` entries (red, green, blue), 0..=1.
pub(crate) fn curves(tone: &Tone, size: usize) -> Curves {
    let last = size.saturating_sub(1).max(1) as f32;
    let mut out = [const { Vec::new() }; 3];
    for i in 0..size {
        for (curve, v) in out.iter_mut().zip(tone.apply(i as f32 / last)) {
            curve.push(v);
        }
    }
    out
}

/// The table that changes nothing.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn linear(size: usize) -> Curves {
    curves(&Tone::default(), size)
}

/// Curves from and to the 16-bit tables Windows and GNOME use.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn from_words(table: &[&[u16]; 3]) -> Curves {
    table.map(|c| {
        c.iter()
            .map(|v| f32::from(*v) / f32::from(u16::MAX))
            .collect()
    })
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn to_words(curves: &Curves) -> [Vec<u16>; 3] {
    let word = |v: &f32| (v.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16;
    curves.each_ref().map(|c| c.iter().map(word).collect())
}

/// Whether two tables are the same but for a graphics card's rounding.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn close(a: &Curves, b: &Curves) -> bool {
    a.iter()
        .zip(b)
        .all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.012))
}

/// Whether `table` is what this adjustment gives by itself, so Launch set it earlier.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn is_ours(tone: &Tone, table: &Curves) -> bool {
    let ours = curves(tone, table[0].len());
    close(&ours, table) || close(&within_half(&ours), table)
}

/// The nearest table Windows accepts: no value further than half the range from the normal one.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn within_half(curves: &Curves) -> Curves {
    curves.each_ref().map(|curve| {
        let last = curve.len().saturating_sub(1).max(1) as f32;
        curve
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let normal = i as f32 / last;
                v.clamp((normal - 0.498).max(0.0), (normal + 0.498).min(1.0))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_changes_nothing() {
        let t = Tone::default();
        assert!(t.is_neutral());
        for i in 0..=10 {
            let x = i as f32 / 10.0;
            for v in t.apply(x) {
                assert!((v - x).abs() < 1e-5, "{x} became {v}");
            }
        }
    }

    #[test]
    fn each_adjustment_goes_the_right_way() {
        let base = Tone::default();
        let dim = Tone {
            brightness: 0.5,
            ..base
        };
        assert!((dim.apply(1.0)[0] - 0.5).abs() < 1e-5);
        let bright_mid = Tone { gamma: 1.5, ..base };
        assert!(bright_mid.apply(0.5)[1] > 0.5);
        assert!((bright_mid.apply(1.0)[1] - 1.0).abs() < 1e-5);
        let punchy = Tone {
            contrast: 1.0,
            ..base
        };
        assert!(punchy.apply(0.75)[0] > 0.75 && punchy.apply(0.25)[0] < 0.25);
        let [r, g, b] = Tone {
            kelvin: 3000,
            ..base
        }
        .apply(1.0);
        assert!(r > g && g > b, "warm: {r} {g} {b}");
        let [r, _, b] = Tone {
            kelvin: 9000,
            ..base
        }
        .apply(1.0);
        assert!(b > r, "cool: {r} {b}");
        assert!(b <= 1.0);
    }

    #[test]
    fn the_screen_never_goes_dark() {
        for contrast in [0.0, 0.5, 1.0] {
            for kelvin in [0, MIN_KELVIN, MAX_KELVIN, u32::MAX] {
                for gamma in [0.0, 1.0, 9.0, f32::NAN] {
                    let t = Tone {
                        brightness: f32::MIN,
                        contrast,
                        gamma,
                        kelvin,
                    };
                    let white = t.apply(1.0);
                    let most = white.iter().copied().fold(0.0, f32::max);
                    assert!(most > 0.05, "{t:?} gives {white:?}");
                }
            }
        }
    }

    #[test]
    fn a_calibrated_table_is_kept_underneath() {
        let calibrated = [0.9f32, 1.0, 0.8]
            .map(|top| (0..256).map(|i| top * i as f32 / 255.0).collect::<Vec<_>>());
        let same = over(&Tone::default(), &calibrated);
        for (a, b) in same.iter().flatten().zip(calibrated.iter().flatten()) {
            assert!((a - b).abs() < 1e-4);
        }
        let dim = Tone {
            brightness: 0.5,
            ..Tone::default()
        };
        let dimmed = over(&dim, &calibrated);
        assert!(
            (dimmed[2][255] - 0.4).abs() < 1e-3,
            "half of the blue it had"
        );
    }

    #[test]
    fn sixteen_bit_tables_survive_the_trip() {
        let t = Tone {
            kelvin: 4000,
            ..Tone::default()
        };
        let table = curves(&t, 256);
        let words = to_words(&table);
        assert_eq!(words[0][255], u16::MAX);
        assert!(close(
            &from_words(&words.each_ref().map(|c| &c[..])),
            &table
        ));
        assert!(!close(&linear(256), &table));
        assert!(!close(&linear(256), &linear(1024)));
    }

    #[test]
    fn a_table_launch_left_behind_is_recognised() {
        let warm = Tone {
            kelvin: 3000,
            ..Tone::default()
        };
        let left = curves(&warm, 256);
        assert!(is_ours(&warm, &left));
        assert!(is_ours(&warm, &within_half(&left)));
        assert!(!is_ours(&warm, &linear(256)));
    }

    #[test]
    fn windows_gets_tables_it_accepts() {
        let dark = curves(
            &Tone {
                brightness: 0.1,
                kelvin: MIN_KELVIN,
                ..Tone::default()
            },
            256,
        );
        for curve in within_half(&dark) {
            assert!(curve.is_sorted());
            for (i, v) in curve.iter().enumerate() {
                assert!((v - i as f32 / 255.0).abs() < 0.5);
            }
        }
        let fine = curves(
            &Tone {
                brightness: 0.8,
                ..Tone::default()
            },
            256,
        );
        assert_eq!(within_half(&fine), fine);
    }

    #[test]
    fn curves_rise_and_have_the_asked_size() {
        let t = Tone {
            brightness: 0.7,
            contrast: 0.8,
            gamma: 0.8,
            kelvin: 4000,
        };
        for curve in curves(&t, 256) {
            assert_eq!(curve.len(), 256);
            assert!(curve.is_sorted());
        }
    }
}
