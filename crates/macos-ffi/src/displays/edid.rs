//! Which monitor is this: the identification part of an EDID block. Pure.

/// A monitor as its EDID describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Edid {
    /// The manufacturer's three letters as packed in the EDID (what CoreGraphics calls the
    /// vendor number).
    pub(crate) vendor: u16,
    pub(crate) product: u16,
    pub(crate) serial: u32,
    /// The model name descriptor ("G34WQC A"), when there is one.
    pub(crate) name: Option<String>,
    /// The serial number descriptor, when there is one.
    pub(crate) serial_text: Option<String>,
}

impl Edid {
    pub(crate) fn parse(raw: &[u8]) -> Option<Self> {
        let e = raw.get(..128)?;
        if e[..8] != [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0] {
            return None;
        }
        if e.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) != 0 {
            return None;
        }
        Some(Self {
            vendor: u16::from_be_bytes([e[8], e[9]]),
            product: u16::from_le_bytes([e[10], e[11]]),
            serial: u32::from_le_bytes([e[12], e[13], e[14], e[15]]),
            name: descriptor(e, 0xFC),
            serial_text: descriptor(e, 0xFF),
        })
    }

    /// The manufacturer's three letters ("GBT").
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn maker(&self) -> String {
        [10, 5, 0]
            .map(|shift| char::from(b'@' + ((self.vendor >> shift) & 0x1F) as u8))
            .iter()
            .collect()
    }

    /// Identifies this monitor wherever it is plugged in, as long as it has a serial number.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn key(&self) -> String {
        let serial = match &self.serial_text {
            Some(text) => text.clone(),
            None => format!("{:08x}", self.serial),
        };
        format!("{}-{:04x}-{serial}", self.maker(), self.product)
    }
}

/// The text of the 18-byte display descriptor tagged `tag`.
fn descriptor(e: &[u8], tag: u8) -> Option<String> {
    let d = e[54..126]
        .as_chunks::<18>()
        .0
        .iter()
        .find(|d| d[..3] == [0, 0, 0] && d[3] == tag)?;
    let text: String = d[5..]
        .iter()
        .take_while(|b| **b != b'\n')
        .filter(|b| (0x20..0x7F).contains(*b))
        .map(|b| char::from(*b))
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An EDID block for a made-up "ACR" monitor.
    pub(crate) fn sample(name: &str, serial: &str) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0]);
        e[8..16].copy_from_slice(&[0x04, 0x72, 0xEA, 0x0A, 0x78, 0x56, 0x34, 0x12]);
        for (at, tag, text) in [(72, 0xFC, name), (90, 0xFF, serial)] {
            e[at + 3] = tag;
            let mut field = [b' '; 13];
            field[..text.len()].copy_from_slice(text.as_bytes());
            if text.len() < 13 {
                field[text.len()] = b'\n';
            }
            e[at + 5..at + 18].copy_from_slice(&field);
        }
        let sum = e.iter().fold(0u8, |s, b| s.wrapping_add(*b));
        e[127] = 0u8.wrapping_sub(sum);
        e
    }

    #[test]
    fn reads_the_monitor_and_rejects_damage() {
        let raw = sample("K273 H", "SERIAL1");
        let e = Edid::parse(&raw).expect("edid");
        assert_eq!(e.maker(), "ACR");
        assert_eq!(e.product, 0x0AEA);
        assert_eq!(e.serial, 0x1234_5678);
        assert_eq!(e.name.as_deref(), Some("K273 H"));
        assert_eq!(e.key(), "ACR-0aea-SERIAL1");

        let unnamed = Edid::parse(&sample("", "")).expect("edid");
        assert_eq!(unnamed.name, None);
        assert_eq!(unnamed.key(), "ACR-0aea-12345678");

        let mut damaged = raw.clone();
        damaged[20] ^= 1;
        assert_eq!(Edid::parse(&damaged), None);
        assert_eq!(Edid::parse(&raw[..100]), None);
    }
}
