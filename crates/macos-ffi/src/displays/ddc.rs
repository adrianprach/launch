//! DDC/CI messages (VESA DDC/CI 1.1, MCCS "VCP" features): the bytes a monitor expects on its
//! I²C bus, shared by the Linux (`/dev/i2c-N`) and macOS (`IOAVService`) backends. Pure.

/// The monitor's 7-bit I²C address for DDC/CI.
pub(crate) const ADDRESS: u8 = 0x37;
/// The host's "source address", the first byte on the wire after the I²C address.
pub(crate) const HOST: u8 = 0x51;
/// How long a reply to [`get_request`] can be.
pub(crate) const REPLY_LEN: usize = 11;

/// `0x37` shifted left: what the checksum starts from when writing to the monitor.
const WRITE_SEED: u8 = ADDRESS << 1;
/// The virtual host address the checksum of a reply starts from.
const REPLY_SEED: u8 = 0x50;

/// A monitor's answer: the raw value and its maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Value {
    pub(crate) current: u16,
    pub(crate) max: u16,
}

/// What came back for a [`get_request`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Value(Value),
    /// The monitor answered that it doesn't have this feature.
    Unsupported,
    /// Nothing usable (still busy, noise, an echo): worth asking again.
    Invalid,
}

fn xor(seed: u8, bytes: &[u8]) -> u8 {
    bytes.iter().fold(seed, |sum, b| sum ^ b)
}

/// "Get VCP feature", without the leading [`HOST`] byte (macOS passes that separately).
pub(crate) fn get_request(code: u8) -> [u8; 4] {
    let mut m = [0x82, 0x01, code, 0];
    m[3] = xor(WRITE_SEED ^ HOST, &m[..3]);
    m
}

/// "Set VCP feature", without the leading [`HOST`] byte.
pub(crate) fn set_request(code: u8, value: u16) -> [u8; 6] {
    let [hi, lo] = value.to_be_bytes();
    let mut m = [0x84, 0x03, code, hi, lo, 0];
    m[5] = xor(WRITE_SEED ^ HOST, &m[..5]);
    m
}

/// Reads the reply to [`get_request`] for `code`: source, length, opcode, result, code, type,
/// maximum, current, checksum.
pub(crate) fn parse_reply(code: u8, r: &[u8; REPLY_LEN]) -> Reply {
    // Some monitors (LG) put the host address where the length byte goes, while their
    // checksum still covers the real length.
    let length_ok = r[1] == 0x88 || r[1] == HOST;
    let checksum = xor(REPLY_SEED ^ r[0] ^ 0x88, &r[2..10]);
    if r[0] != WRITE_SEED || !length_ok || r[2] != 0x02 || r[4] != code || checksum != r[10] {
        return Reply::Invalid;
    }
    match r[3] {
        0 => Reply::Value(Value {
            max: u16::from_be_bytes([r[6], r[7]]),
            current: u16::from_be_bytes([r[8], r[9]]),
        }),
        1 => Reply::Unsupported,
        _ => Reply::Invalid,
    }
}

/// `value` as 0..=1 of its range. A monitor reporting no range is treated as 0..=100.
pub(crate) fn to_level(v: Value) -> f32 {
    let max = if v.max == 0 { 100 } else { v.max };
    (f32::from(v.current) / f32::from(max)).clamp(0.0, 1.0)
}

/// The raw value for `level` (0..=1) on a feature that goes up to `max`.
pub(crate) fn from_level(level: f32, max: u16) -> u16 {
    let max = if max == 0 { 100 } else { max };
    (level.clamp(0.0, 1.0) * f32::from(max)).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reply as a monitor sends it, with a correct checksum.
    fn reply(result: u8, code: u8, max: u16, current: u16) -> [u8; REPLY_LEN] {
        let [mh, ml] = max.to_be_bytes();
        let [ch, cl] = current.to_be_bytes();
        let mut r = [0x6E, 0x88, 0x02, result, code, 0, mh, ml, ch, cl, 0];
        r[10] = xor(REPLY_SEED, &r[..10]);
        r
    }

    #[test]
    fn requests_match_the_standard() {
        // The worked examples every DDC/CI tool agrees on: read and set luminance (0x10).
        assert_eq!(get_request(0x10), [0x82, 0x01, 0x10, 0xAC]);
        assert_eq!(set_request(0x10, 50), [0x84, 0x03, 0x10, 0x00, 0x32, 0x9A]);
    }

    #[test]
    fn replies_are_checked_before_they_are_believed() {
        let good = reply(0, 0x10, 100, 65);
        let value = Value {
            current: 65,
            max: 100,
        };
        assert_eq!(parse_reply(0x10, &good), Reply::Value(value));
        assert_eq!(parse_reply(0x12, &good), Reply::Invalid, "another feature");
        let mut noisy = good;
        noisy[9] ^= 1;
        assert_eq!(parse_reply(0x10, &noisy), Reply::Invalid);
        assert_eq!(parse_reply(0x10, &[0; REPLY_LEN]), Reply::Invalid);
        assert_eq!(parse_reply(0x10, &reply(1, 0x10, 0, 0)), Reply::Unsupported);
        // LG's variant of the length byte.
        let mut lg = good;
        lg[1] = HOST;
        assert_eq!(parse_reply(0x10, &lg), Reply::Value(value));
    }

    #[test]
    fn levels_use_the_monitors_own_range() {
        let v = |current, max| Value { current, max };
        assert_eq!(to_level(v(128, 255)), 128.0 / 255.0);
        assert_eq!(to_level(v(40, 0)), 0.4);
        assert_eq!(to_level(v(300, 100)), 1.0);
        assert_eq!(from_level(0.5, 255), 128);
        assert_eq!(from_level(0.65, 100), 65);
        assert_eq!(from_level(2.0, 100), 100);
        assert_eq!(from_level(0.3, 0), 30);
    }
}
