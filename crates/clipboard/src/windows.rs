//! Clipboard history on Windows: what to make of the clipboard's formats. The listener and the
//! raw reads are `launch_macos_ffi::clipboard` (`WM_CLIPBOARDUPDATE`, no polling); everything
//! here is plain Rust over bytes, so it is unit-tested on every platform.
//!
//! Order, as on macOS: files (`CF_HDROP`), then an image (registered `PNG`, else `CF_DIBV5` /
//! `CF_DIB` turned into a PNG), then text (`CF_UNICODETEXT`). Office and spreadsheet copies
//! also carry a picture of the selection; there the text wins.

use std::io::Cursor;
use std::path::PathBuf;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ImageEncoder, ImageReader};

use crate::{CapturedImage, ClipboardCapture, ImageFormat, MAX_IMAGE_BYTES, MAX_TEXT_LENGTH};

const CF_BITMAP: u32 = 2;
const CF_TIFF: u32 = 6;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

/// Registered PNG formats (Chromium, Office, Rune: `PNG`; some apps: `image/png`).
const PNG_NAMES: &[&str] = &["PNG", "image/png"];
const GIF_NAMES: &[&str] = &["GIF", "image/gif"];
const JPEG_NAMES: &[&str] = &["JFIF", "image/jpeg", "image/jpg"];
const WEBP_NAMES: &[&str] = &["image/webp"];
/// Present (any value): don't record this copy. The first is Windows' documented marker
/// (password managers set it); the second is the older clipboard-viewer convention.
const EXCLUDE_NAMES: &[&str] = &[
    "ExcludeClipboardContentFromMonitorProcessing",
    "Clipboard Viewer Ignore",
];
/// A DWORD that, when 0, says the copy must stay out of local clipboard history.
/// `CanUploadToCloudClipboard` is deliberately ignored because Launch never syncs to the cloud.
const ZERO_MEANS_EXCLUDE: &[&str] = &["CanIncludeInClipboardHistory"];
/// Formats that mark a copy as text with a picture of it on the side (Word, Excel).
const TEXT_FIRST_NAMES: &[&str] = &[
    "Rich Text Format",
    "Csv",
    "XML Spreadsheet",
    "Biff8",
    "Biff12",
];

const MAX_HDROP_BYTES: usize = 4 * 1024 * 1024;
/// A raw DIB is uncompressed: a 4K screenshot at 32 bits is about 33 MB.
const MAX_DIB_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIB_DIM: u32 = 8_192;
const MAX_DIB_PIXELS: u64 = 32_000_000;

/// One clipboard format, as listed by the reader.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Format<'a> {
    pub id: u32,
    pub name: &'a str,
}

/// One image payload captured from the clipboard in preference order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ImageCandidate {
    Png(Vec<u8>),
    Gif(Vec<u8>),
    Jpeg(Vec<u8>),
    Webp(Vec<u8>),
    Tiff(Vec<u8>),
    Dib(Vec<u8>),
}

/// What was copied, read while the clipboard was open; images are validated/converted afterwards.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Raw {
    Files(Vec<PathBuf>),
    Image {
        candidates: Vec<ImageCandidate>,
        text_fallback: Option<String>,
    },
    Text(String),
}

type Reader<'r> = dyn FnMut(u32, usize) -> Option<Vec<u8>> + 'r;

/// Whether the copying app asked clipboard monitors to leave this copy alone.
pub(crate) fn is_concealed(formats: &[Format<'_>], read: &mut Reader<'_>) -> bool {
    formats.iter().any(|f| {
        EXCLUDE_NAMES.iter().any(|n| f.name.eq_ignore_ascii_case(n))
            || (ZERO_MEANS_EXCLUDE
                .iter()
                .any(|n| f.name.eq_ignore_ascii_case(n))
                && read(f.id, 64).is_some_and(|bytes| dword_is_zero(&bytes)))
    })
}

fn dword_is_zero(bytes: &[u8]) -> bool {
    bytes
        .first_chunk::<4>()
        .is_some_and(|b| u32::from_le_bytes(*b) == 0)
}

/// Reads the copy's best form, or `None` for an empty, unreadable or (with `skip_concealed`)
/// concealed copy.
pub(crate) fn read_raw(
    formats: &[Format<'_>],
    read: &mut Reader<'_>,
    skip_concealed: bool,
) -> Option<Raw> {
    if formats.is_empty() || (skip_concealed && is_concealed(formats, read)) {
        return None;
    }
    let has = |id: u32| formats.iter().any(|f| f.id == id);
    let named = |names: &[&str]| {
        formats
            .iter()
            .find(|f| names.iter().any(|n| f.name.eq_ignore_ascii_case(n)))
            .map(|f| f.id)
    };

    if has(CF_HDROP)
        && let Some(files) = read(CF_HDROP, MAX_HDROP_BYTES).map(|b| parse_hdrop(&b))
        && !files.is_empty()
    {
        return Some(Raw::Files(files));
    }

    let text = |read: &mut Reader<'_>| -> Option<Raw> {
        if !has(CF_UNICODETEXT) {
            return None;
        }
        // UTF-16: at most two units (4 bytes) a char, plus the terminator.
        let bytes = read(CF_UNICODETEXT, MAX_TEXT_LENGTH * 4 + 2)?;
        let text = utf16_until_nul(&bytes);
        (!text.is_empty()).then_some(Raw::Text(text))
    };
    if named(TEXT_FIRST_NAMES).is_some()
        && let Some(raw) = text(read)
    {
        return Some(raw);
    }

    if let Some(id) = named(PNG_NAMES)
        && let Some(bytes) = read(id, MAX_IMAGE_BYTES + 4096)
        && let Some(png) = trim_png(&bytes)
        && png.len() <= MAX_IMAGE_BYTES
        && probe_image_dims(png, image::ImageFormat::Png)
    {
        return Some(Raw::Image {
            candidates: vec![ImageCandidate::Png(png.to_vec())],
            text_fallback: text(read).and_then(|r| match r {
                Raw::Text(t) => Some(t),
                _ => None,
            }),
        });
    }

    let mut candidates = Vec::new();
    if let Some(id) = named(GIF_NAMES)
        && let Some(bytes) = read(id, MAX_IMAGE_BYTES + 4096)
        && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
    {
        candidates.push(ImageCandidate::Gif(bytes));
    }
    if let Some(id) = named(JPEG_NAMES)
        && let Some(bytes) = read(id, MAX_IMAGE_BYTES + 4096)
        && bytes.starts_with(b"\xff\xd8")
    {
        candidates.push(ImageCandidate::Jpeg(bytes));
    }
    if let Some(id) = named(WEBP_NAMES)
        && let Some(bytes) = read(id, MAX_IMAGE_BYTES + 4096)
        && let Some(webp) = trim_webp(&bytes)
    {
        candidates.push(ImageCandidate::Webp(webp.to_vec()));
    }
    for id in [CF_DIBV5, CF_DIB] {
        if has(id)
            && let Some(bytes) = read(id, MAX_DIB_BYTES)
        {
            candidates.push(ImageCandidate::Dib(bytes));
        }
    }
    if has(CF_BITMAP)
        && let Some(bytes) = read(CF_BITMAP, MAX_DIB_BYTES)
    {
        candidates.push(ImageCandidate::Dib(bytes));
    }
    if has(CF_TIFF)
        && let Some(bytes) = read(CF_TIFF, MAX_IMAGE_BYTES * 4)
    {
        candidates.push(ImageCandidate::Tiff(bytes));
    }
    if !candidates.is_empty() {
        let text_fallback = text(read).and_then(|r| match r {
            Raw::Text(t) => Some(t),
            _ => None,
        });
        return Some(Raw::Image {
            candidates,
            text_fallback,
        });
    }
    text(read)
}

fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if rgba.len() != (w as usize).checked_mul(h as usize)?.checked_mul(4)? {
        return None;
    }
    for compression in [CompressionType::Default, CompressionType::Best] {
        let mut png = Vec::new();
        if PngEncoder::new_with_quality(&mut png, compression, FilterType::Adaptive)
            .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
            .is_ok()
            && !png.is_empty()
            && png.len() <= MAX_IMAGE_BYTES
        {
            return Some(png);
        }
    }
    None
}

fn valid_dims(w: u32, h: u32) -> bool {
    w > 0
        && h > 0
        && w <= MAX_DIB_DIM
        && h <= MAX_DIB_DIM
        && u64::from(w) * u64::from(h) <= MAX_DIB_PIXELS
}

fn probe_image_dims(bytes: &[u8], format: image::ImageFormat) -> bool {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    reader.set_format(format);
    reader
        .into_dimensions()
        .is_ok_and(|(w, h)| valid_dims(w, h))
}

fn transcode_to_png(bytes: &[u8], format: image::ImageFormat) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    reader.set_format(format);
    let (w, h) = reader.into_dimensions().ok()?;
    if !valid_dims(w, h) {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes));
    reader.set_format(format);
    let decoded = reader.decode().ok()?.into_rgba8();
    encode_png(decoded.width(), decoded.height(), decoded.as_raw())
}

fn candidate_to_image(candidate: ImageCandidate) -> Option<CapturedImage> {
    match candidate {
        ImageCandidate::Png(bytes) => {
            if bytes.len() <= MAX_IMAGE_BYTES && probe_image_dims(&bytes, image::ImageFormat::Png) {
                Some(CapturedImage {
                    bytes,
                    format: ImageFormat::Png,
                })
            } else {
                None
            }
        }
        ImageCandidate::Gif(bytes) => {
            if bytes.len() <= MAX_IMAGE_BYTES && probe_image_dims(&bytes, image::ImageFormat::Gif) {
                Some(CapturedImage {
                    bytes,
                    format: ImageFormat::Gif,
                })
            } else {
                None
            }
        }
        ImageCandidate::Jpeg(bytes) => {
            transcode_to_png(&bytes, image::ImageFormat::Jpeg).map(|png| CapturedImage {
                bytes: png,
                format: ImageFormat::Png,
            })
        }
        ImageCandidate::Webp(bytes) => {
            transcode_to_png(&bytes, image::ImageFormat::WebP).map(|png| CapturedImage {
                bytes: png,
                format: ImageFormat::Png,
            })
        }
        ImageCandidate::Tiff(bytes) => {
            transcode_to_png(&bytes, image::ImageFormat::Tiff).map(|png| CapturedImage {
                bytes: png,
                format: ImageFormat::Png,
            })
        }
        ImageCandidate::Dib(dib) => {
            if let Some(embedded) = dib_embedded_image(&dib) {
                return candidate_to_image(embedded);
            }
            let (w, h, rgba) = dib_to_rgba(&dib)?;
            let png = encode_png(w, h, &rgba)?;
            Some(CapturedImage {
                bytes: png,
                format: ImageFormat::Png,
            })
        }
    }
}

/// Finishes a capture outside the clipboard lock: tries every image candidate in preference
/// order before falling back to text if every image candidate is unreadable.
pub(crate) fn capture_from_raw(
    raw: Raw,
    types: Vec<String>,
    source: (Option<String>, Option<String>),
) -> Option<ClipboardCapture> {
    let base = ClipboardCapture {
        pasteboard_types: types,
        source_bundle_id: source.0,
        source_name: source.1,
        ..ClipboardCapture::default()
    };
    Some(match raw {
        Raw::Files(files) => ClipboardCapture { files, ..base },
        Raw::Text(text) => ClipboardCapture {
            text: Some(text),
            ..base
        },
        Raw::Image {
            candidates,
            text_fallback,
        } => {
            if let Some(image) = candidates.into_iter().find_map(candidate_to_image) {
                ClipboardCapture {
                    image: Some(image),
                    ..base
                }
            } else {
                let text = text_fallback?;
                ClipboardCapture {
                    text: Some(text),
                    ..base
                }
            }
        }
    })
}

/// `CF_UNICODETEXT`: UTF-16LE up to the first NUL.
fn utf16_until_nul(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// `CF_HDROP`: a `DROPFILES` header (`pFiles` offset, point, `fNC`, `fWide`) followed by
/// NUL-terminated paths and an empty one at the end; UTF-16 when `fWide`, else the ANSI code
/// page (read as Latin-1, exact for ASCII paths).
pub(crate) fn parse_hdrop(bytes: &[u8]) -> Vec<PathBuf> {
    let (Some(offset), Some(wide)) = (le_u32(bytes, 0), le_u32(bytes, 16)) else {
        return Vec::new();
    };
    let Some(list) = usize::try_from(offset).ok().and_then(|o| bytes.get(o..)) else {
        return Vec::new();
    };
    let names: Vec<String> = if wide != 0 {
        let units: Vec<u16> = list
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        units
            .split(|u| *u == 0)
            .take_while(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    } else {
        list.split(|b| *b == 0)
            .take_while(|s| !s.is_empty())
            .map(|s| s.iter().map(|&b| char::from(b)).collect())
            .collect()
    };
    names.into_iter().map(PathBuf::from).collect()
}

/// The PNG inside `bytes`, cut after its `IEND` chunk: clipboard memory blocks can be larger
/// than what was written. `None` when it isn't a whole PNG.
pub(crate) fn trim_png(bytes: &[u8]) -> Option<&[u8]> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if !bytes.starts_with(SIGNATURE) {
        return None;
    }
    let mut pos = SIGNATURE.len();
    loop {
        let len = usize::try_from(be_u32(bytes, pos)?).ok()?;
        let kind = bytes.get(pos + 4..pos + 8)?;
        let end = pos.checked_add(12)?.checked_add(len)?;
        if end > bytes.len() {
            return None;
        }
        if kind == b"IEND" {
            return Some(&bytes[..end]);
        }
        pos = end;
    }
}

fn trim_webp(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
        return None;
    }
    let len = usize::try_from(le_u32(bytes, 4)?).ok()?;
    let end = len.checked_add(8)?;
    bytes.get(..end)
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn le_i32(b: &[u8], at: usize) -> Option<i32> {
    le_u32(b, at).map(|v| v as i32)
}

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const BI_JPEG: u32 = 4;
const BI_PNG: u32 = 5;
const BI_ALPHABITFIELDS: u32 = 6;

fn dib_embedded_image(dib: &[u8]) -> Option<ImageCandidate> {
    let header = usize::try_from(le_u32(dib, 0)?).ok()?;
    if header < 40 || header > dib.len() {
        return None;
    }
    let compression = le_u32(dib, 16)?;
    let size_image = usize::try_from(le_u32(dib, 20)?).ok()?;
    let payload = if size_image > 0 {
        let end = header.checked_add(size_image)?.min(dib.len());
        dib.get(header..end)?
    } else {
        dib.get(header..)?
    };
    match compression {
        BI_PNG => trim_png(payload).map(|p| ImageCandidate::Png(p.to_vec())),
        BI_JPEG => payload
            .starts_with(b"\xff\xd8")
            .then(|| ImageCandidate::Jpeg(payload.to_vec())),
        _ => None,
    }
}

/// One channel of a packed pixel, scaled to 8 bits.
fn channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let v = (value & mask) >> shift;
    if bits >= 8 {
        (v >> (bits - 8)) as u8
    } else {
        let max = (1u32 << bits) - 1;
        ((v * 255 + max / 2) / max) as u8
    }
}

/// A packed DIB (`CF_DIB` / `CF_DIBV5`: a `BITMAPINFOHEADER`, V4 or V5 header, optional colour
/// masks and palette, then the pixel rows) as straight RGBA8, top row first: `(width, height,
/// pixels)`. 1/4/8-bit palette, 16/32-bit with masks and 24-bit images are read; compressed
/// ones (RLE, embedded JPEG/PNG) give `None`. A 32-bit image whose alpha bytes are all 0 (the
/// usual "unused" byte) is opaque.
pub(crate) fn dib_to_rgba(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let header = usize::try_from(le_u32(dib, 0)?).ok()?;
    if header < 40 || header > dib.len() {
        return None;
    }
    let width = le_i32(dib, 4)?;
    let raw_height = le_i32(dib, 8)?;
    let bits = le_u16(dib, 14)?;
    let compression = le_u32(dib, 16)?;
    let size_image = usize::try_from(le_u32(dib, 20)?).ok()?;
    let colors_used = le_u32(dib, 32)?;

    let top_down = raw_height < 0;
    let w = u32::try_from(width).ok().filter(|w| *w > 0)?;
    let h = raw_height.unsigned_abs();
    if h == 0 || w > MAX_DIB_DIM || h > MAX_DIB_DIM || u64::from(w) * u64::from(h) > MAX_DIB_PIXELS
    {
        return None;
    }
    if !matches!(compression, BI_RGB | BI_BITFIELDS | BI_ALPHABITFIELDS) {
        return None;
    }

    let mut offset = header;
    let (mut rmask, mut gmask, mut bmask, mut amask) = match bits {
        16 => (0x7C00, 0x03E0, 0x001F, 0),
        32 => (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000),
        _ => (0, 0, 0, 0),
    };
    if compression != BI_RGB {
        if !matches!(bits, 16 | 32) {
            return None;
        }
        let mask_count = if compression == BI_ALPHABITFIELDS {
            4
        } else {
            3
        };
        // At byte 40 either way: right after a 40-byte header, or inside a V2+ header.
        let at = 40;
        if header == 40 {
            offset += mask_count * 4;
        }
        rmask = le_u32(dib, at)?;
        gmask = le_u32(dib, at + 4)?;
        bmask = le_u32(dib, at + 8)?;
        amask = if mask_count == 4 || header >= 56 {
            le_u32(dib, at + 12).unwrap_or(0)
        } else {
            0
        };
    }

    let palette_len = if bits <= 8 {
        if colors_used == 0 {
            1usize << bits
        } else {
            usize::try_from(colors_used).ok()?.min(1 << bits)
        }
    } else {
        usize::try_from(colors_used).ok()?
    };
    let palette_at = offset;
    offset = offset.checked_add(palette_len.checked_mul(4)?)?;

    let stride = (usize::try_from(w).ok()? * usize::from(bits)).div_ceil(32) * 4;
    let rows = usize::try_from(h).ok()?;
    let pixel_bytes = stride.checked_mul(rows)?;
    // GDI's CF_DIBV5 synthesis often copies 12-byte BI_BITFIELDS masks after the V5 header
    // even though the header already holds them; accept both exact and GlobalSize-padded blocks.
    if header >= 56
        && compression == BI_BITFIELDS
        && dib.len() >= offset.saturating_add(12).saturating_add(pixel_bytes)
        && (dib.get(offset..offset + 12) == dib.get(40..52)
            || ((size_image == 0 || size_image == pixel_bytes)
                && dib.len() - pixel_bytes == offset + 12))
    {
        offset += 12;
    }
    // Embedded ICC profile in BITMAPV5HEADER placed before the pixel array.
    if header >= 124
        && let (Some(profile_data), Some(profile_size)) = (le_u32(dib, 112), le_u32(dib, 116))
        && profile_data > 0
        && profile_size > 0
        && let Some(profile_end) = (profile_data as usize).checked_add(profile_size as usize)
        && profile_data as usize >= offset
        && dib.len() >= profile_end.saturating_add(pixel_bytes)
    {
        offset = profile_end;
    }
    let pixels = dib.get(offset..offset.checked_add(pixel_bytes)?)?;

    let palette: Vec<[u8; 4]> = if bits <= 8 {
        dib.get(palette_at..palette_at + palette_len * 4)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[2], c[1], c[0], 255])
            .collect()
    } else {
        Vec::new()
    };

    let width_px = usize::try_from(w).ok()?;
    let mut out = Vec::with_capacity(width_px * rows * 4);
    for y in 0..rows {
        let src_row = if top_down { y } else { rows - 1 - y };
        let row = &pixels[src_row * stride..][..stride];
        for x in 0..width_px {
            let px: [u8; 4] = match bits {
                32 => {
                    let v = u32::from_le_bytes(row[x * 4..x * 4 + 4].try_into().ok()?);
                    [
                        channel(v, rmask),
                        channel(v, gmask),
                        channel(v, bmask),
                        if amask == 0 { 255 } else { channel(v, amask) },
                    ]
                }
                24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                16 => {
                    let v = u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]));
                    [channel(v, rmask), channel(v, gmask), channel(v, bmask), 255]
                }
                1 | 4 | 8 => {
                    let bit = x * usize::from(bits);
                    let byte = row[bit / 8];
                    let shift = 8 - usize::from(bits) - bit % 8;
                    let index = usize::from((byte >> shift) & ((1u16 << bits) - 1) as u8);
                    *palette.get(index)?
                }
                _ => return None,
            };
            out.extend_from_slice(&px);
        }
    }
    if bits == 32 && amask != 0 && out.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        for p in out.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
    }
    Some((w, h, out))
}

/// Another app kept the clipboard open through every retry; reading again later may work.
#[cfg(target_os = "windows")]
#[derive(Debug)]
pub(crate) struct ClipboardBusy;

/// Reads the clipboard now (called from the listener's worker on each change). `Ok(None)` when
/// it holds nothing Launch keeps, or is concealed and `skip_concealed`.
#[cfg(target_os = "windows")]
pub(crate) fn read_capture(
    skip_concealed: bool,
) -> Result<Option<ClipboardCapture>, ClipboardBusy> {
    let Some((raw, types)) = launch_macos_ffi::clipboard::read(|formats, read| {
        let list: Vec<Format<'_>> = formats
            .iter()
            .map(|f| Format {
                id: f.id,
                name: &f.name,
            })
            .collect();
        let types: Vec<String> = formats.iter().map(|f| f.name.clone()).collect();
        (read_raw(&list, read, skip_concealed), types)
    }) else {
        return Err(ClipboardBusy);
    };
    let Some(raw) = raw else {
        return Ok(None);
    };
    let source = launch_macos_ffi::foreground::foreground_window()
        .and_then(launch_macos_ffi::foreground::window_process_name)
        .map(|exe| {
            let name = exe
                .rsplit_once('.')
                .map_or(exe.as_str(), |(stem, _)| stem)
                .to_owned();
            (Some(exe), Some(name))
        })
        .unwrap_or((None, None));
    Ok(capture_from_raw(raw, types, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(id: u32, name: &str) -> Format<'_> {
        Format { id, name }
    }

    /// A 2×2 32-bit DIBV5 laid out as Rune's `pack_dibv5` writes it: BGRA, bottom row first,
    /// BI_BITFIELDS with the masks inside the 124-byte header.
    fn dibv5_2x2(alpha: u8) -> Vec<u8> {
        let mut out = vec![0u8; 124];
        out[0..4].copy_from_slice(&124u32.to_le_bytes());
        out[4..8].copy_from_slice(&2i32.to_le_bytes());
        out[8..12].copy_from_slice(&2i32.to_le_bytes());
        out[12..14].copy_from_slice(&1u16.to_le_bytes());
        out[14..16].copy_from_slice(&32u16.to_le_bytes());
        out[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        out[20..24].copy_from_slice(&16u32.to_le_bytes());
        out[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        out[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        out[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        out[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
        // Bottom row: blue, white. Top row: red, green.
        out.extend_from_slice(&[255, 0, 0, alpha, 255, 255, 255, alpha]);
        out.extend_from_slice(&[0, 0, 255, alpha, 0, 255, 0, alpha]);
        out
    }

    fn info_header(width: i32, height: i32, bits: u16, compression: u32, colors: u32) -> Vec<u8> {
        let mut out = vec![0u8; 40];
        out[0..4].copy_from_slice(&40u32.to_le_bytes());
        out[4..8].copy_from_slice(&width.to_le_bytes());
        out[8..12].copy_from_slice(&height.to_le_bytes());
        out[12..14].copy_from_slice(&1u16.to_le_bytes());
        out[14..16].copy_from_slice(&bits.to_le_bytes());
        out[16..20].copy_from_slice(&compression.to_le_bytes());
        out[32..36].copy_from_slice(&colors.to_le_bytes());
        out
    }

    #[test]
    fn dibv5_bitfields_with_alpha() {
        let (w, h, rgba) = dib_to_rgba(&dibv5_2x2(128)).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            rgba,
            vec![
                255, 0, 0, 128, 0, 255, 0, 128, // top: red, green
                0, 0, 255, 128, 255, 255, 255, 128, // bottom: blue, white
            ]
        );
    }

    #[test]
    fn all_zero_alpha_is_opaque() {
        let (_, _, rgba) = dib_to_rgba(&dibv5_2x2(0)).unwrap();
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn dib_24_bit_bottom_up_with_row_padding() {
        // 1×2, 24-bit: each 3-byte row padded to 4.
        let mut dib = info_header(1, 2, 24, BI_RGB, 0);
        dib.extend_from_slice(&[0, 0, 255, 0]); // bottom: red (BGR)
        dib.extend_from_slice(&[255, 0, 0, 0]); // top: blue
        let (w, h, rgba) = dib_to_rgba(&dib).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(rgba, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn dib_top_down_32_bit_rgb() {
        let mut dib = info_header(1, -2, 32, BI_RGB, 0);
        dib.extend_from_slice(&[0, 0, 255, 0]); // first row stored = top: red
        dib.extend_from_slice(&[0, 255, 0, 0]); // green
        let (_, _, rgba) = dib_to_rgba(&dib).unwrap();
        assert_eq!(rgba, vec![255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn dib_info_header_bitfields_masks_follow_header() {
        // 16-bit 565 with masks after a 40-byte header.
        let mut dib = info_header(1, 1, 16, BI_BITFIELDS, 0);
        dib.extend_from_slice(&0xF800u32.to_le_bytes());
        dib.extend_from_slice(&0x07E0u32.to_le_bytes());
        dib.extend_from_slice(&0x001Fu32.to_le_bytes());
        dib.extend_from_slice(&0xF800u16.to_le_bytes()); // pure red
        dib.extend_from_slice(&[0, 0]); // row padding
        let (_, _, rgba) = dib_to_rgba(&dib).unwrap();
        assert_eq!(rgba, vec![255, 0, 0, 255]);
    }

    #[test]
    fn dib_8_bit_palette() {
        let mut dib = info_header(2, 1, 8, BI_RGB, 2);
        dib.extend_from_slice(&[0, 0, 0, 0, 0, 255, 255, 0]); // black, yellow (BGRX)
        dib.extend_from_slice(&[1, 0, 0, 0]); // pixels 1, 0 + padding
        let (_, _, rgba) = dib_to_rgba(&dib).unwrap();
        assert_eq!(rgba, vec![255, 255, 0, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn dib_rejects_truncated_compressed_and_huge() {
        let dib = dibv5_2x2(255);
        assert!(dib_to_rgba(&dib[..dib.len() - 1]).is_none());
        let mut rle = info_header(1, 1, 8, 1, 0);
        rle.extend_from_slice(&[0; 1028]);
        assert!(dib_to_rgba(&rle).is_none());
        assert!(dib_to_rgba(&info_header(100_000, 1, 32, BI_RGB, 0)).is_none());
        assert!(dib_to_rgba(&[1, 2, 3]).is_none());
    }

    #[test]
    fn dib_capture_becomes_png() {
        let cap = capture_from_raw(
            Raw::Image {
                candidates: vec![ImageCandidate::Dib(dibv5_2x2(255))],
                text_fallback: None,
            },
            vec![],
            (None, None),
        )
        .unwrap();
        let img = cap.image.unwrap();
        assert_eq!(img.format, ImageFormat::Png);
        let decoded = image::load_from_memory(&img.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn dibv5_duplicate_masks_with_padding_and_zero_size_image() {
        let mut dib = vec![0u8; 124];
        dib[0..4].copy_from_slice(&124u32.to_le_bytes());
        dib[4..8].copy_from_slice(&2i32.to_le_bytes());
        dib[8..12].copy_from_slice(&2i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        dib[20..24].copy_from_slice(&0u32.to_le_bytes()); // biSizeImage == 0
        dib[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        dib[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        dib[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        dib[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
        // GDI duplicate 12-byte bitmasks before pixel rows, plus GlobalSize heap padding after.
        dib.extend_from_slice(&0x00FF_0000u32.to_le_bytes());
        dib.extend_from_slice(&0x0000_FF00u32.to_le_bytes());
        dib.extend_from_slice(&0x0000_00FFu32.to_le_bytes());
        dib.extend_from_slice(&[255, 0, 0, 255, 255, 255, 255, 255]);
        dib.extend_from_slice(&[0, 0, 255, 255, 0, 255, 0, 255]);
        dib.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
        let (w, h, rgba) = dib_to_rgba(&dib).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[..8], &[255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn bad_dibv5_falls_back_to_dib_and_text_when_all_images_fail() {
        let cap = capture_from_raw(
            Raw::Image {
                candidates: vec![
                    ImageCandidate::Dib(vec![1, 2, 3]),
                    ImageCandidate::Dib(dibv5_2x2(255)),
                ],
                text_fallback: Some("fallback".to_owned()),
            },
            vec![],
            (None, None),
        )
        .unwrap();
        assert!(cap.image.is_some());
        assert!(cap.text.is_none());

        let cap = capture_from_raw(
            Raw::Image {
                candidates: vec![ImageCandidate::Dib(vec![1, 2, 3])],
                text_fallback: Some("fallback".to_owned()),
            },
            vec![],
            (None, None),
        )
        .unwrap();
        assert!(cap.image.is_none());
        assert_eq!(cap.text.as_deref(), Some("fallback"));
    }

    #[test]
    fn registered_jpeg_webp_and_gif_capture() {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 140, 220, 255]));
        let encode = |fmt: image::ImageFormat| {
            let mut buf = Vec::new();
            image::DynamicImage::ImageRgba8(img.clone())
                .write_to(&mut Cursor::new(&mut buf), fmt)
                .unwrap();
            buf
        };
        let jpg = encode(image::ImageFormat::Jpeg);
        let webp = encode(image::ImageFormat::WebP);
        let gif = encode(image::ImageFormat::Gif);

        let jpg_cap = capture_from_raw(
            Raw::Image {
                candidates: vec![ImageCandidate::Jpeg(jpg)],
                text_fallback: None,
            },
            vec![],
            (None, None),
        )
        .unwrap();
        assert_eq!(jpg_cap.image.unwrap().format, ImageFormat::Png);

        let webp_cap = capture_from_raw(
            Raw::Image {
                candidates: vec![ImageCandidate::Webp(webp)],
                text_fallback: None,
            },
            vec![],
            (None, None),
        )
        .unwrap();
        assert_eq!(webp_cap.image.unwrap().format, ImageFormat::Png);

        let gif_cap = capture_from_raw(
            Raw::Image {
                candidates: vec![ImageCandidate::Gif(gif)],
                text_fallback: None,
            },
            vec![],
            (None, None),
        )
        .unwrap();
        assert_eq!(gif_cap.image.unwrap().format, ImageFormat::Gif);
    }

    fn hdrop_wide(paths: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&20u32.to_le_bytes()); // pFiles
        out.extend_from_slice(&[0; 8]); // pt
        out.extend_from_slice(&0u32.to_le_bytes()); // fNC
        out.extend_from_slice(&1u32.to_le_bytes()); // fWide
        for p in paths {
            for u in p.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(&[0, 0]);
        // Clipboard blocks may be rounded up with garbage after the list.
        out.extend_from_slice(&[0x41, 0, 0, 0]);
        out
    }

    #[test]
    fn hdrop_wide_paths() {
        let bytes = hdrop_wide(&[r"C:\Users\Dev\Notes ü.txt", r"D:\b.png"]);
        assert_eq!(
            parse_hdrop(&bytes),
            vec![
                PathBuf::from(r"C:\Users\Dev\Notes ü.txt"),
                PathBuf::from(r"D:\b.png")
            ]
        );
    }

    #[test]
    fn hdrop_ansi_and_malformed() {
        let mut bytes = vec![0u8; 20];
        bytes[0] = 20;
        bytes.extend_from_slice(b"C:\\a.txt\0C:\\b\0\0");
        assert_eq!(
            parse_hdrop(&bytes),
            vec![PathBuf::from(r"C:\a.txt"), PathBuf::from(r"C:\b")]
        );
        assert!(parse_hdrop(&[1, 2]).is_empty());
        let mut bad = vec![0u8; 20];
        bad[0] = 200;
        assert!(parse_hdrop(&bad).is_empty());
    }

    #[test]
    fn png_is_trimmed_after_iend() {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut padded = png.clone();
        padded.extend_from_slice(&[0; 13]);
        assert_eq!(trim_png(&padded), Some(png.as_slice()));
        assert!(trim_png(&png[..png.len() - 1]).is_none());
        assert!(trim_png(b"not a png").is_none());
    }

    #[test]
    fn concealed_markers() {
        let mut read = |id: u32, _: usize| -> Option<Vec<u8>> {
            Some(match id {
                100 => 0u32.to_le_bytes().to_vec(),
                _ => 1u32.to_le_bytes().to_vec(),
            })
        };
        let text = fmt(CF_UNICODETEXT, "CF_UNICODETEXT");
        assert!(is_concealed(
            &[
                text,
                fmt(49_000, "ExcludeClipboardContentFromMonitorProcessing")
            ],
            &mut read
        ));
        assert!(is_concealed(
            &[text, fmt(100, "CanIncludeInClipboardHistory")],
            &mut read
        ));
        assert!(!is_concealed(
            &[text, fmt(100, "CanUploadToCloudClipboard")],
            &mut read
        ));
        assert!(!is_concealed(
            &[text, fmt(101, "CanIncludeInClipboardHistory")],
            &mut read
        ));
        assert!(!is_concealed(&[text], &mut read));
    }

    fn utf16z(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .chain([0xAA, 0xBB])
            .collect()
    }

    #[test]
    fn prefers_files_then_image_then_text() {
        let png = {
            let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
            let mut png = Vec::new();
            img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            png
        };
        let png_ref = png.clone();
        let mut read = move |id: u32, _: usize| -> Option<Vec<u8>> {
            Some(match id {
                CF_HDROP => hdrop_wide(&[r"C:\x.png"]),
                CF_UNICODETEXT => utf16z("hello"),
                CF_DIB => vec![1, 2, 3],
                50_000 => png_ref.clone(),
                _ => return None,
            })
        };
        let text = fmt(CF_UNICODETEXT, "CF_UNICODETEXT");
        let all = [text, fmt(50_000, "PNG"), fmt(CF_HDROP, "CF_HDROP")];
        assert_eq!(
            read_raw(&all, &mut read, true),
            Some(Raw::Files(vec![PathBuf::from(r"C:\x.png")]))
        );
        assert_eq!(
            read_raw(&all[..2], &mut read, true),
            Some(Raw::Image {
                candidates: vec![ImageCandidate::Png(png.clone())],
                text_fallback: Some("hello".to_owned()),
            })
        );
        assert_eq!(
            read_raw(&[text, fmt(CF_DIB, "CF_DIB")], &mut read, true),
            Some(Raw::Image {
                candidates: vec![ImageCandidate::Dib(vec![1, 2, 3])],
                text_fallback: Some("hello".to_owned()),
            })
        );
        assert_eq!(
            read_raw(&[text], &mut read, true),
            Some(Raw::Text("hello".to_owned()))
        );
        // Excel: text plus a picture of the cells; the text wins.
        assert_eq!(
            read_raw(
                &[text, fmt(50_000, "PNG"), fmt(49_500, "Csv")],
                &mut read,
                true
            ),
            Some(Raw::Text("hello".to_owned()))
        );
    }

    #[test]
    fn concealed_copy_is_skipped_only_when_asked() {
        let mut read = |id: u32, _: usize| -> Option<Vec<u8>> {
            (id == CF_UNICODETEXT).then(|| utf16z("secret"))
        };
        let formats = [
            fmt(CF_UNICODETEXT, "CF_UNICODETEXT"),
            fmt(49_000, "ExcludeClipboardContentFromMonitorProcessing"),
        ];
        assert_eq!(read_raw(&formats, &mut read, true), None);
        assert_eq!(
            read_raw(&formats, &mut read, false),
            Some(Raw::Text("secret".to_owned()))
        );
    }

    #[test]
    fn empty_or_unreadable_gives_none() {
        let mut none = |_: u32, _: usize| -> Option<Vec<u8>> { None };
        assert_eq!(read_raw(&[], &mut none, true), None);
        assert_eq!(
            read_raw(&[fmt(CF_UNICODETEXT, "CF_UNICODETEXT")], &mut none, true),
            None
        );
        let mut empty = |_: u32, _: usize| -> Option<Vec<u8>> { Some(vec![0, 0]) };
        assert_eq!(
            read_raw(&[fmt(CF_UNICODETEXT, "CF_UNICODETEXT")], &mut empty, true),
            None
        );
    }
}
