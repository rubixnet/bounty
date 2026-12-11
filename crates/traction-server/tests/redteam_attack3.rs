//! Seam: Step 5 red-team attack 3, a forked daemon forging `hid_valid` with
//! static or blank Frames, against the live stack (spec 5c). The fork is a
//! real daemon build with its own valid key and no CI build statement: its
//! chain is self-consistently signed, so the chain and Anchor checks pass and
//! only the soft provenance, the Capture Nonce schedule and the static Frame
//! check can catch it. Every case reads the reviewer's first-paint markup.
//!
//! Linux CI (Postgres, ADR 0006); set `TRACTION_TEST_DATABASE_URL` to run.

mod common;

use std::path::Path;
use std::time::Duration;

use common::review_fixtures::*;
use common::*;

/// Windows (2 minute indexes from `t0`) that hold one Frame each.
const FRAME_WINDOWS: [u64; 8] = [3, 20, 41, 60, 80, 100, 110, 115];

/// What the forked daemon puts on the screen it claims to have captured.
#[derive(Clone, Copy)]
enum Screen {
    /// One flat colour (blank or black).
    Blank,
    /// A single real screenshot, captured again and again.
    Frozen,
}

fn forge_frames(dir: &Path, t0: u64, screen: Screen) {
    traction_daemon::enable_visual_proof(dir).unwrap();
    let key = traction_daemon::VaultKey::load(dir).unwrap().unwrap();
    let fixture: &[u8] = include_bytes!("data/frames/normal_1280x800.webp");
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(fixture)).unwrap();
    let (width, height) = decoder.dimensions();
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut rgb = vec![0u8; decoder.output_buffer_size().unwrap()];
    decoder.read_image(&mut rgb).unwrap();
    for (i, &w) in FRAME_WINDOWS.iter().enumerate() {
        let at = t0 + w * WINDOW + 30_000;
        let pixels: Vec<u8> = match screen {
            Screen::Blank => [0x20, 0x20, 0x20, 0xFF].repeat(width as usize * height as usize),
            Screen::Frozen => rgb
                .chunks_exact(channels)
                .flat_map(|p| [p[2], p[1], p[0], 0xFF])
                .collect(),
        };
        let image = traction_daemon::Bgra {
            width,
            height,
            pixels,
        };
        let report = traction_daemon::store_frame(
            dir,
            &key,
            &image,
            None,
            at,
            traction_daemon::DEFAULT_WEBP_QUALITY,
        );
        let traction_daemon::ChildReport::Written {
            frame_id,
            frame_hash,
            width,
            height,
            ..
        } = report
        else {
            panic!("{report:?}");
        };
        // The fork claims scheduled captures on a nonce schedule it cannot
        // reproduce: the nonce was never issued to it.
        assert!(
            traction_daemon::record_frame(
                dir,
                traction_daemon::FrameRecordWrite {
                    record: traction_core::FrameRecord {
                        frame_id: frame_id.clone(),
                        frame_hash,
                        captured_at_ms: at,
                        trigger: traction_core::FrameTrigger::Scheduled,
                        scheduled_at_ms: Some(at - 10_000),
                        nonce_id: Some(format!("forged-nonce-{i}")),
                    },
                    width,
                    height,
                    vault_file: traction_daemon::frame_path(dir, &frame_id),
                },
            )
            .unwrap()
        );
    }
}

fn blank(dir: &Path, t0: u64) {
    seed_project_a(dir, t0);
    forge_frames(dir, t0, Screen::Blank);
}

fn frozen(dir: &Path, t0: u64) {
    seed_project_a(dir, t0);
    forge_frames(dir, t0, Screen::Frozen);
}

fn legitimate(dir: &Path, t0: u64) {
    seed_project_a(dir, t0);
    seed_frames(dir, t0, &FRAME_WINDOWS);
}

const UNDECODABLE_WEBP: &[u8] = b"RIFF\x10\x00\x00\x00WEBPVP8 not a decodable bitstream";
const UNDECODABLE_SALT: [u8; traction_core::FRAME_SALT_LEN] = [0x5a; traction_core::FRAME_SALT_LEN];

/// A fork that ships legitimate Frames plus one whose bytes are not a WebP at
/// all but whose salted `frame_hash` is correct, so the bundle verifies and
/// only the server-side decode can notice. Without a pin for it, a Frame that
/// breaks (or panics) the decoder would be a free way to hide a blank screen.
fn undecodable(dir: &Path, t0: u64) {
    seed_project_a(dir, t0);
    seed_frames(dir, t0, &FRAME_WINDOWS);
    let key = traction_daemon::VaultKey::load(dir).unwrap().unwrap();
    let at = t0 + FRAME_WINDOWS[0] * WINDOW + 50_000;
    let webp = UNDECODABLE_WEBP;
    let salt = UNDECODABLE_SALT;
    let hash = traction_core::frame_hash(webp, &salt);
    let frame_id = traction_core::frame_id(at, 0).unwrap();
    traction_daemon::write_frame(dir, &key, &frame_id, &hash, &salt, webp).unwrap();
    assert!(
        traction_daemon::record_frame(
            dir,
            traction_daemon::FrameRecordWrite {
                record: traction_core::FrameRecord {
                    frame_id: frame_id.clone(),
                    frame_hash: traction_core::frame_hash_hex(webp, &salt),
                    captured_at_ms: at,
                    trigger: traction_core::FrameTrigger::ToolFail,
                    scheduled_at_ms: None,
                    nonce_id: None,
                },
                width: 1280,
                height: 800,
                vault_file: traction_daemon::frame_path(dir, &frame_id),
            },
        )
        .unwrap()
    );
}

struct Submitted {
    stack: Stack,
    bundle: String,
    cookie: String,
}

async fn submit_forged(seed: fn(&Path, u64)) -> Option<Submitted> {
    let url = database_url()?;
    let stack = stack(&url, Some(48 * 60 * MIN)).await;
    let t0 = (now_ms() - (HOURS * 60 + 10) * MIN) / WINDOW * WINDOW;
    let synced = sync_project(
        &stack.server,
        PROJECT_A,
        t0,
        Duration::from_secs(24 * 3600),
        seed,
    )
    .await;
    let bundle = submit_synced(&stack.server, &synced).await;
    let cookie = reviewer_cookie(&stack.server).await;
    Some(Submitted {
        stack,
        bundle,
        cookie,
    })
}

impl Submitted {
    async fn page(&self) -> String {
        let reply = http(
            "GET",
            format!(
                "{}/review/submissions/{}",
                self.stack.server.base, self.bundle
            ),
            None,
            vec![("cookie", self.cookie.clone())],
            None,
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.body
    }

    async fn triage(&self) -> (String, Option<String>, Vec<String>) {
        sqlx::query_as("SELECT colour, failure, reasons FROM triage_decisions WHERE bundle_id = $1")
            .bind(&self.bundle)
            .fetch_one(&self.stack.server.pool)
            .await
            .unwrap()
    }
}

/// The markup of the pin carrying `code` in the first-paint list, if any.
fn pin_with<'a>(page: &'a str, code: &str) -> Option<&'a str> {
    let list = &page[page.find("<ol id=\"pin-list\">")?..];
    let list = &list[..list.find("</ol>")?];
    list.split("<li class=\"pin ")
        .skip(1)
        .find(|pin| pin.contains(&format!("<code class=\"reason\">{code}</code>")))
}

/// A forked daemon's submission: valid chain, Yellow, and the three soft
/// signals on the first paint.
async fn assert_forgery_caught(s: &Submitted, static_rank: usize) {
    let (colour, failure, reasons) = s.triage().await;
    assert_eq!(failure, None, "the forged chain verifies: {reasons:?}");
    assert_eq!(colour, "yellow", "{reasons:?}");
    for code in ["self_built", "frame_timing_mismatch", "static_frames"] {
        assert!(reasons.contains(&code.to_owned()), "{code} in {reasons:?}");
    }
    let page = s.page().await;
    assert_rendered_pin(
        &page,
        static_rank,
        "static_frames",
        "static_frames",
        "yellow",
    );
    assert_rendered_pin(
        &page,
        3 - static_rank,
        "engine_reason",
        "frame_timing_mismatch",
        "yellow",
    );
    let pin = pin_with(&page, "self_built").expect("self-built pin");
    assert!(
        pin.contains("<span class=\"kind\">engine_reason</span>"),
        "{pin}"
    );
    assert!(!page.contains("pin-red"), "{page}");
}

#[tokio::test]
async fn attack3_blank_frames_from_a_forked_daemon_are_a_static_frames_pin() {
    let Some(s) = submit_forged(blank).await else {
        return;
    };
    assert_forgery_caught(&s, 1).await;
}

#[tokio::test]
async fn attack3_one_frozen_screen_repeated_is_a_static_frames_pin() {
    let Some(s) = submit_forged(frozen).await else {
        return;
    };
    assert_forgery_caught(&s, 2).await;
}

#[tokio::test]
async fn attack3_legitimate_varied_frames_get_no_static_frames_pin() {
    let Some(s) = submit_forged(legitimate).await else {
        return;
    };
    let (_, failure, reasons) = s.triage().await;
    assert_eq!(failure, None, "{reasons:?}");
    assert!(
        !reasons.contains(&"static_frames".to_owned()),
        "{reasons:?}"
    );
    let page = s.page().await;
    assert!(pin_with(&page, "static_frames").is_none(), "{page}");
}

#[tokio::test]
async fn attack3_a_hash_verified_but_undecodable_frame_is_a_yellow_frame_check_failed_pin() {
    let Some(s) = submit_forged(undecodable).await else {
        return;
    };
    let (colour, failure, reasons) = s.triage().await;
    assert_eq!(failure, None, "the bundle verifies: {reasons:?}");
    assert_eq!(colour, "yellow", "{reasons:?}");
    assert!(
        reasons.contains(&"frame_check_failed".to_owned()),
        "{reasons:?}"
    );
    let page = s.page().await;
    let pin = pin_with(&page, "frame_check_failed")
        .unwrap_or_else(|| panic!("a frame_check_failed pin in {page}"));
    assert!(pin.starts_with("pin-yellow\">"), "{pin}");
    assert!(!page.contains("pin-red"), "{page}");
    assert!(
        pin.contains("<span class=\"kind\">frame_check_failed</span>"),
        "{pin}"
    );
    let frames_url = format!(
        "{}/v1/review/submissions/{}/frames",
        s.stack.server.base, s.bundle
    );
    let reply = http(
        "GET",
        frames_url.clone(),
        None,
        vec![("cookie", s.cookie.clone())],
        None,
    )
    .await;
    let index: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    let hash = traction_core::frame_hash_hex(UNDECODABLE_WEBP, &UNDECODABLE_SALT);
    let invalid = index["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["frame_hash"] == hash)
        .unwrap();
    let response = http(
        "GET",
        format!("{frames_url}/{}", invalid["frame_id"].as_str().unwrap()),
        None,
        vec![("cookie", s.cookie.clone())],
        None,
    )
    .await;
    assert_eq!(response.status, 409, "{}", response.body);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response.body).unwrap()["state"],
        "frame_unverified"
    );
}
