//! Plain-Rust screen geometry, computed from AppKit values but testable anywhere.

/// The hardware notch, in points from the screen's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotchRect {
    pub x: f32,
    pub width: f32,
    pub height: f32,
}

/// One connected screen.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenInfo {
    /// `CGDirectDisplayID` (`NSScreenNumber`), the id Rune's `NativeDisplayId::MacOS` takes.
    pub display_id: u32,
    pub name: String,
    pub builtin: bool,
    /// Screen size in points.
    pub width: f32,
    pub height: f32,
    /// Height of the menu bar strip on this screen in points (the notch height on notched
    /// screens). `0` when the menu bar is hidden on it (fullscreen Space, auto-hide).
    pub menu_bar_height: f32,
    pub notch: Option<NotchRect>,
}

/// The notch between the two auxiliary top areas, given in the screen's own coordinates
/// (AppKit global points with the screen's origin subtracted, y up). `safe_top` is
/// `safeAreaInsets.top`; zero means no notch.
pub fn notch_from_areas(
    screen_width: f64,
    safe_top: f64,
    left_area: (f64, f64),
    right_area: (f64, f64),
) -> Option<NotchRect> {
    let (left_x, left_w) = left_area;
    let (right_x, _right_w) = right_area;
    if safe_top <= 0.0 || left_w <= 0.0 {
        return None;
    }
    let x = left_x + left_w;
    let width = right_x - x;
    if !(width > 0.0 && x >= 0.0 && x + width <= screen_width) {
        return None;
    }
    Some(NotchRect {
        x: x as f32,
        width: width as f32,
        height: safe_top as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macbook_pro_14_notch_is_centred() {
        // 1512×982 pt; aux areas are 662 pt wide on each side, 32 pt tall.
        let n = notch_from_areas(1512.0, 32.0, (0.0, 662.0), (850.0, 662.0)).expect("notch");
        assert_eq!(
            n,
            NotchRect {
                x: 662.0,
                width: 188.0,
                height: 32.0
            }
        );
    }

    #[test]
    fn no_safe_area_means_no_notch() {
        assert_eq!(notch_from_areas(1920.0, 0.0, (0.0, 0.0), (0.0, 0.0)), None);
    }

    #[test]
    fn inconsistent_areas_are_rejected() {
        assert_eq!(
            notch_from_areas(1512.0, 32.0, (0.0, 800.0), (700.0, 812.0)),
            None
        );
        assert_eq!(
            notch_from_areas(1512.0, 32.0, (0.0, 0.0), (850.0, 662.0)),
            None
        );
    }
}
