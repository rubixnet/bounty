//! Seam: Visual Proof Mode S2, Vault retention (spec Q11) on a real Vault, a
//! real database and the real single writer: pixels expire after 45 days
//! except for pinned Projects and Projects with a pending submission, the
//! size cap removes the oldest first, and Frame Records are never deleted.

mod common;

use std::path::Path;
use std::time::Duration;

use common::TestDaemon;
use rusqlite::Connection;
use traction_core::{FrameRecord, FrameTrigger};
use traction_daemon::{
    Bgra, ChildReport, DB_FILE, FrameRecordWrite, PendingSubmission, VAULT_RETENTION, VaultKey,
    enable_visual_proof, finalize_settled, frame_path, pin_project, record_frame, store_frame,
    unpin_project, verify_database,
};

const DAY: u64 = 86_400_000;
const FIXTURES: [&[u8]; 2] = [
    include_bytes!("../../traction-server/tests/data/frames/large_2400x1500.webp"),
    include_bytes!("../../traction-server/tests/data/frames/normal_1280x800.webp"),
];

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn bgra(bytes: &[u8]) -> Bgra {
    let image = webp::Decoder::new(bytes).decode().expect("fixture decodes");
    let channels = if image.is_alpha() { 4 } else { 3 };
    Bgra {
        width: image.width(),
        height: image.height(),
        pixels: image
            .chunks_exact(channels)
            .flat_map(|p| [p[2], p[1], p[0], 0xFF])
            .collect(),
    }
}

struct Rig {
    daemon: TestDaemon,
    n: u64,
}

impl Rig {
    /// A stopped daemon's data folder with the Vault enabled.
    fn new() -> Self {
        let mut daemon = TestDaemon::start();
        daemon.shutdown();
        enable_visual_proof(daemon.data_dir()).unwrap();
        Self { daemon, n: 0 }
    }

    fn dir(&self) -> &Path {
        self.daemon.data_dir()
    }

    /// One real encrypted Frame captured `age_ms` ago while `project` worked,
    /// recorded through the writer's own insert. Returns its `frame_id`.
    fn frame(&mut self, project: &str, age_ms: u64) -> String {
        self.n += 1;
        let captured_at = now_ms() - age_ms;
        let key = VaultKey::load(self.dir()).unwrap().unwrap();
        let report = store_frame(
            self.dir(),
            &key,
            &bgra(FIXTURES[(self.n % 2) as usize]),
            None,
            captured_at,
            traction_daemon::DEFAULT_WEBP_QUALITY,
        );
        let ChildReport::Written {
            frame_id,
            frame_hash,
            width,
            height,
            ..
        } = report
        else {
            panic!("{report:?}");
        };
        let db = Connection::open(self.dir().join(DB_FILE)).unwrap();
        common::chain::event(&db, self.n, project, captured_at);
        drop(db);
        assert!(
            record_frame(
                self.dir(),
                FrameRecordWrite {
                    record: FrameRecord {
                        frame_id: frame_id.clone(),
                        frame_hash,
                        captured_at_ms: captured_at,
                        trigger: FrameTrigger::ToolFail,
                        scheduled_at_ms: None,
                        nonce_id: None,
                    },
                    width,
                    height,
                    vault_file: frame_path(self.dir(), &frame_id),
                },
            )
            .unwrap()
        );
        frame_id
    }

    fn size(&self, id: &str) -> u64 {
        std::fs::metadata(frame_path(self.dir(), id)).unwrap().len()
    }

    fn state(&self, id: &str) -> String {
        Connection::open(self.dir().join(DB_FILE))
            .unwrap()
            .query_row(
                "SELECT pixels_state FROM frame WHERE frame_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn file_exists(&self, id: &str) -> bool {
        frame_path(self.dir(), id).exists()
    }

    /// Starts the daemon (its capture thread runs retention at once) and
    /// stops it after `expect_expired` Frames are expired and the writer has
    /// settled.
    fn run_retention(
        &mut self,
        expect_expired: i64,
        adjust: impl FnOnce(&mut traction_daemon::CaptureSettings),
    ) {
        self.daemon.restart_in_place(|c| {
            c.capture.retention_interval = Duration::from_secs(3_600);
            c.writer.commit_interval = Duration::from_millis(50);
            adjust(&mut c.capture);
        });
        let dir = self.dir().to_path_buf();
        common::poll_until(
            Duration::from_secs(30),
            "retention to expire Frames",
            || {
                let n: i64 = Connection::open(dir.join(DB_FILE))
                    .ok()?
                    .query_row(
                        "SELECT count(*) FROM frame WHERE pixels_state = 'expired'",
                        [],
                        |r| r.get(0),
                    )
                    .ok()?;
                (n >= expect_expired).then_some(())
            },
        );
        // Let a following pass finish too, then stop.
        std::thread::sleep(Duration::from_millis(300));
        self.daemon.shutdown();
    }
}

#[test]
fn pixels_expire_after_45_days_and_the_records_stay() {
    let mut rig = Rig::new();
    let old = rig.frame("dir:alpha", 50 * DAY);
    let just_over = rig.frame("dir:alpha", 45 * DAY + 60_000);
    let just_under = rig.frame("dir:alpha", 45 * DAY - 3_600_000);
    let fresh = rig.frame("dir:alpha", DAY);
    assert_eq!(VAULT_RETENTION, Duration::from_secs(45 * 86_400));
    rig.run_retention(2, |_| {});
    for id in [&old, &just_over] {
        assert_eq!(rig.state(id), "expired", "{id}");
        assert!(!rig.file_exists(id), "{id}: the pixels are deleted");
    }
    for id in [&just_under, &fresh] {
        assert_eq!(rig.state(id), "present", "{id}");
        assert!(rig.file_exists(id));
    }
    // Frame Records are never deleted, and the sealed chain still verifies.
    let count: i64 = Connection::open(rig.dir().join(DB_FILE))
        .unwrap()
        .query_row("SELECT count(*) FROM frame", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 4);
    finalize_settled(rig.dir(), now_ms() + DAY).expect("seal");
    verify_database(rig.dir()).expect("expired Frames keep their sealed records");
}

#[test]
fn a_pinned_project_is_skipped_until_it_is_unpinned() {
    let mut rig = Rig::new();
    let pinned = rig.frame("dir:alpha", 60 * DAY);
    let other = rig.frame("dir:beta", 60 * DAY + 600_000);
    pin_project(rig.dir(), "dir:alpha").unwrap();
    rig.run_retention(1, |_| {});
    assert_eq!(rig.state(&other), "expired");
    assert_eq!(rig.state(&pinned), "present", "pinned");
    assert!(rig.file_exists(&pinned));
    unpin_project(rig.dir(), "dir:alpha").unwrap();
    rig.run_retention(2, |_| {});
    assert_eq!(rig.state(&pinned), "expired", "expires once unpinned");
}

#[test]
fn a_project_with_a_pending_submission_is_skipped_while_it_is_pending() {
    let mut rig = Rig::new();
    let id = rig.frame("dir:alpha", 60 * DAY);
    let pending = PendingSubmission::begin(rig.dir(), "dir:alpha", now_ms()).unwrap();
    rig.daemon.restart_in_place(|c| {
        c.capture.retention_interval = Duration::from_secs(3_600);
        c.writer.commit_interval = Duration::from_millis(50);
    });
    std::thread::sleep(Duration::from_millis(1_500));
    rig.daemon.shutdown();
    assert_eq!(rig.state(&id), "present", "the submission is in flight");
    assert!(rig.file_exists(&id));
    drop(pending);
    rig.run_retention(1, |_| {});
    assert_eq!(rig.state(&id), "expired");
}

#[test]
fn the_size_cap_removes_the_oldest_first_and_never_a_pinned_project() {
    let mut rig = Rig::new();
    let pinned_oldest = rig.frame("dir:beta", 30 * DAY);
    let a = rig.frame("dir:alpha", 20 * DAY);
    let b = rig.frame("dir:alpha", 10 * DAY);
    let c = rig.frame("dir:alpha", 5 * DAY);
    let d = rig.frame("dir:alpha", DAY);
    pin_project(rig.dir(), "dir:beta").unwrap();
    // Room for the pinned Frame plus the two newest.
    let cap = rig.size(&pinned_oldest) + rig.size(&c) + rig.size(&d);
    rig.run_retention(2, |s| s.vault_max_bytes = cap);
    assert_eq!(rig.state(&a), "expired", "oldest first");
    assert_eq!(rig.state(&b), "expired");
    assert_eq!(rig.state(&c), "present");
    assert_eq!(rig.state(&d), "present");
    assert_eq!(
        rig.state(&pinned_oldest),
        "present",
        "a pinned Project is never removed, even by the cap"
    );
}

#[test]
fn nothing_expires_when_every_frame_is_young_and_under_the_cap() {
    let mut rig = Rig::new();
    let id = rig.frame("dir:alpha", DAY);
    rig.daemon.restart_in_place(|c| {
        c.capture.retention_interval = Duration::from_secs(3_600);
        c.writer.commit_interval = Duration::from_millis(50);
    });
    std::thread::sleep(Duration::from_millis(1_500));
    rig.daemon.shutdown();
    assert_eq!(rig.state(&id), "present");
}
