//! The `.traction-bundle` archive (Step 3c, spec Q12, deviation 1): a zstd
//! stream holding a tar of exactly
//!
//! ```text
//! bundle.json                    canonical JSON, bundle_schema 2
//! frames/<frame_id>.webp         per unredacted Frame
//! frames/<frame_id>.salt         per unredacted Frame
//! ```
//!
//! Reading is hostile-input code shared by the `verify` CLI and the server
//! (rule 5). The tar layer is a strict ustar subset written here, not a
//! general tar reader: only regular files, only the names above (the id
//! grammar checked), no links, directories, PAX/GNU extension headers,
//! prefixes, absolute paths, `..` or duplicates. Decompression stops at
//! [`ArchiveLimits::max_decompressed_bytes`] and the entry count at
//! [`ArchiveLimits::max_entries`]. Anything else is `malformed_bundle`.

use std::collections::BTreeMap;
use std::io::Read;

use super::parse_frame_id;

/// The largest bundle the server accepts (`[blob] max_bytes` default) and
/// the CLI's default input cap.
pub const MAX_BUNDLE_BYTES: u64 = 64 * 1024 * 1024;

/// Decompressed bytes allowed per compressed byte cap: an archive of at
/// most `max_bytes` may decompress to at most `max_bytes ×` this. WebP
/// Frames do not compress, and `bundle.json` compresses about 5–10×, so a
/// real archive stays far below it; a zstd bomb is cut off at it.
pub const ARCHIVE_DECOMPRESSION_FACTOR: u64 = 4;

/// Tar entries allowed: `bundle.json` plus two files for up to 16 384
/// unredacted Frames (≈ 250 MB of WebP at the ~15 KB the capture targets,
/// already more than [`MAX_BUNDLE_BYTES`] allows).
pub const ARCHIVE_MAX_ENTRIES: usize = 1 + 2 * 16_384;

/// The largest zstd window a decoder will allocate for (8 MiB; the writer
/// uses far less).
const MAX_ZSTD_WINDOW: u64 = 8 * 1024 * 1024;

/// zstd frame magic (`28 b5 2f fd`, little-endian `0xFD2FB528`).
pub const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

const BLOCK: usize = 512;

/// The caps applied while opening an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    pub max_decompressed_bytes: u64,
    pub max_entries: usize,
}

impl ArchiveLimits {
    /// The caps for archives of at most `max_bytes` compressed bytes.
    pub fn for_blob_max(max_bytes: u64) -> Self {
        Self {
            max_decompressed_bytes: max_bytes.saturating_mul(ARCHIVE_DECOMPRESSION_FACTOR),
            max_entries: ARCHIVE_MAX_ENTRIES,
        }
    }
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self::for_blob_max(MAX_BUNDLE_BYTES)
    }
}

/// One Frame's files as found in an archive (either may be missing).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameFiles {
    pub webp: Option<Vec<u8>>,
    pub salt: Option<Vec<u8>>,
}

/// An archive split into its `bundle.json` bytes and Frame files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveContents {
    pub bundle_json: Vec<u8>,
    /// `frame_id` -> its files.
    pub frames: BTreeMap<String, FrameFiles>,
}

/// The archive is not one this format allows (`malformed_bundle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MalformedArchive;

/// Whether `bytes` start like a zstd archive (rather than bare JSON).
pub fn is_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(&ZSTD_MAGIC)
}

/// One file to write into an archive.
pub struct ArchiveFile<'a> {
    pub name: String,
    pub bytes: &'a [u8],
}

/// Writes `bundle.json` and each unredacted Frame's `(frame_id, webp, salt)`
/// as a zstd-compressed ustar stream. Deterministic: fixed modes, times and
/// owners, files in the order given.
pub fn write_archive(bundle_json: &[u8], frames: &[(String, Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut files = vec![ArchiveFile {
        name: "bundle.json".to_owned(),
        bytes: bundle_json,
    }];
    for (id, webp, salt) in frames {
        files.push(ArchiveFile {
            name: format!("frames/{id}.webp"),
            bytes: webp,
        });
        files.push(ArchiveFile {
            name: format!("frames/{id}.salt"),
            bytes: salt,
        });
    }
    compress(&tar(&files))
}

/// The raw (uncompressed) tar of `files`. Public for red-team tests that
/// craft hostile archives; names are written as given.
#[doc(hidden)]
pub fn tar(files: &[ArchiveFile<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for file in files {
        out.extend_from_slice(&header(&file.name, file.bytes.len() as u64, b'0', ""));
        out.extend_from_slice(file.bytes);
        out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    out
}

/// One ustar header block. Public for red-team tests (links, other types).
#[doc(hidden)]
pub fn header(name: &str, size: u64, typeflag: u8, linkname: &str) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    let put = |h: &mut [u8; BLOCK], at: usize, bytes: &[u8]| {
        h[at..at + bytes.len()].copy_from_slice(bytes);
    };
    put(&mut h, 0, &name.as_bytes()[..name.len().min(100)]);
    put(&mut h, 100, b"0000644\0");
    put(&mut h, 108, b"0000000\0");
    put(&mut h, 116, b"0000000\0");
    put(&mut h, 124, format!("{size:011o}\0").as_bytes());
    put(&mut h, 136, b"00000000000\0");
    h[156] = typeflag;
    put(&mut h, 157, &linkname.as_bytes()[..linkname.len().min(100)]);
    put(&mut h, 257, b"ustar\0");
    put(&mut h, 263, b"00");
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    put(&mut h, 148, format!("{sum:06o}\0 ").as_bytes());
    h
}

/// zstd-compresses `bytes` (one frame). Public for red-team tests.
#[doc(hidden)]
pub fn compress(bytes: &[u8]) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(bytes, ruzstd::encoding::CompressionLevel::Fastest)
}

/// A valid zstd frame of `total` zero bytes made of RLE blocks (4 bytes per
/// 128 KiB): a decompression bomb for red-team tests.
#[doc(hidden)]
pub fn zstd_rle_bomb(total: u64) -> Vec<u8> {
    const MAX_BLOCK: u64 = 128 * 1024;
    // Magic, no checksum or content size, a 1 MiB window.
    let mut out = ZSTD_MAGIC.to_vec();
    out.extend_from_slice(&[0x00, 0x50]);
    let mut left = total;
    while left > 0 {
        let size = left.min(MAX_BLOCK);
        left -= size;
        let header = (size << 3) | (1 << 1) | u64::from(left == 0);
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.push(0);
    }
    out
}

/// Decompresses one zstd frame, refusing more than `limit` bytes of output
/// and any trailing bytes (the raw tar stream; Gate 2 scans it).
pub fn decompress(bytes: &[u8], limit: u64) -> Result<Vec<u8>, MalformedArchive> {
    let mut input = bytes;
    let mut decoder =
        ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&mut input, MAX_ZSTD_WINDOW)
            .map_err(|_| MalformedArchive)?;
    let mut out = Vec::new();
    (&mut decoder)
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|_| MalformedArchive)?;
    drop(decoder);
    if out.len() as u64 > limit || !input.is_empty() {
        return Err(MalformedArchive);
    }
    Ok(out)
}

fn octal(field: &[u8]) -> Option<u64> {
    let end = field
        .iter()
        .position(|&b| b == 0 || b == b' ')
        .unwrap_or(field.len());
    let digits = &field[..end];
    if digits.is_empty() || field[end..].iter().any(|&b| b != 0 && b != b' ') {
        return None;
    }
    digits.iter().try_fold(0u64, |acc, &b| match b {
        b'0'..=b'7' => acc.checked_mul(8)?.checked_add(u64::from(b - b'0')),
        _ => None,
    })
}

fn c_string(field: &[u8]) -> Option<&str> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    if field[end..].iter().any(|&b| b != 0) {
        return None;
    }
    std::str::from_utf8(&field[..end]).ok()
}

/// What an allowed entry name stands for.
enum Name {
    Bundle,
    Webp(String),
    Salt(String),
}

fn classify(name: &str) -> Option<Name> {
    if name == "bundle.json" {
        return Some(Name::Bundle);
    }
    let rest = name.strip_prefix("frames/")?;
    let (id, ext) = rest.rsplit_once('.')?;
    parse_frame_id(id)?;
    match ext {
        "webp" => Some(Name::Webp(id.to_owned())),
        "salt" => Some(Name::Salt(id.to_owned())),
        _ => None,
    }
}

/// Opens an archive under `limits`.
pub fn read_archive(
    bytes: &[u8],
    limits: &ArchiveLimits,
) -> Result<ArchiveContents, MalformedArchive> {
    if !is_archive(bytes) {
        return Err(MalformedArchive);
    }
    let tar = decompress(bytes, limits.max_decompressed_bytes)?;
    let mut bundle_json = None;
    let mut frames: BTreeMap<String, FrameFiles> = BTreeMap::new();
    let mut entries = 0usize;
    let mut at = 0usize;
    loop {
        let h = tar.get(at..at + BLOCK).ok_or(MalformedArchive)?;
        if h.iter().all(|&b| b == 0) {
            // End of archive: only zero padding may follow.
            if tar[at..].iter().any(|&b| b != 0) {
                return Err(MalformedArchive);
            }
            break;
        }
        entries += 1;
        if entries > limits.max_entries {
            return Err(MalformedArchive);
        }
        let stored = octal(&h[148..156]).ok_or(MalformedArchive)?;
        let sum: u64 = h
            .iter()
            .enumerate()
            .map(|(i, &b)| u64::from(if (148..156).contains(&i) { b' ' } else { b }))
            .sum();
        let magic_ok = &h[257..263] == b"ustar\0" && &h[263..265] == b"00";
        let regular = matches!(h[156], b'0' | 0);
        if stored != sum
            || !magic_ok
            || !regular
            || h[157..257].iter().any(|&b| b != 0)
            || h[345..500].iter().any(|&b| b != 0)
        {
            return Err(MalformedArchive);
        }
        let name = c_string(&h[0..100]).ok_or(MalformedArchive)?;
        let size = usize::try_from(octal(&h[124..136]).ok_or(MalformedArchive)?)
            .map_err(|_| MalformedArchive)?;
        let start = at + BLOCK;
        let body = tar
            .get(start..start.checked_add(size).ok_or(MalformedArchive)?)
            .ok_or(MalformedArchive)?
            .to_vec();
        at = start + size.div_ceil(BLOCK) * BLOCK;
        let slot = match classify(name).ok_or(MalformedArchive)? {
            Name::Bundle => &mut bundle_json,
            Name::Webp(id) => &mut frames.entry(id).or_default().webp,
            Name::Salt(id) => &mut frames.entry(id).or_default().salt,
        };
        if slot.replace(body).is_some() {
            return Err(MalformedArchive);
        }
    }
    Ok(ArchiveContents {
        bundle_json: bundle_json.ok_or(MalformedArchive)?,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames() -> Vec<(String, Vec<u8>, Vec<u8>)> {
        vec![("10-00".into(), b"RIFFwebp".to_vec(), vec![7; 16])]
    }

    #[test]
    fn an_archive_round_trips() {
        let bytes = write_archive(b"{}", &frames());
        assert!(is_archive(&bytes));
        let opened = read_archive(&bytes, &ArchiveLimits::default()).unwrap();
        assert_eq!(opened.bundle_json, b"{}");
        let files = &opened.frames["10-00"];
        assert_eq!(files.webp.as_deref(), Some(&b"RIFFwebp"[..]));
        assert_eq!(files.salt.as_deref(), Some(&[7u8; 16][..]));
    }

    fn open_tar(raw: Vec<u8>) -> Result<ArchiveContents, MalformedArchive> {
        read_archive(&compress(&raw), &ArchiveLimits::default())
    }

    fn one(name: &str, typeflag: u8, link: &str) -> Vec<u8> {
        let mut raw = tar(&[ArchiveFile {
            name: "bundle.json".into(),
            bytes: b"{}",
        }]);
        raw.truncate(raw.len() - 2 * BLOCK);
        raw.extend_from_slice(&header(name, 0, typeflag, link));
        raw.resize(raw.len() + 2 * BLOCK, 0);
        raw
    }

    #[test]
    fn only_allowlisted_regular_files_are_read() {
        assert!(open_tar(one("frames/10-00.webp", b'0', "")).is_ok());
        for (name, flag, link) in [
            ("frames/10-00.webp", b'2', "/etc/passwd"),
            ("frames/10-00.webp", b'1', "bundle.json"),
            ("frames/", b'5', ""),
            ("frames/10-00.webp", b'x', ""),
            ("../frames/10-00.webp", b'0', ""),
            ("/bundle.json", b'0', ""),
            ("frames/../bundle.json", b'0', ""),
            ("./bundle.json", b'0', ""),
            ("frames/10-0.webp", b'0', ""),
            ("frames/10-00.png", b'0', ""),
            ("frames/10-00.webp.salt", b'0', ""),
            ("frames/sub/10-00.webp", b'0', ""),
            ("bundle.json", b'0', ""),
        ] {
            assert_eq!(
                open_tar(one(name, flag, link)),
                Err(MalformedArchive),
                "{name}"
            );
        }
    }

    #[test]
    fn caps_and_trailing_bytes_are_enforced() {
        let raw = tar(&[ArchiveFile {
            name: "bundle.json".into(),
            bytes: &[b' '; 4096],
        }]);
        let packed = compress(&raw);
        let tight = ArchiveLimits {
            max_decompressed_bytes: raw.len() as u64 - 1,
            max_entries: 10,
        };
        assert_eq!(read_archive(&packed, &tight), Err(MalformedArchive));
        let no_entries = ArchiveLimits {
            max_decompressed_bytes: 1 << 20,
            max_entries: 0,
        };
        assert_eq!(read_archive(&packed, &no_entries), Err(MalformedArchive));
        let mut trailing = packed.clone();
        trailing.extend_from_slice(&packed);
        assert_eq!(
            read_archive(&trailing, &ArchiveLimits::default()),
            Err(MalformedArchive)
        );
        let mut junk = raw.clone();
        junk.push(1);
        assert_eq!(open_tar(junk), Err(MalformedArchive));
        assert_eq!(
            read_archive(b"{\"manifest\":1}", &ArchiveLimits::default()),
            Err(MalformedArchive)
        );
    }

    #[test]
    fn the_rle_bomb_is_valid_zstd_and_stops_at_the_cap() {
        let small = zstd_rle_bomb(300 * 1024);
        assert_eq!(decompress(&small, 1 << 20).unwrap(), vec![0u8; 300 * 1024]);
        assert_eq!(decompress(&small, 300 * 1024 - 1), Err(MalformedArchive));
    }

    #[test]
    fn a_bad_checksum_is_refused() {
        let mut raw = tar(&[ArchiveFile {
            name: "bundle.json".into(),
            bytes: b"{}",
        }]);
        raw[0] = b'B';
        assert_eq!(open_tar(raw), Err(MalformedArchive));
    }
}
