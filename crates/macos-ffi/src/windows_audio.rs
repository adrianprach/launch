//! Windows output volume: Core Audio's default render endpoint (`IMMDeviceEnumerator` →
//! `IMMDevice` → `IAudioEndpointVolume`), the device the taskbar's volume flyout changes. The
//! scalar volume (0..=1) is the same curve as the flyout's percentage. No child process.
//!
//! The pure helpers compile everywhere so their tests run on any host.

/// A level for Core Audio: clamped to 0..=1, NaN as 0.
pub(crate) fn clamp_level(level: f32) -> f32 {
    if level.is_nan() {
        0.0
    } else {
        level.clamp(0.0, 1.0)
    }
}

/// The percentage Windows shows for a scalar level (the flyout rounds the same way).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn level_to_percent(level: f32) -> u8 {
    (clamp_level(level) * 100.0).round() as u8
}

/// The scalar level for a percentage (above 100 reads as 100).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn percent_to_level(percent: u8) -> f32 {
    f32::from(percent.min(100)) / 100.0
}

#[cfg(target_os = "windows")]
mod imp {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

    use super::clamp_level;

    /// The default output device's volume control, or `None` without one (no audio device, or
    /// the audio service is stopped).
    #[allow(unsafe_code)]
    fn endpoint() -> Option<IAudioEndpointVolume> {
        if !crate::windows_com::ensure() {
            return None;
        }
        // SAFETY: COM is initialized on this thread (`ensure`). `CoCreateInstance` gets the
        // documented enumerator class with no aggregation; `GetDefaultAudioEndpoint` and
        // `Activate` take plain enum values and no activation parameters. Every interface is a
        // reference-counted `windows` wrapper released on drop.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            device
                .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
                .ok()
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn volume() -> Option<(f32, bool)> {
        let endpoint = endpoint()?;
        // SAFETY: `endpoint` is a live `IAudioEndpointVolume`; both getters only return values.
        let (level, muted) = unsafe {
            (
                endpoint.GetMasterVolumeLevelScalar().ok()?,
                endpoint.GetMute().map(|b| b.as_bool()).unwrap_or(false),
            )
        };
        Some((clamp_level(level), muted))
    }

    #[allow(unsafe_code)]
    pub(crate) fn set_volume(level: f32) -> bool {
        let Some(endpoint) = endpoint() else {
            return false;
        };
        // SAFETY: `endpoint` is a live `IAudioEndpointVolume`; the level is clamped to the
        // documented 0..=1 range and a null event-context GUID is allowed.
        unsafe { endpoint.SetMasterVolumeLevelScalar(clamp_level(level), std::ptr::null()) }.is_ok()
    }

    #[allow(unsafe_code)]
    pub(crate) fn set_muted(muted: bool) -> bool {
        let Some(endpoint) = endpoint() else {
            return false;
        };
        // SAFETY: `endpoint` is a live `IAudioEndpointVolume`; a null event-context GUID is
        // allowed.
        unsafe { endpoint.SetMute(muted, std::ptr::null()) }.is_ok()
    }
}

#[cfg(target_os = "windows")]
pub(crate) use imp::{set_muted, set_volume, volume};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_clamp_and_ignore_nan() {
        assert_eq!(clamp_level(f32::NAN), 0.0);
        assert_eq!(clamp_level(-0.5), 0.0);
        assert_eq!(clamp_level(0.42), 0.42);
        assert_eq!(clamp_level(1.7), 1.0);
        assert_eq!(clamp_level(f32::INFINITY), 1.0);
    }

    #[test]
    fn percent_round_trip() {
        assert_eq!(level_to_percent(0.0), 0);
        assert_eq!(level_to_percent(0.625), 63);
        assert_eq!(level_to_percent(1.0), 100);
        assert_eq!(level_to_percent(2.0), 100);
        assert_eq!(percent_to_level(50), 0.5);
        assert_eq!(percent_to_level(250), 1.0);
        for p in 0..=100u8 {
            assert_eq!(level_to_percent(percent_to_level(p)), p);
        }
    }
}
