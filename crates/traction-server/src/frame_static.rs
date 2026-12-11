//! The static and duplicate Frame check (Step 5c, red-team attack 3): a forked
//! daemon can sign a perfectly consistent chain and still ship blank, black
//! or frozen screens. This is a pure function over verified Frame pixels,
//! computed in memory at `complete`: decoded pixels are summarised into counts
//! and dropped. Nothing but the counts of [`FrameStatic`] leaves this module.
//!
//! - **Near-uniform**: the luma standard deviation of the whole image is at or
//!   below `[heuristic] static_frame_max_luma_stddev`.
//! - **Duplicate**: the decoded pixels are identical to an earlier Frame's. The
//!   `frame_hash` is salted per Frame, so it never repeats for a fresh
//!   capture; a repeated `frame_hash` (the same record shipped twice) is a
//!   duplicate too.

use std::collections::HashSet;
use std::io::Cursor;

use image_webp::WebPDecoder;
use sha2::{Digest, Sha256};

use crate::decision::FrameStatic;
use crate::transcode::MAX_SOURCE_PIXELS;

/// One verified Frame as the check sees it: its signed hash and its WebP.
pub struct VerifiedFrame<'a> {
    pub frame_hash: &'a str,
    pub webp: &'a [u8],
}

/// Luma standard deviation (0..=255 scale) of RGB or RGBA pixels, in integer
/// maths. `None` for no pixels.
pub fn luma_stddev(pixels: &[u8], channels: usize) -> Option<f64> {
    let (mut n, mut sum, mut sum_sq) = (0u64, 0u64, 0u64);
    for px in pixels.chunks_exact(channels) {
        let luma = (u64::from(px[0]) * 77 + u64::from(px[1]) * 150 + u64::from(px[2]) * 29) >> 8;
        n += 1;
        sum += luma;
        sum_sq += luma * luma;
    }
    if n == 0 {
        return None;
    }
    let mean = sum as f64 / n as f64;
    Some((sum_sq as f64 / n as f64 - mean * mean).max(0.0).sqrt())
}

fn decoder(webp: &[u8]) -> Option<(WebPDecoder<Cursor<&[u8]>>, u64)> {
    let decoder = WebPDecoder::new(Cursor::new(webp)).ok()?;
    let (width, height) = decoder.dimensions();
    let cost = u64::from(width) * u64::from(height);
    (!decoder.is_animated() && (1..=MAX_SOURCE_PIXELS).contains(&cost)).then_some((decoder, cost))
}

fn decode(decoder: &mut WebPDecoder<Cursor<&[u8]>>) -> Option<Vec<u8>> {
    let mut pixels = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut pixels).ok()?;
    Some(pixels)
}

pub(crate) fn decodes(webp: &[u8]) -> bool {
    decoder(webp)
        .and_then(|(mut decoder, _)| decode(&mut decoder))
        .is_some()
}

/// Counts the near-uniform and duplicate Frames of `frames`. A Frame that does
/// not decode, is animated or oversize is counted in `skipped_frames` and in
/// `undecodable_frames` (a verified Frame the check cannot see: Yellow
/// `frame_check_failed`); one over the pixel budget only in `skipped_frames`.
///
/// The work is bounded: each Frame's header pixels are charged to
/// `pixel_budget` before it is decoded, and a Frame that would overspend it
/// is skipped (counted in `skipped_frames`) while later, smaller Frames are
/// still checked. The shares are then measured over the Frames
/// actually checked (`checked_frames`), so a bundle of thousands of huge
/// Frames can never make this a CPU or memory bomb.
pub fn check(frames: &[VerifiedFrame<'_>], max_luma_stddev: f64, pixel_budget: u64) -> FrameStatic {
    let mut spent = 0u64;
    let mut out = FrameStatic::default();
    let mut seen_pixels: HashSet<[u8; 32]> = HashSet::new();
    let mut seen_hashes: HashSet<&str> = HashSet::new();
    for frame in frames {
        let Some((mut decoder, cost)) = decoder(frame.webp) else {
            out.skipped_frames += 1;
            out.undecodable_frames += 1;
            continue;
        };
        // Skip, never stop: one oversize legal Frame early in the sample must
        // not hide the blank Frames after it (header parsing is cheap).
        if spent.saturating_add(cost) > pixel_budget {
            out.skipped_frames += 1;
            continue;
        }
        spent += cost;
        let channels = if decoder.has_alpha() { 4 } else { 3 };
        let Some(pixels) = decode(&mut decoder) else {
            out.skipped_frames += 1;
            out.undecodable_frames += 1;
            continue;
        };
        out.checked_frames += 1;
        let uniform = luma_stddev(&pixels, channels).is_some_and(|s| s <= max_luma_stddev);
        let digest: [u8; 32] = Sha256::digest(&pixels).into();
        let duplicate = !seen_pixels.insert(digest) | !seen_hashes.insert(frame.frame_hash);
        out.uniform_frames += u32::from(uniform);
        out.duplicate_frames += u32::from(duplicate);
        out.static_frames += u32::from(uniform || duplicate);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUDGET: u64 = 100_000_000;
    const FIXTURE: &[u8] = include_bytes!("../tests/data/frames/normal_1280x800.webp");

    #[test]
    fn a_flat_image_has_no_spread_and_a_busy_one_does() {
        let flat = [0x20u8, 0x20, 0x20].repeat(64);
        assert_eq!(luma_stddev(&flat, 3), Some(0.0));
        let busy: Vec<u8> = (0..64u8).flat_map(|i| [i * 4, i * 3, i * 2]).collect();
        assert!(luma_stddev(&busy, 3).unwrap() > 20.0);
        assert_eq!(luma_stddev(&[], 3), None);
    }

    #[test]
    fn a_real_screenshot_is_static_only_when_repeated() {
        let frame = |hash| VerifiedFrame {
            frame_hash: hash,
            webp: FIXTURE,
        };
        let one = check(&[frame("a")], 2.0, BUDGET);
        assert_eq!((one.checked_frames, one.static_frames), (1, 0));
        let twice = check(&[frame("a"), frame("b")], 2.0, BUDGET);
        assert_eq!(
            (
                twice.checked_frames,
                twice.duplicate_frames,
                twice.static_frames
            ),
            (2, 1, 1)
        );
        // The same signed hash twice is a duplicate even with other pixels.
        let same_hash = check(&[frame("a"), frame("a")], 2.0, BUDGET);
        assert_eq!(same_hash.duplicate_frames, 1);
    }

    #[test]
    fn garbage_bytes_are_skipped_not_counted() {
        let out = check(
            &[VerifiedFrame {
                frame_hash: "a",
                webp: b"not a webp",
            }],
            2.0,
            BUDGET,
        );
        assert_eq!(
            out,
            FrameStatic {
                skipped_frames: 1,
                undecodable_frames: 1,
                ..FrameStatic::default()
            }
        );
    }

    #[test]
    fn budget_skips_are_not_undecodable_frames() {
        let out = check(
            &[VerifiedFrame {
                frame_hash: "a",
                webp: FIXTURE,
            }],
            2.0,
            1000,
        );
        assert_eq!((out.skipped_frames, out.undecodable_frames), (1, 0));
    }

    fn blank_webp(side: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image_webp::WebPEncoder::new(&mut out)
            .encode(
                &vec![0x30u8; (side * side * 3) as usize],
                side,
                side,
                image_webp::ColorType::Rgb8,
            )
            .unwrap();
        out
    }

    #[test]
    fn an_oversize_frame_first_does_not_hide_later_blank_frames() {
        let blank = blank_webp(64);
        let hashes: Vec<String> = (0..5).map(|i| format!("b{i}")).collect();
        let mut frames = vec![VerifiedFrame {
            frame_hash: "big",
            webp: FIXTURE,
        }];
        frames.extend(hashes.iter().map(|h| VerifiedFrame {
            frame_hash: h,
            webp: &blank,
        }));
        // The 1280x800 Frame overspends the budget; the blanks still count.
        let out = check(&frames, 2.0, 100_000);
        assert_eq!(out.skipped_frames, 1);
        assert_eq!((out.checked_frames, out.static_frames), (5, 5));
    }

    #[test]
    fn the_pixel_budget_bounds_how_many_frames_are_decoded() {
        let hashes: Vec<String> = (0..50).map(|i| format!("h{i}")).collect();
        let frames: Vec<VerifiedFrame<'_>> = hashes
            .iter()
            .map(|h| VerifiedFrame {
                frame_hash: h,
                webp: FIXTURE,
            })
            .collect();
        // 1280x800 each: a budget of 3.5 frames decodes exactly 3.
        let out = check(&frames, 2.0, 1280 * 800 * 7 / 2);
        assert_eq!(out.checked_frames, 3);
        // The shares cover only the checked Frames: 2 duplicates of the first.
        assert_eq!((out.duplicate_frames, out.static_frames), (2, 2));
        assert_eq!(check(&frames, 2.0, 0).checked_frames, 0);
    }
}
