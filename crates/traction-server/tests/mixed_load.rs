//! Run reduced normal and peak mixed stages with a packaged Next.js build and fixture Frames.
//! The full Linux workflow additionally requires S3 and host counters.
use std::path::PathBuf;
use std::process::Command;

#[test]
#[ignore = "requires real Postgres, a packaged standalone app and generated WebP fixtures"]
fn mixed_stage_exercises_the_public_origin_and_verified_storage() {
    let database = std::env::var("TRACTION_TEST_DATABASE_URL").expect("test Postgres URL");
    let web = std::env::var_os("TRACTION_MIXED_TEST_STANDALONE").expect("packaged server.js");
    let frames = std::env::var_os("TRACTION_MIXED_TEST_FRAMES").expect("fixture Frames");
    let revision = std::env::var("TRACTION_MIXED_TEST_REVISION").expect("build revision");
    let work = tempfile::tempdir().expect("temporary fixture");
    let report = work.path().join("smoke.json");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_load"));
    cmd.args([
        "--database-url",
        &database,
        "--devices",
        "128",
        "--seed-buckets",
        "512",
        "--peak-devices",
        "12",
        "--interval-ms",
        "5000",
        "--interval-ms",
        "2000",
        "--rounds",
        "1",
        "--burst-rounds",
        "0",
        "--backlog-chunks",
        "1",
        "--max-p95-ms",
        "1000",
        "--fixture-smoke",
        "--standalone",
    ])
    .arg(web)
    .arg("--frames")
    .arg(frames)
    .arg("--revision")
    .arg(revision)
    .arg("--report")
    .arg(&report);
    if let Some(backend) = std::env::var_os("TRACTION_MIXED_TEST_S3") {
        cmd.arg("--s3-backend")
            .arg(backend)
            .arg("--object-dir")
            .arg(PathBuf::from(
                std::env::var_os("TRACTION_MIXED_TEST_OBJECTS").expect("fixture bucket directory"),
            ));
    }
    let output = cmd.output().expect("run mixed fixture");
    for (interval, subscribers) in [(5000, 24), (2000, 96)] {
        let stage = work.path().join(format!("smoke-{interval}ms.json"));
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(stage).unwrap_or_else(|_| {
                panic!(
                    "missing smoke report: {}",
                    String::from_utf8_lossy(&output.stderr)
                )
            }))
            .expect("valid smoke measurements");
        assert_stage(&data, subscribers, &output.stderr);
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_stage(data: &serde_json::Value, subscribers: usize, stderr: &[u8]) {
    let mixed = &data["mixed"];
    assert!(
        data["pass"] == true,
        "ingest={} web={} SSE={} storage={} stderr={}",
        data["errors"],
        mixed["web"]["errors"],
        mixed["sse"]["errors"],
        mixed["submissions"]["errors"],
        String::from_utf8_lossy(stderr)
    );
    assert_eq!(
        mixed["sse"]["subscribers"].as_array().unwrap().len(),
        subscribers
    );
    assert_eq!(
        mixed["submissions"]["archives"].as_array().unwrap().len(),
        6
    );
    assert_eq!(mixed["submissions"]["archives"][2]["frames"]["expired"], 9);
    assert_eq!(mixed["submissions"]["object_count"], 6);
    if std::env::var_os("TRACTION_MIXED_TEST_S3").is_some() {
        assert_eq!(
            mixed["submissions"]["object_operations_by_method"],
            serde_json::json!({"GET": 6, "PUT": 6})
        );
    }
    assert!(
        mixed["resources"]["combined_axum_next"]["peak_concurrent_rss_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(
        mixed["web"]["assets"]["response_body_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
}
