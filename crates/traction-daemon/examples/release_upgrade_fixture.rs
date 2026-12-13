//! Test-only asset for the native packaged upgrade checks. It is never shipped.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::{fs, thread, time::Duration};

use common::http_server::{HttpServer, Response};
use rusqlite::Connection;
use traction_core::sync::{PairingPollResponse, PairingStartResponse, PairingStatus};
use traction_daemon::LoginOptions;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [command, data] if command == "seed" => seed(Path::new(data)),
        [command, data] if command == "verify" => verify(Path::new(data)),
        [] => fail_startup(),
        _ => panic!("expected seed/verify and an isolated installation data directory"),
    }
}

fn seed(data: &Path) {
    let db = Connection::open(data.join(traction_daemon::DB_FILE)).unwrap();
    db.execute(
        "INSERT INTO project (project_id, kind, name, root_path, home_relative_path, first_seen_ms)
         VALUES ('dir:alpha', 'dir', 'Upgrade fixture', '/fixture', '~/fixture', 0)",
        [],
    )
    .unwrap();
    drop(db);

    common::frames::seed_sealed_frames(data, 1);
    // Record historical visual evidence without requesting OS screen access.
    traction_daemon::disable_visual_proof(data).unwrap();
    let exports = data.join("exports");
    fs::create_dir_all(&exports).unwrap();
    traction_daemon::export_bundle(
        data,
        common::chain::ALPHA,
        &exports.join("upgrade.traction-bundle"),
        common::frames::now_ms(),
    )
    .unwrap();
    seed_pairing(data);
}

fn seed_pairing(data: &Path) {
    let server = HttpServer::start(|request, _| match request.path.as_str() {
        "/v1/pairings" => Response::json(
            200,
            &PairingStartResponse {
                pair_code: "ABCD-EFGH".into(),
                poll_secret: "s".repeat(64),
                login_url: "https://example.invalid/auth/login?pair=ABCD-EFGH".into(),
                expires_in_sec: 600,
            },
        ),
        "/v1/pairings/poll" => Response::json(
            200,
            &PairingPollResponse {
                status: PairingStatus::Approved,
                device_token: Some("0123456789abcdef".repeat(4)),
                device_id: Some("upgrade-fixture".into()),
            },
        ),
        _ => Response::json(404, &serde_json::json!({})),
    });
    traction_daemon::login(
        &LoginOptions {
            data_dir: data.to_owned(),
            server_url: server.url(),
            open_browser: false,
            poll_interval: Duration::from_millis(20),
            timeout: Duration::from_secs(3),
        },
        &mut Vec::new(),
        &|_| {},
    )
    .unwrap();
}

fn verify(data: &Path) {
    let db = Connection::open(data.join(traction_daemon::DB_FILE)).unwrap();
    let id: String = db
        .query_row(
            "SELECT frame_id FROM frame ORDER BY captured_at_ms LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let (pixels, _) = common::frames::pixels(data, &id);
    assert!(webp::Decoder::new(&pixels).decode().is_some());
}

fn fail_startup() {
    assert!(std::env::var_os("TRACTION_RELEASE_TRIAL").is_some());
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(traction_daemon::LOCK_FILE)
        .unwrap();
    lock.try_lock().unwrap();
    let db = Connection::open(traction_daemon::DB_FILE).unwrap();
    db.execute_batch(
        "ALTER TABLE traction_event RENAME TO incompatible_traction_event;
         PRAGMA user_version = 900;",
    )
    .unwrap();
    for entry in fs::read_dir(traction_daemon::VAULT_DIR).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "bin") {
            fs::remove_file(path).unwrap();
        }
    }
    let marker = Path::new("release-upgrade").join("fixture-migrated");
    fs::write(marker, b"migrated").unwrap();
    // Stay alive without providing authenticated HTTP health.
    thread::sleep(Duration::from_secs(90));
}
