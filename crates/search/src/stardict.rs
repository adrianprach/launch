//! Offline dictionary lookups from StarDict dictionaries (Linux has no system dictionary).
//!
//! Reads the dictionaries a user installed for `sdcv`/StarDict/GoldenDict: each is an `.ifo`
//! (metadata), an `.idx` (sorted headwords with offsets) and a `.dict` or dictzip `.dict.dz`
//! (definitions), found under `$STARDICT_DATA_DIR/dic`, `~/.stardict/dic`,
//! `$XDG_DATA_HOME/stardict/dic` and `/usr/share/stardict/dic`. Plain-text (`m`), HTML (`h`),
//! XDXF (`x`) and Pango (`g`) entries are turned into plain text for
//! [`crate::dictionary::Entry::parse`]. Files only; no network.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// One loaded dictionary: its name, the index, and where the definitions are read from.
pub struct Dictionary {
    pub name: String,
    same_type: Option<char>,
    /// `(lowercased headword, offset, size)`, sorted by headword (stable, so the first of
    /// several entries for a word stays first).
    index: Vec<(Box<str>, u64, u32)>,
    body: Body,
}

/// Where definitions come from. Only a gzip file without dictzip's chunk table is held in
/// memory; otherwise each lookup reads just the bytes (or dictzip chunks) it needs.
enum Body {
    File(PathBuf),
    Dictzip(Dictzip),
    Memory(Vec<u8>),
}

impl Body {
    fn open(base: &str) -> Option<Self> {
        let plain = PathBuf::from(format!("{base}.dict"));
        if plain.is_file() {
            return Some(Body::File(plain));
        }
        let dz = PathBuf::from(format!("{base}.dict.dz"));
        match Dictzip::open(&dz) {
            Some(dz) => Some(Body::Dictzip(dz)),
            None => gunzip(&std::fs::read(&dz).ok()?).map(Body::Memory),
        }
    }

    fn read(&self, offset: u64, size: u32) -> Option<Vec<u8>> {
        match self {
            Body::File(path) => {
                let mut file = std::fs::File::open(path).ok()?;
                file.seek(SeekFrom::Start(offset)).ok()?;
                let mut out = vec![0; size as usize];
                file.read_exact(&mut out).ok()?;
                Some(out)
            }
            Body::Dictzip(dz) => dz.read(offset, size),
            Body::Memory(data) => {
                let start = usize::try_from(offset).ok()?;
                Some(data.get(start..start.checked_add(size as usize)?)?.to_vec())
            }
        }
    }
}

/// A dictzip file: gzip whose `RA` extra field lists the compressed size of each fixed-size
/// chunk, each flushed so it inflates on its own.
struct Dictzip {
    path: PathBuf,
    chunk_len: u64,
    /// Each chunk's `(offset in the file, compressed size)`.
    chunks: Vec<(u64, u64)>,
}

impl Dictzip {
    fn open(path: &Path) -> Option<Self> {
        let mut file = BufReader::new(std::fs::File::open(path).ok()?);
        let mut head = [0u8; 10];
        file.read_exact(&mut head).ok()?;
        let flags = head[3];
        if head[..3] != [0x1f, 0x8b, 8] || flags & 0x04 == 0 {
            return None;
        }
        let mut len = [0u8; 2];
        file.read_exact(&mut len).ok()?;
        let mut extra = vec![0u8; u16::from_le_bytes(len) as usize];
        file.read_exact(&mut extra).ok()?;
        let skip_cstr = |file: &mut BufReader<std::fs::File>| {
            let mut sink = Vec::new();
            file.read_until(0, &mut sink).ok()
        };
        if flags & 0x08 != 0 {
            skip_cstr(&mut file)?;
        }
        if flags & 0x10 != 0 {
            skip_cstr(&mut file)?;
        }
        if flags & 0x02 != 0 {
            file.read_exact(&mut [0u8; 2]).ok()?;
        }
        let mut at = file.stream_position().ok()?;

        let u16_at = |b: &[u8], i: usize| Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]));
        let mut rest = extra.as_slice();
        while rest.len() >= 4 {
            let field_len = u16_at(rest, 2)? as usize;
            let data = rest.get(4..4 + field_len)?;
            if &rest[..2] == b"RA" {
                let chunk_len = u64::from(u16_at(data, 2)?);
                let count = u16_at(data, 4)? as usize;
                let mut chunks = Vec::with_capacity(count);
                for i in 0..count {
                    let size = u64::from(u16_at(data, 6 + 2 * i)?);
                    chunks.push((at, size));
                    at += size;
                }
                return (chunk_len > 0).then(|| Self {
                    path: path.to_path_buf(),
                    chunk_len,
                    chunks,
                });
            }
            rest = &rest[4 + field_len..];
        }
        None
    }

    fn read(&self, offset: u64, size: u32) -> Option<Vec<u8>> {
        let end = offset.checked_add(u64::from(size))?;
        let first = offset / self.chunk_len;
        let last = end.saturating_sub(1).max(offset) / self.chunk_len;
        let mut file = std::fs::File::open(&self.path).ok()?;
        let mut plain = Vec::new();
        for i in first..=last {
            let &(at, len) = self.chunks.get(usize::try_from(i).ok()?)?;
            file.seek(SeekFrom::Start(at)).ok()?;
            let mut packed = vec![0; usize::try_from(len).ok()?];
            file.read_exact(&mut packed).ok()?;
            let mut inflater = flate2::Decompress::new(false);
            let mut out = Vec::with_capacity(self.chunk_len as usize);
            inflater
                .decompress_vec(&packed, &mut out, flate2::FlushDecompress::Sync)
                .ok()?;
            plain.extend_from_slice(&out);
        }
        let skip = usize::try_from(offset - first * self.chunk_len).ok()?;
        Some(plain.get(skip..skip + size as usize)?.to_vec())
    }
}

impl Dictionary {
    /// Loads the dictionary whose `.ifo` is at `ifo`.
    pub fn open(ifo: &Path) -> Option<Self> {
        let info = std::fs::read_to_string(ifo).ok()?;
        if !info.starts_with("StarDict's dict ifo file") {
            return None;
        }
        let field = |key: &str| {
            info.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map(str::trim)
        };
        let name = field("bookname").unwrap_or("Dictionary").to_owned();
        let same_type = field("sametypesequence").and_then(|s| s.chars().next());
        let offset_bits: u32 = field("idxoffsetbits")
            .and_then(|v| v.parse().ok())
            .unwrap_or(32);
        // Names often contain dots (`dictd_www.dict.org_wn.ifo`), so siblings are built by
        // appending, not with `Path::with_extension`.
        let base = ifo.to_str()?.strip_suffix(".ifo")?;
        let sibling = |ext: &str| PathBuf::from(format!("{base}.{ext}"));
        let idx = std::fs::read(sibling("idx"))
            .ok()
            .or_else(|| gunzip(&std::fs::read(sibling("idx.gz")).ok()?))?;
        let mut index: Vec<(Box<str>, u64, u32)> = parse_index(&idx, offset_bits == 64)?
            .into_iter()
            .map(|(word, offset, size)| (word.to_lowercase().into_boxed_str(), offset, size))
            .collect();
        index.sort_by(|a, b| a.0.cmp(&b.0));
        Some(Self {
            name,
            same_type,
            index,
            body: Body::open(base)?,
        })
    }

    /// The plain-text entry for `term` (case-insensitive), if the dictionary has it.
    pub fn define(&self, term: &str) -> Option<String> {
        let key = term.trim().to_lowercase();
        if key.is_empty() {
            return None;
        }
        let at = self
            .index
            .partition_point(|(word, _, _)| word.as_ref() < key.as_str());
        let (_, offset, size) = self.index.get(at).filter(|(w, _, _)| **w == *key)?;
        let bytes = self.body.read(*offset, *size)?;
        let text = entry_text(&bytes, self.same_type);
        let text = wordnet_to_plain(&text).unwrap_or(text);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// StarDict's dictionary folders, most specific first.
pub fn dictionary_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("STARDICT_DATA_DIR").filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(d).join("dic"));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(home) = std::env::var_os("USERPROFILE").filter(|d| !d.is_empty()) {
            dirs.push(PathBuf::from(home).join(".stardict").join("dic"));
        }
        dirs.push(launch_core::DataDir::resolve().join("stardict").join("dic"));
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|d| !d.is_empty()) {
            dirs.push(PathBuf::from(appdata).join("stardict").join("dic"));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        dirs.extend(launch_core::xdg::home().map(|h| h.join(".stardict/dic")));
        dirs.extend(launch_core::xdg::data_home().map(|d| d.join("stardict/dic")));
        dirs.push(PathBuf::from("/usr/share/stardict/dic"));
    }
    dirs
}

/// Every dictionary under `dirs` (an `.ifo` up to two folders deep), sorted by file path.
pub fn load_all(dirs: &[PathBuf]) -> Vec<Dictionary> {
    let mut ifos = Vec::new();
    for dir in dirs {
        collect_ifos(dir, 0, &mut ifos);
    }
    ifos.sort();
    ifos.dedup();
    ifos.iter().filter_map(|p| Dictionary::open(p)).collect()
}

static INSTALLED: OnceLock<Vec<Dictionary>> = OnceLock::new();

/// The installed dictionaries, loaded on first use and kept. Finding none isn't kept, so a
/// dictionary installed while Launch runs works on the next lookup.
fn installed() -> &'static [Dictionary] {
    if let Some(dicts) = INSTALLED.get() {
        return dicts;
    }
    let dicts = load_all(&dictionary_dirs());
    if dicts.is_empty() {
        return &[];
    }
    INSTALLED.get_or_init(|| dicts)
}

/// [`crate::dictionary::LookupFn`] over the installed dictionaries: the first one with an entry
/// answers. Loading happens off the UI thread, where answers are computed.
pub fn installed_lookup(term: &str) -> Option<String> {
    installed().iter().find_map(|d| d.define(term))
}

/// Every headword in the installed dictionaries (loading them if needed), for spelling
/// suggestions.
pub fn installed_headwords() -> Vec<String> {
    installed()
        .iter()
        .flat_map(|d| d.index.iter().map(|(word, ..)| word.to_string()))
        .collect()
}

/// Whether any StarDict dictionary is installed (cheap: looks for an `.ifo` only).
pub fn any_installed() -> bool {
    let mut ifos = Vec::new();
    for dir in dictionary_dirs() {
        collect_ifos(&dir, 0, &mut ifos);
        if !ifos.is_empty() {
            return true;
        }
    }
    false
}

fn collect_ifos(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 2 {
                collect_ifos(&path, depth + 1, out);
            }
        } else if path.extension().is_some_and(|e| e == "ifo") {
            out.push(path);
        }
    }
}

fn parse_index(idx: &[u8], offsets_64: bool) -> Option<Vec<(String, u64, u32)>> {
    let mut out = Vec::new();
    let mut rest = idx;
    let offset_len = if offsets_64 { 8 } else { 4 };
    while !rest.is_empty() {
        let nul = rest.iter().position(|&b| b == 0)?;
        let word = String::from_utf8_lossy(&rest[..nul]).into_owned();
        rest = &rest[nul + 1..];
        if rest.len() < offset_len + 4 {
            return None;
        }
        let offset = if offsets_64 {
            u64::from_be_bytes(rest[..8].try_into().ok()?)
        } else {
            u64::from(u32::from_be_bytes(rest[..4].try_into().ok()?))
        };
        let size = u32::from_be_bytes(rest[offset_len..offset_len + 4].try_into().ok()?);
        rest = &rest[offset_len + 4..];
        out.push((word, offset, size));
    }
    Some(out)
}

/// An entry's bytes as plain text. With `sametypesequence` the bytes are that type's data
/// directly; otherwise each field is a type byte followed by NUL-terminated text (lowercase
/// types) or a 4-byte length and binary data (uppercase types, skipped).
fn entry_text(bytes: &[u8], same_type: Option<char>) -> String {
    if let Some(t) = same_type {
        return field_text(t, &String::from_utf8_lossy(bytes));
    }
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some((&t, tail)) = rest.split_first() {
        let t = t as char;
        if t.is_ascii_uppercase() {
            let Some(len) = tail
                .get(..4)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_be_bytes)
            else {
                break;
            };
            rest = tail.get(4 + len as usize..).unwrap_or_default();
            continue;
        }
        let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        out.push(field_text(t, &String::from_utf8_lossy(&tail[..end])));
        rest = tail.get(end + 1..).unwrap_or_default();
    }
    out.join("\n")
}

fn field_text(kind: char, text: &str) -> String {
    match kind {
        'h' | 'x' | 'g' => strip_markup(text),
        _ => text.to_owned(),
    }
}

/// Drops tags (`<br>`/`</p>`/`</div>`/`</li>` become line breaks) and decodes common entities.
fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            rest = &rest[lt..];
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split([' ', '/'])
            .next()
            .unwrap_or("");
        if matches!(name, "br" | "p" | "div" | "li" | "tr" | "def") {
            out.push('\n');
        }
        rest = &rest[lt + gt + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// Rewrites a WordNet entry in dictd layout into the plain-text shape
/// [`crate::dictionary::Entry::parse`] reads (`noun 1 definition: example | example 2 …`).
/// `None` when the text isn't in that layout.
///
/// ```text
/// run
///      n 1: a score in baseball made by a runner touching all four bases
///           safely; "the Yankees scored 3 runs" [syn: {tally}]
///      2: the act of testifying
///      v 1: move fast by using one's feet
/// ```
fn wordnet_to_plain(text: &str) -> Option<String> {
    let mut lines = text.lines().peekable();
    // The headword line, unindented, comes first.
    if lines
        .peek()
        .is_some_and(|l| !l.starts_with(char::is_whitespace))
    {
        lines.next();
    }
    // (part of speech, senses); each sense is its joined text.
    let mut parts: Vec<(&str, Vec<String>)> = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (pos, rest) = split_pos(trimmed);
        let (numbered, rest) = split_sense_number(rest);
        if let Some(pos) = pos {
            parts.push((pos, Vec::new()));
        }
        let part = parts.last_mut()?;
        if pos.is_some() || numbered || part.1.is_empty() {
            part.1.push(rest.to_owned());
        } else if let Some(sense) = part.1.last_mut() {
            sense.push(' ');
            sense.push_str(rest);
        }
    }
    if parts.is_empty() || parts.iter().all(|(_, senses)| senses.is_empty()) {
        return None;
    }
    let mut out = String::new();
    for (pos, senses) in &parts {
        out.push_str(pos);
        for (i, sense) in senses.iter().enumerate() {
            if senses.len() > 1 {
                out.push_str(&format!(" {}", i + 1));
            }
            out.push(' ');
            let sense = wordnet_sense(sense);
            out.push_str(&sense);
            // The parser starts a new sense or part of speech after a sentence end.
            if !sense.ends_with(['.', '!', '?']) {
                out.push('.');
            }
        }
        out.push(' ');
    }
    Some(out.trim().to_owned())
}

/// `n 1: …` / `adj : …` → (`noun`, `1: …` / `: …`).
fn split_pos(line: &str) -> (Option<&'static str>, &str) {
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let pos = match word.trim_end_matches(':') {
        "n" => "noun",
        "v" => "verb",
        "adj" | "a" | "s" => "adjective",
        "adv" | "r" => "adverb",
        _ => return (None, line),
    };
    let rest = rest.trim_start();
    // A part-of-speech marker is followed by `:` or a sense number and `:`.
    if word.ends_with(':') || rest.starts_with(':') || split_sense_number(rest).0 {
        (Some(pos), rest)
    } else {
        (None, line)
    }
}

/// `1: …` → (true, `…`); `: …` → (false, `…`); anything else unchanged.
fn split_sense_number(text: &str) -> (bool, &str) {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = text[digits..].trim_start().strip_prefix(':')
    {
        return (true, rest.trim_start());
    }
    match text.strip_prefix(':') {
        Some(rest) => (false, rest.trim_start()),
        None => (false, text),
    }
}

/// `definition; "example"; "example" [syn: {x}]` → `definition: example | example`.
fn wordnet_sense(sense: &str) -> String {
    let mut text = sense.to_owned();
    while let Some(start) = text.find(" [") {
        let Some(len) = text[start..].find(']') else {
            break;
        };
        text.replace_range(start..start + len + 1, "");
    }
    let text = text.replace(['{', '}'], "");
    let (definition, examples) = match text.find("; \"") {
        Some(at) => (&text[..at], &text[at + 1..]),
        None => (text.as_str(), ""),
    };
    let examples: Vec<&str> = examples
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .collect();
    let definition = definition.trim().trim_end_matches(';').trim();
    if examples.is_empty() {
        definition.to_owned()
    } else {
        format!("{definition}: {}", examples.join(" | "))
    }
}

/// Decompresses gzip (dictzip `.dz` files are gzip with an extra header field).
fn gunzip(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Writes a StarDict dictionary named `stem` into `dir` from `(word, definition)` pairs.
    fn write_dict(
        dir: &Path,
        stem: &str,
        same_type: Option<&str>,
        entries: &[(&str, Vec<u8>)],
        dz: bool,
    ) {
        std::fs::create_dir_all(dir).unwrap();
        let mut sorted: Vec<_> = entries.to_vec();
        sorted.sort_by_key(|e| e.0.to_lowercase());
        let (mut idx, mut data) = (Vec::new(), Vec::new());
        for (word, def) in &sorted {
            idx.extend_from_slice(word.as_bytes());
            idx.push(0);
            idx.extend_from_slice(&(data.len() as u32).to_be_bytes());
            idx.extend_from_slice(&(def.len() as u32).to_be_bytes());
            data.extend_from_slice(def);
        }
        let mut ifo = format!(
            "StarDict's dict ifo file\nversion=2.4.2\nbookname=Test {stem}\nwordcount={}\nidxfilesize={}\n",
            sorted.len(),
            idx.len()
        );
        if let Some(t) = same_type {
            ifo.push_str(&format!("sametypesequence={t}\n"));
        }
        std::fs::write(dir.join(format!("{stem}.ifo")), ifo).unwrap();
        std::fs::write(dir.join(format!("{stem}.idx")), idx).unwrap();
        if dz {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            gz.write_all(&data).unwrap();
            std::fs::write(dir.join(format!("{stem}.dict.dz")), gz.finish().unwrap()).unwrap();
        } else {
            std::fs::write(dir.join(format!("{stem}.dict")), data).unwrap();
        }
    }

    fn temp(name: &str) -> launch_core::test_support::TempDir {
        launch_core::test_support::TempDir::new(&format!("stardict-{name}"))
    }

    #[test]
    fn looks_up_plain_text_case_insensitively_from_dictzip() {
        let tmp = temp("plain");
        let dir = tmp.0.clone();
        write_dict(
            &dir,
            "dictd_www.dict.org_wn",
            Some("m"),
            &[
                ("apple", b"noun the round fruit of a tree".to_vec()),
                (
                    "Serendipity",
                    b"noun the occurrence of events by chance in a happy way".to_vec(),
                ),
                ("zebra", b"noun an African wild horse".to_vec()),
            ],
            true,
        );
        let dicts = load_all(std::slice::from_ref(&dir));
        assert_eq!(dicts.len(), 1);
        assert_eq!(dicts[0].name, "Test dictd_www.dict.org_wn");
        assert_eq!(
            dicts[0].define("serendipity").as_deref(),
            Some("noun the occurrence of events by chance in a happy way")
        );
        assert_eq!(
            dicts[0].define("  Apple ").as_deref(),
            Some("noun the round fruit of a tree")
        );
        assert_eq!(dicts[0].define("banana"), None);
    }

    /// A real dictzip file: chunks of `chunk_len` bytes, each ended with a full flush, sizes in
    /// the gzip `RA` extra field, plus a file name in the header.
    fn dictzip(data: &[u8], chunk_len: usize) -> Vec<u8> {
        let mut deflate = flate2::Compress::new(flate2::Compression::default(), false);
        let chunks: Vec<&[u8]> = data.chunks(chunk_len).collect();
        let mut body = Vec::new();
        let mut sizes = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            let flush = if i + 1 == chunks.len() {
                flate2::FlushCompress::Finish
            } else {
                flate2::FlushCompress::Full
            };
            let mut out = Vec::with_capacity(chunk.len() * 2 + 64);
            deflate.compress_vec(chunk, &mut out, flush).unwrap();
            sizes.push(out.len() as u16);
            body.extend(out);
        }
        let mut ra = Vec::new();
        for v in [1u16, chunk_len as u16, sizes.len() as u16] {
            ra.extend(v.to_le_bytes());
        }
        for size in &sizes {
            ra.extend(size.to_le_bytes());
        }
        let mut extra = b"RA".to_vec();
        extra.extend((ra.len() as u16).to_le_bytes());
        extra.extend(ra);
        let mut file = vec![0x1f, 0x8b, 8, 0x04 | 0x08, 0, 0, 0, 0, 0, 3];
        file.extend((extra.len() as u16).to_le_bytes());
        file.extend(extra);
        file.extend(b"words.dict\0");
        file.extend(body);
        file.extend([0u8; 8]);
        file
    }

    #[test]
    fn reads_only_the_needed_dictzip_chunks() {
        let tmp = temp("dictzip");
        let dir = tmp.0.clone();
        let words = [
            ("alpha", "first letter of the Greek alphabet"),
            ("beta", "second letter, spanning a chunk boundary here"),
            ("gamma", "third letter"),
        ];
        write_dict(
            &dir,
            "greek",
            Some("m"),
            &words
                .iter()
                .map(|(w, d)| (*w, d.as_bytes().to_vec()))
                .collect::<Vec<_>>(),
            false,
        );
        // Swap the plain `.dict` for a chunked dictzip of the same bytes.
        let plain = std::fs::read(dir.join("greek.dict")).unwrap();
        std::fs::remove_file(dir.join("greek.dict")).unwrap();
        std::fs::write(dir.join("greek.dict.dz"), dictzip(&plain, 16)).unwrap();
        let dict = Dictionary::open(&dir.join("greek.ifo")).expect("opens");
        assert!(matches!(dict.body, Body::Dictzip(_)));
        for (word, def) in words {
            assert_eq!(dict.define(&word.to_uppercase()).as_deref(), Some(def));
        }
        assert_eq!(dict.define("delta"), None);
    }

    #[test]
    fn strips_html_and_reads_typed_fields() {
        let tmp = temp("typed");
        let dir = tmp.0.clone();
        let mut typed =
            b"h<b>ephemeral</b><br>adjective lasting a very short time &amp; fleeting".to_vec();
        typed.push(0);
        typed.extend_from_slice(b"W");
        typed.extend_from_slice(&3u32.to_be_bytes());
        typed.extend_from_slice(b"wav");
        write_dict(
            &dir.join("sub"),
            "html",
            None,
            &[("ephemeral", typed)],
            false,
        );
        let dicts = load_all(std::slice::from_ref(&dir));
        assert_eq!(
            dicts[0].define("ephemeral").as_deref(),
            Some("ephemeral\nadjective lasting a very short time & fleeting")
        );
    }

    #[test]
    fn wordnet_entries_become_parseable_text() {
        let single =
            "serendipity\n     n : good luck in making unexpected and fortunate discoveries";
        assert_eq!(
            wordnet_to_plain(single).as_deref(),
            Some("noun good luck in making unexpected and fortunate discoveries.")
        );
        let multi = "run\n     n 1: a score in baseball made by a runner touching all four bases\n          safely; \"the Yankees scored 3 runs\"; \"their first tally\" [syn: {tally}]\n     2: the act of testifying\n     v 1: move fast by using one's feet\n     2: flee; take to one's heels";
        assert_eq!(
            wordnet_to_plain(multi).as_deref(),
            Some(
                "noun 1 a score in baseball made by a runner touching all four bases safely: the Yankees scored 3 runs | their first tally. 2 the act of testifying. verb 1 move fast by using one's feet. 2 flee; take to one's heels."
            )
        );
        let entry =
            crate::dictionary::Entry::parse(&wordnet_to_plain(multi).unwrap(), "run").unwrap();
        assert_eq!(entry.parts.len(), 2);
        assert_eq!(entry.parts[0].name, "noun");
        assert_eq!(entry.parts[0].senses.len(), 2);
        assert_eq!(
            entry.parts[0].senses[0].examples,
            ["the Yankees scored 3 runs", "their first tally"]
        );
        assert_eq!(entry.parts[1].name, "verb");
        assert_eq!(wordnet_to_plain("<b>html</b> text"), None);
    }

    /// Manual check against the machine's real dictionaries:
    /// `cargo test -p launch-search installed_dictionaries -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn installed_dictionaries() {
        let dicts = load_all(&dictionary_dirs());
        for d in &dicts {
            println!("{}: {} words", d.name, d.index.len());
        }
        let raw = installed_lookup("serendipity");
        println!("raw: {raw:?}");
        let entry = raw.and_then(|r| crate::dictionary::Entry::parse(&r, "serendipity"));
        println!("entry: {entry:#?}");
    }

    #[test]
    fn rejects_files_that_are_not_stardict() {
        let tmp = temp("bad");
        let dir = tmp.0.clone();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.ifo"), "not a dictionary").unwrap();
        assert!(load_all(std::slice::from_ref(&dir)).is_empty());
    }

    #[test]
    fn parsed_entries_feed_the_answer_card_parser() {
        let entry = crate::dictionary::Entry::parse(
            "serendipity noun the occurrence of events by chance in a happy way",
            "serendipity",
        )
        .unwrap();
        assert_eq!(entry.headword, "serendipity");
        assert!(entry.first_sense().is_some());
    }
}
