//! macOS: which DDC/CI channel belongs to which display. The system doesn't say, so compare
//! what both report. Pure, so it is tested everywhere.

use super::edid::Edid;

/// What macOS knows about a display.
#[derive(Clone, Debug, Default)]
pub(crate) struct Screen {
    /// The framebuffer's path in the I/O Registry, when known.
    pub(crate) location: Option<String>,
    pub(crate) vendor: u32,
    pub(crate) model: u32,
    pub(crate) serial: u32,
}

/// An external display's DDC/CI channel.
#[derive(Clone, Debug, Default)]
pub(crate) struct Channel {
    /// The path of the framebuffer listed before it.
    pub(crate) location: Option<String>,
    /// The monitor at its other end, when it answered.
    pub(crate) edid: Option<Edid>,
}

fn score(s: &Screen, c: &Channel) -> u32 {
    let mut score = 0;
    if let Some(e) = &c.edid {
        if u32::from(e.vendor) != s.vendor || u32::from(e.product) != s.model {
            // Another monitor is at the other end, whatever the paths say.
            return 0;
        }
        score += 4;
        if e.serial != 0 && e.serial == s.serial {
            score += 2;
        }
    }
    if s.location.is_some() && s.location == c.location {
        score += 3;
    }
    score
}

/// For each screen, the index of its channel. Best matches first, each channel used once; a
/// single leftover pair belongs together unless the channel's monitor is known to be another.
pub(crate) fn pair(screens: &[Screen], channels: &[Channel]) -> Vec<Option<usize>> {
    let mut found = vec![None; screens.len()];
    let mut pairs: Vec<(u32, usize, usize)> = Vec::new();
    for (i, s) in screens.iter().enumerate() {
        for (j, c) in channels.iter().enumerate() {
            pairs.push((score(s, c), i, j));
        }
    }
    pairs.sort_by_key(|(score, i, j)| (std::cmp::Reverse(*score), *i, *j));
    for (score, i, j) in pairs {
        if score > 0 && found[i].is_none() && !found.contains(&Some(j)) {
            found[i] = Some(j);
        }
    }
    let lone_screen: Vec<usize> = (0..screens.len()).filter(|i| found[*i].is_none()).collect();
    let lone_channel: Vec<usize> = (0..channels.len())
        .filter(|j| !found.contains(&Some(*j)))
        .collect();
    if let ([i], [j]) = (&lone_screen[..], &lone_channel[..])
        && channels[*j].edid.is_none()
    {
        found[*i] = Some(*j);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(location: &str, model: u32, serial: u32) -> Screen {
        Screen {
            location: (!location.is_empty()).then(|| location.to_owned()),
            vendor: 0x1C54,
            model,
            serial,
        }
    }

    fn channel(location: &str, monitor: Option<(u16, u32)>) -> Channel {
        Channel {
            location: (!location.is_empty()).then(|| location.to_owned()),
            edid: monitor.map(|(product, serial)| Edid {
                vendor: 0x1C54,
                product,
                serial,
                ..Edid::default()
            }),
        }
    }

    #[test]
    fn monitors_are_told_apart_by_edid_then_serial_then_path() {
        // Different models, listed in another order and without paths.
        let screens = [screen("", 1, 0), screen("", 2, 0)];
        let channels = [channel("", Some((2, 0))), channel("", Some((1, 0)))];
        assert_eq!(pair(&screens, &channels), [Some(1), Some(0)]);
        // Two of the same model with serial numbers.
        let screens = [screen("", 1, 10), screen("", 1, 20)];
        let channels = [channel("", Some((1, 20))), channel("", Some((1, 10)))];
        assert_eq!(pair(&screens, &channels), [Some(1), Some(0)]);
        // Two identical ones: only the path tells.
        let screens = [screen("a", 1, 0), screen("b", 1, 0)];
        let channels = [channel("b", Some((1, 0))), channel("a", Some((1, 0)))];
        assert_eq!(pair(&screens, &channels), [Some(1), Some(0)]);
    }

    #[test]
    fn a_wrong_monitor_is_never_paired() {
        // A DisplayLink screen without a channel next to a channel of another monitor.
        let screens = [screen("a", 1, 0), screen("", 9, 0)];
        let channels = [channel("a", Some((1, 0))), channel("b", Some((2, 0)))];
        assert_eq!(pair(&screens, &channels), [Some(0), None]);
        // The path agrees but the monitor there is another one.
        assert_eq!(
            pair(&[screen("a", 1, 0)], &[channel("a", Some((2, 0)))]),
            [None]
        );
    }

    #[test]
    fn the_last_silent_channel_goes_to_the_last_screen() {
        let screens = [screen("a", 1, 0), screen("", 2, 0)];
        let channels = [channel("a", Some((1, 0))), channel("b", None)];
        assert_eq!(pair(&screens, &channels), [Some(0), Some(1)]);
        // With two candidates it would be a guess.
        let channels = [channel("x", None), channel("y", None)];
        assert_eq!(pair(&screens, &channels), [None, None]);
        assert_eq!(pair(&screens, &[]), [None, None]);
    }
}
