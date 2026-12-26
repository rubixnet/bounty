//! `load`: the Gate 1 benchmark (spec S3b, Q23).
//!
//! It drives the **real** `traction-server` binary and a real Postgres. It
//! (1) creates a fresh database, migrates it and enrolls `--devices` devices,
//! (2) preseeds a month of data (`--seed-buckets` Work Buckets, with the
//! Activity Rollups, Anchors and Timeline Marks that go with them),
//! (3) starts the server as a child process, (4) has `--peak-devices`
//! devices send heartbeats concurrently (realistic sizes with Timeline Marks;
//! a share of them first replay a chunked offline backlog), and (5) reports
//! the ingest p95, the server's peak RSS and the measured Postgres bytes per
//! bucket. It exits non-zero when a limit is exceeded or any request failed.
//!
//! ```text
//! load --database-url postgres://u@host/postgres [--server-bin path]
//!      [--devices 15488] [--seed-buckets 6600000] [--peak-devices 1548]
//!      [--rounds 10] [--burst-rounds 2] [--interval-ms 2000]
//!      [--backlog-chunks 4] [--backlog-percent 10]
//!      [--max-p95-ms 50] [--max-rss-mb 512] [--report out.json] [--keep-db]
//! ```
//!
//! Repeat `--interval-ms` to run several stages against separate clones of
//! the seeded database. Each report filename gets an interval suffix.
//!
//! Gate 1 sizing: 15,488 MAU at 109,759 hours a month is 153 devices working
//! at any moment on average; peak concurrency is 10x that (about 1,530).

#[path = "load_mixed/mod.rs"]
mod mixed;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Barrier;
use traction_core::sync::{ChainTip, HeartbeatRequest, ProjectMeta, SyncMode, TimelineMark};
use traction_core::{
    ActivityRollup, DeviceSigningKey, HarnessId, StruggleAxes, TelemetryTier, WorkBucket,
};
use traction_server::token::{hash_secret, hex_encode, random_hex};
use zeroize::Zeroizing;

const WINDOW_MS: u64 = 120_000;
const LINKS_PER_CHUNK: u64 = 30;
const THIRTY_DAYS_MIN: i64 = 30 * 24 * 60;

struct Opts {
    database_url: String,
    server_bin: Option<PathBuf>,
    devices: u64,
    seed_buckets: u64,
    peak_devices: u64,
    rounds: u64,
    burst_rounds: u64,
    intervals_ms: Vec<u64>,
    backlog_chunks: u64,
    backlog_percent: u64,
    max_p95_ms: f64,
    max_rss_mb: f64,
    report: Option<PathBuf>,
    keep_db: bool,
    mixed: mixed::Options,
}

fn parse_opts() -> Result<Opts, String> {
    let mut o = Opts {
        database_url: String::new(),
        server_bin: None,
        devices: 15_488,
        seed_buckets: 6_600_000,
        peak_devices: 0,
        rounds: 10,
        burst_rounds: 2,
        intervals_ms: Vec::new(),
        backlog_chunks: 4,
        backlog_percent: 10,
        max_p95_ms: 50.0,
        max_rss_mb: 512.0,
        report: None,
        keep_db: false,
        mixed: mixed::Options::default(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        let num = |v: String| {
            v.parse::<u64>()
                .map_err(|_| format!("bad number for {flag}"))
        };
        match flag.as_str() {
            "--database-url" => o.database_url = value()?,
            "--server-bin" => o.server_bin = Some(PathBuf::from(value()?)),
            "--devices" => o.devices = num(value()?)?,
            "--seed-buckets" => o.seed_buckets = num(value()?)?,
            "--peak-devices" => o.peak_devices = num(value()?)?,
            "--rounds" => o.rounds = num(value()?)?,
            "--burst-rounds" => o.burst_rounds = num(value()?)?,
            "--interval-ms" => o.intervals_ms.push(num(value()?)?.max(1)),
            "--backlog-chunks" => o.backlog_chunks = num(value()?)?,
            "--backlog-percent" => o.backlog_percent = num(value()?)?,
            "--max-p95-ms" => o.max_p95_ms = value()?.parse().map_err(|_| "bad --max-p95-ms")?,
            "--max-rss-mb" => o.max_rss_mb = value()?.parse().map_err(|_| "bad --max-rss-mb")?,
            "--report" => o.report = Some(PathBuf::from(value()?)),
            "--keep-db" => o.keep_db = true,
            _ => o.mixed.parse(&flag, &mut value)?,
        }
    }
    if o.database_url.is_empty() {
        return Err("--database-url is required".into());
    }
    if o.devices == 0 || o.seed_buckets == 0 {
        return Err("--devices and --seed-buckets must be above zero".into());
    }
    if o.intervals_ms.is_empty() {
        o.intervals_ms.push(2000);
    }
    for (i, interval) in o.intervals_ms.iter().enumerate() {
        if o.intervals_ms[..i].contains(interval) {
            return Err("each --interval-ms stage must use a different interval".into());
        }
    }
    if o.peak_devices == 0 {
        // 10x the average concurrency: monthly hours / 720 h, devices scaled.
        let average = (o.devices as f64 * 109_759.0 / 15_488.0 / 720.0).ceil();
        o.peak_devices = ((10.0 * average) as u64).clamp(1, o.devices);
    }
    // The server's per-device token bucket (burst 20) must not be what we
    // measure: keep each device under it.
    if o.rounds + o.burst_rounds + o.backlog_chunks > 18 {
        return Err(
            "--rounds + --burst-rounds + --backlog-chunks must stay within the 20-request burst"
                .into(),
        );
    }
    if o.backlog_percent > 100 {
        return Err("--backlog-percent must be within 0..=100".into());
    }
    if o.peak_devices > o.devices || o.rounds == 0 {
        return Err("require 1..=devices active devices and at least one paced round".into());
    }
    o.mixed.validate(&o)?;
    Ok(o)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0))
}

/// The deterministic Device Signing Key of device `d`.
fn key_for(d: u64, scope: &str) -> DeviceSigningKey {
    if !scope.is_empty() {
        return DeviceSigningKey::from_seed(Zeroizing::new(hash_secret(&format!(
            "{scope}:key:{d}"
        ))))
        .expect("a valid seed");
    }
    let mut seed = [0u8; 32];
    seed[..8].copy_from_slice(&(d + 1).to_le_bytes());
    seed[8] = 0x1D;
    DeviceSigningKey::from_seed(Zeroizing::new(seed)).expect("a valid seed")
}

fn project_of(d: u64) -> String {
    format!("dir:{d:064x}")
}

fn token_of(d: u64, scope: &str) -> String {
    if !scope.is_empty() {
        return hex_encode(&hash_secret(&format!("{scope}:device:{d}")));
    }
    format!("{d:064x}")
}

async fn connect_pool(url: &str, n: u32) -> Result<PgPool, String> {
    PgPoolOptions::new()
        .max_connections(n)
        .connect(url)
        .await
        .map_err(|e| format!("cannot connect to the database: {e}"))
}

fn sql(e: sqlx::Error) -> String {
    format!("database error: {e}")
}

/// Enrolls every device: user, device (with its token hash), pinned Device
/// Signing Key and Project metadata.
async fn enroll(pool: &PgPool, devices_total: u64, scope: &str) -> Result<(), String> {
    for base in (0..devices_total).step_by(2000) {
        let ids: Vec<u64> = (base..(base + 2000).min(devices_total)).collect();
        let chunk: Vec<DeviceSigningKey> = ids.iter().map(|d| key_for(*d, scope)).collect();
        let users: Vec<String> = ids.iter().map(|d| format!("lu{d}")).collect();
        let devices: Vec<String> = ids.iter().map(|d| format!("ld{d}")).collect();
        let hashes: Vec<Vec<u8>> = ids
            .iter()
            .map(|d| hash_secret(&token_of(*d, scope)).to_vec())
            .collect();
        let key_ids: Vec<String> = chunk
            .iter()
            .map(|k| k.key_id().as_str().to_owned())
            .collect();
        let pubs: Vec<String> = chunk.iter().map(|k| k.verifying_key().to_hex()).collect();
        let projects: Vec<String> = ids.iter().map(|d| project_of(*d)).collect();
        sqlx::query(
            "INSERT INTO users (id, sub, display_name) SELECT u, u, u FROM UNNEST($1::text[]) u",
        )
        .bind(&users)
        .execute(pool)
        .await
        .map_err(sql)?;
        sqlx::query(
            "INSERT INTO devices (id, user_id, label, token_hash)
             SELECT * FROM UNNEST($1::text[], $2::text[], $1::text[], $3::bytea[])",
        )
        .bind(&devices)
        .bind(&users)
        .bind(&hashes)
        .execute(pool)
        .await
        .map_err(sql)?;
        sqlx::query(
            "INSERT INTO device_keys (device_id, key_id, public_key)
             SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[])",
        )
        .bind(&devices)
        .bind(&key_ids)
        .bind(&pubs)
        .execute(pool)
        .await
        .map_err(sql)?;
        sqlx::query(
            "INSERT INTO projects (user_id, project_id, project_name, root_path, os_username, updated_at_ms)
             SELECT u, p, 'load-project', '/home/load/project', 'load', 0
             FROM UNNEST($1::text[], $2::text[]) AS t(u, p)",
        )
        .bind(&users)
        .bind(&projects)
        .execute(pool)
        .await
        .map_err(sql)?;
    }
    Ok(())
}

/// Seeds a month of data per device, ending at `seed_end_ms`.
async fn seed(pool: &PgPool, o: &Opts, per: u64, seed_end_ms: u64) -> Result<(), String> {
    let stride = (THIRTY_DAYS_MIN / i64::try_from(per).unwrap_or(1)).max(2);
    let per_i = i32::try_from(per).map_err(|_| "too many buckets per device")?;
    let end = i64::try_from(seed_end_ms).map_err(|_| "bad time")?;
    let devices = if o.mixed.enabled() {
        o.devices - mixed::SUBMISSIONS
    } else {
        o.devices
    };
    for lo in (0..devices).step_by(500) {
        let hi = (lo + 499).min(devices - 1);
        let (lo, hi) = (
            i32::try_from(lo).unwrap_or(0),
            i32::try_from(hi).unwrap_or(0),
        );
        let minute = "($5::bigint - (($3::int - m) * $4::bigint * 60000))";
        let window = format!("({minute} - ({minute} % 120000))");
        let statements = [
            format!(
                "INSERT INTO work_buckets (user_id, device_id, project_id, minute_start_ms, ruleset_id,
                    agent_compute_sec, idle_autonomous_sec, human_active_sec, permission_wait_ms,
                    commits_human, commits_agent, injected_hid_detected, auto_approver_suspected,
                    telemetry_tier, tier_limited, axis_steering, axis_specificity, axis_friction,
                    axis_comfort_delta, verified_struggle, struggle_credit_sec)
                 SELECT 'lu'||d, 'ld'||d, 'dir:'||lpad(to_hex(d), 64, '0'), {minute}, 'traction-rules/1',
                        20, 5, 40, 100, 0, 0, false, false, 'full', false, 1, 2, 3, 4, 600, 20
                 FROM generate_series($1::int, $2::int) d CROSS JOIN generate_series(0, $3::int - 1) m"
            ),
            format!(
                "INSERT INTO timeline_marks (user_id, device_id, project_id, minute_start_ms,
                    mutations_manual, mutations_harness, turns_started, tool_failures, harnesses)
                 SELECT 'lu'||d, 'ld'||d, 'dir:'||lpad(to_hex(d), 64, '0'), {minute},
                        1, 2, 1, 0, ARRAY['claude-code']
                 FROM generate_series($1::int, $2::int) d CROSS JOIN generate_series(0, $3::int - 1) m"
            ),
            format!(
                "INSERT INTO activity_rollups (user_id, device_id, window_start_ms, ruleset_id,
                    minutes_observed, share_ide, share_terminal, share_browser, share_ai_desktop,
                    share_other, switch_rate_milli, mean_cadence_entropy_milli, injected_ratio_milli,
                    telemetry_tier)
                 SELECT 'lu'||d, 'ld'||d, {window}, 'traction-rules/1', 2, 400, 300, 100, 100, 100,
                        3, 900, NULL, 'full'
                 FROM generate_series($1::int, $2::int) d CROSS JOIN generate_series(0, $3::int - 1, 2) m
                 ON CONFLICT DO NOTHING"
            ),
            format!(
                "INSERT INTO anchors (device_id, key_id, seq, entry_hash, window_start_ms, sync_mode,
                    sent_at_ms, server_received_us, server_received_at)
                 SELECT 'ld'||d, k.key_id, m / 2, md5(d::text||m::text)||md5(m::text||d::text),
                        {window}, 'realtime', {window} + 120000,
                        ({window} + 150000) * 1000, to_timestamp(({window} + 150000) / 1000.0)
                 FROM generate_series($1::int, $2::int) d
                 JOIN device_keys k ON k.device_id = 'ld'||d
                 CROSS JOIN generate_series(0, $3::int - 1, 2) m"
            ),
        ];
        for statement in &statements {
            sqlx::query(sqlx::AssertSqlSafe(statement.clone()))
                .bind(lo)
                .bind(hi)
                .bind(per_i)
                .bind(stride)
                .bind(end)
                .execute(pool)
                .await
                .map_err(sql)?;
        }
        if lo % 5000 == 0 {
            eprintln!("load: seeded devices up to {hi}");
        }
    }
    Ok(())
}

fn bucket(project: &str, minute: u64) -> WorkBucket {
    WorkBucket {
        project_id: project.to_owned(),
        minute_start_ms: minute,
        ruleset_id: "traction-rules/1".into(),
        agent_compute_sec: 20,
        idle_autonomous_sec: 5,
        human_active_sec: 40,
        permission_wait_ms: 100,
        commits_human: 0,
        commits_agent: 0,
        injected_hid_detected: false,
        auto_approver_suspected: false,
        telemetry_tier: TelemetryTier::Full,
        tier_limited: false,
        struggle_axes: StruggleAxes {
            steering: 1,
            specificity: 2,
            friction: 3,
            comfort_delta: 4,
        },
        verified_struggle: 600,
        struggle_credit_sec: 20,
        file_mutations: None,
        agent_cloud_sec: None,
    }
}

/// A heartbeat of `links` windows starting at `first_window`: 2 Work Buckets,
/// 1 Activity Rollup and 2 Timeline Marks per window, as a real daemon sends.
fn heartbeat(
    key: &DeviceSigningKey,
    device: u64,
    seq: u64,
    first_window: u64,
    links: u64,
    mode: SyncMode,
) -> HeartbeatRequest {
    let project = project_of(device);
    let mut work_buckets = Vec::new();
    let mut activity_rollups = Vec::new();
    let mut timeline_marks = Vec::new();
    for i in 0..links {
        let window = first_window + i * WINDOW_MS;
        for minute in [window, window + 60_000] {
            work_buckets.push(bucket(&project, minute));
            timeline_marks.push(TimelineMark {
                project_id: project.clone(),
                minute_start_ms: minute,
                mutations_manual: 1,
                mutations_harness: 2,
                turns_started: 1,
                tool_failures: 0,
                harnesses: vec![HarnessId::ClaudeCode],
            });
        }
        activity_rollups.push(ActivityRollup {
            window_start_ms: window,
            ruleset_id: "traction-rules/1".into(),
            minutes_observed: 2,
            category_share_milli: Default::default(),
            switch_rate_milli: 3,
            mean_cadence_entropy_milli: Some(900),
            injected_ratio_milli: None,
            telemetry_tier: TelemetryTier::Full,
        });
    }
    HeartbeatRequest {
        tip: ChainTip {
            key_id: key.key_id(),
            seq,
            entry_hash: format!("{:064x}", u128::from(seq) * 7919 + u128::from(device)),
            window_start_ms: first_window + (links - 1) * WINDOW_MS,
        },
        sync_mode: mode,
        sent_at_ms: now_ms(),
        work_buckets,
        activity_rollups,
        projects: vec![ProjectMeta {
            project_id: project,
            project_name: "load-project".into(),
            project_root_path: "/home/load/project".into(),
            project_home_relative_path: Some("~/project".into()),
            os_username: "load".into(),
        }],
        timeline_marks,
        build: None,
    }
}

/// One persistent HTTP/1.1 connection (a real daemon keeps one too).
struct Conn {
    stream: BufReader<TcpStream>,
    host: String,
}

struct PostReply {
    status: u16,
    database_timing: Option<(u64, u64)>,
    bytes: u64,
    accepted: bool,
}

/// Returns the transaction's pool checkout and BEGIN-through-COMMIT times,
/// in microseconds. Server-Timing reports milliseconds on the wire.
fn database_timing(value: &str) -> Option<(u64, u64)> {
    let (acquire, transaction) = value.trim().split_once(", ")?;
    let micros = |value: &str| Some((value.parse::<f64>().ok()? * 1000.0).round() as u64);
    Some((
        micros(acquire.strip_prefix("pool-acquire;dur=")?)?,
        micros(transaction.strip_prefix("transaction;dur=")?)?,
    ))
}

impl Conn {
    async fn open(addr: &str) -> std::io::Result<Self> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream: BufReader::new(stream),
            host: addr.to_owned(),
        })
    }

    async fn post(&mut self, path: &str, token: &str, body: &[u8]) -> std::io::Result<PostReply> {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            self.host,
            body.len()
        );
        let stream = self.stream.get_mut();
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(body).await?;
        let mut line = String::new();
        self.stream.read_line(&mut line).await?;
        let status: u16 = line
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| std::io::Error::other("bad status line"))?;
        let mut length = 0usize;
        let mut timing = None;
        loop {
            line.clear();
            self.stream.read_line(&mut line).await?;
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap_or(0);
                } else if name.eq_ignore_ascii_case("server-timing") {
                    timing = database_timing(value);
                }
            }
        }
        let mut sink = vec![0u8; length];
        self.stream.read_exact(&mut sink).await?;
        Ok(PostReply {
            status,
            database_timing: timing,
            bytes: length as u64,
            accepted: serde_json::from_slice::<traction_core::sync::HeartbeatResponse>(&sink)
                .is_ok_and(|r| r.rejected.is_empty()),
        })
    }
}

#[derive(Default)]
struct Samples {
    /// Paced realtime heartbeats (the Gate 1 population, with the backlog).
    realtime_us: Vec<u64>,
    backlog_us: Vec<u64>,
    /// Rounds where every device sends at the same instant (reported apart).
    burst_us: Vec<u64>,
    database_us: Vec<(u64, u64)>,
    errors: BTreeMap<String, u64>,
    request_body_bytes: u64,
    response_body_bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Paced,
    Backlog,
    Burst,
}

/// A deterministic pseudo-random moment inside `interval_ms`.
fn phase(device: u64, round: u64, interval_ms: u64) -> Duration {
    let mixed = device
        .wrapping_mul(2_654_435_761)
        .wrapping_add(round.wrapping_mul(40_503))
        .wrapping_mul(0x9E37_79B9);
    Duration::from_millis((mixed >> 7) % interval_ms)
}

fn percentile(sorted: &[u64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1] as f64 / 1000.0
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Plan {
    seq_base: u64,
    backlog_start: u64,
    realtime_start: u64,
    rounds: u64,
    burst_rounds: u64,
    interval_ms: u64,
    backlog_chunks: u64,
    backlog_percent: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Seeded {
    plan: Plan,
    scope: String,
    buckets: i64,
    seconds: f64,
}

#[derive(Clone)]
enum Target {
    Direct(String),
    Mixed(mixed::Client),
}

struct DeviceLoad {
    target: Target,
    plan: Plan,
    scope: String,
    backlog_barrier: Barrier,
    round_barrier: Barrier,
}

impl DeviceLoad {
    async fn send(
        &self,
        conn: &mut Option<Conn>,
        token: &str,
        body: Vec<u8>,
    ) -> std::io::Result<PostReply> {
        tokio::time::timeout(Duration::from_secs(20), async {
            match &self.target {
                Target::Direct(address) => {
                    if conn.is_none() {
                        *conn = Some(Conn::open(address).await?);
                    }
                    let reply = conn
                        .as_mut()
                        .expect("connected")
                        .post("/v1/anchors", token, &body)
                        .await;
                    if reply.is_err() {
                        *conn = None;
                    }
                    reply
                }
                Target::Mixed(client) => client.ingest(token, body).await,
            }
        })
        .await
        .map_err(|_| std::io::Error::other("heartbeat deadline"))?
    }

    async fn device_task(&self, device: u64) -> Samples {
        let mut samples = Samples::default();
        let plan = self.plan;
        let key = key_for(device, &self.scope);
        let token = token_of(device, &self.scope);
        let mut conn = match &self.target {
            Target::Direct(addr) => Conn::open(addr).await.ok(),
            Target::Mixed(_) => None,
        };
        let record = |samples: &mut Samples,
                      reply: std::io::Result<PostReply>,
                      micros: u64,
                      kind: Kind| match reply {
            Ok(PostReply {
                status: 200,
                database_timing,
                bytes,
                accepted: true,
            }) => {
                samples.response_body_bytes += bytes;
                match kind {
                    Kind::Backlog => samples.backlog_us.push(micros),
                    Kind::Paced => samples.realtime_us.push(micros),
                    Kind::Burst => samples.burst_us.push(micros),
                }
                if kind != Kind::Burst
                    && let Some(timing) = database_timing
                {
                    samples.database_us.push(timing);
                }
            }
            Ok(reply) => {
                samples.response_body_bytes += reply.bytes;
                let error = if reply.status == 200 {
                    "rejected heartbeat items".into()
                } else {
                    format!("status {}", reply.status)
                };
                *samples.errors.entry(error).or_default() += 1;
            }
            Err(e) => *samples.errors.entry(format!("io: {e}")).or_default() += 1,
        };
        // Offline backlog: a share of the devices replays chunks of 30 links.
        let has_backlog = device % 100 < plan.backlog_percent;
        self.backlog_barrier.wait().await;
        if has_backlog {
            tokio::time::sleep(phase(device, 99, plan.interval_ms)).await;
            for chunk in 0..plan.backlog_chunks {
                let first = plan.backlog_start + chunk * LINKS_PER_CHUNK * WINDOW_MS;
                let seq = plan.seq_base + chunk * LINKS_PER_CHUNK + LINKS_PER_CHUNK - 1;
                let request = heartbeat(
                    &key,
                    device,
                    seq,
                    first,
                    LINKS_PER_CHUNK,
                    SyncMode::OfflineBuffered,
                );
                let body = serde_json::to_vec(&request).unwrap_or_default();
                let started = Instant::now();
                samples.request_body_bytes += body.len() as u64;
                let status = self.send(&mut conn, &token, body).await;
                record(
                    &mut samples,
                    status,
                    started.elapsed().as_micros() as u64,
                    Kind::Backlog,
                );
            }
        }
        // Realtime heartbeats. The first rounds are paced: each device sends at
        // its own random moment inside the interval (daemons are not in step).
        // The last rounds are bursts: every device sends at the same instant.
        let rt_seq = plan.seq_base + plan.backlog_chunks * LINKS_PER_CHUNK;
        for round in 0..plan.rounds + plan.burst_rounds {
            self.round_barrier.wait().await;
            let kind = if round < plan.rounds {
                Kind::Paced
            } else {
                Kind::Burst
            };
            if kind == Kind::Paced {
                tokio::time::sleep(phase(device, round, plan.interval_ms)).await;
            }
            let first = plan.realtime_start + round * WINDOW_MS;
            let request = heartbeat(&key, device, rt_seq + round, first, 1, SyncMode::Realtime);
            let body = serde_json::to_vec(&request).unwrap_or_default();
            let started = Instant::now();
            samples.request_body_bytes += body.len() as u64;
            let status = self.send(&mut conn, &token, body).await;
            record(
                &mut samples,
                status,
                started.elapsed().as_micros() as u64,
                kind,
            );
        }
        samples
    }
}

fn start_server(o: &Opts, db_url: &str, port: u16, dir: &std::path::Path) -> Result<Child, String> {
    let bin = o.server_bin.clone().unwrap_or_else(|| {
        let mut p = std::env::current_exe().unwrap_or_default();
        p.set_file_name(if cfg!(windows) {
            "traction-server.exe"
        } else {
            "traction-server"
        });
        p
    });
    let config = format!(
        "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
         database_url_env = \"TRACTION_DATABASE_URL\"\nbenchmark_timing = true\n\
         [auth]\nprovider = \"hackclub\"\nclient_id = \"traction-load\"\n\
         client_secret_env = \"TRACTION_LOAD_UNUSED_OIDC_SECRET\"\n[blob]\nlocal_dir = {:?}\n",
        dir.join("blobs").to_string_lossy()
    );
    let config_path = dir.join("traction-server.toml");
    std::fs::write(&config_path, config).map_err(|e| e.to_string())?;
    Command::new(&bin)
        .arg("--config")
        .arg(&config_path)
        .env("TRACTION_DATABASE_URL", db_url)
        // The load driver seeds device tokens and makes no OIDC requests.
        .env("TRACTION_LOAD_UNUSED_OIDC_SECRET", random_hex(32))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", bin.display()))
}

async fn table_bytes(pool: &PgPool, table: &str) -> Result<i64, String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COALESCE(SUM(pg_total_relation_size(inhrelid)), 0)::bigint FROM pg_inherits
         WHERE inhparent = '{table}'::regclass"
    )))
    .fetch_one(pool)
    .await
    .map_err(sql)
}

async fn run(o: Opts) -> Result<bool, String> {
    if let Some(base) = &o.mixed.base {
        return mixed::run_deployed(&o, base).await;
    }
    let (prefix, _) = o
        .database_url
        .rsplit_once('/')
        .ok_or("the database URL must end with /<database>")?;
    let name = format!("traction_load_{}", random_hex(6));
    let admin = connect_pool(&o.database_url, 1).await?;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .map_err(sql)?;
    let db_url = format!("{prefix}/{name}");
    let result = run_in(&o, &admin, prefix, &name, &db_url).await;
    if !o.keep_db {
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
        )))
        .execute(&admin)
        .await;
    }
    result
}

async fn run_in(
    o: &Opts,
    admin: &PgPool,
    prefix: &str,
    name: &str,
    db_url: &str,
) -> Result<bool, String> {
    let pool = connect_pool(db_url, 8).await?;
    let seeded = prepare(o, &pool).await?;
    if let Some(path) = &o.mixed.prepare_dataset {
        mixed::save_dataset(o, &seeded, path, name)?;
        return Ok(true);
    }
    if o.intervals_ms.len() == 1 {
        return run_stage(
            o,
            db_url,
            &pool,
            &seeded,
            o.intervals_ms[0],
            o.report.clone(),
        )
        .await;
    }

    // Postgres requires that no sessions are connected to the template.
    pool.close().await;
    let mut passed = true;
    for &interval in &o.intervals_ms {
        let stage = format!("{name}_{interval}");
        let stage_url = format!("{prefix}/{stage}");
        eprintln!("load: cloning the seeded database for the {interval} ms stage");
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {stage} TEMPLATE {name} STRATEGY FILE_COPY"
        )))
        .execute(admin)
        .await
        .map_err(sql)?;
        let report = o.report.as_ref().map(|path| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            path.with_file_name(format!("{stem}-{interval}ms.json"))
        });
        let result = match connect_pool(&stage_url, 8).await {
            Ok(pool) => {
                let result = run_stage(o, &stage_url, &pool, &seeded, interval, report).await;
                pool.close().await;
                result
            }
            Err(error) => Err(error),
        };
        if !o.keep_db {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DROP DATABASE {stage} WITH (FORCE)"
            )))
            .execute(admin)
            .await
            .map_err(sql)?;
        }
        match result {
            Ok(pass) => passed &= pass,
            Err(error) => {
                eprintln!("load: the {interval} ms stage failed: {error}");
                passed = false;
            }
        }
    }
    Ok(passed)
}

async fn prepare(o: &Opts, pool: &PgPool) -> Result<Seeded, String> {
    traction_server::migrate(pool)
        .await
        .map_err(|e| format!("migration: {e}"))?;
    let now = now_ms();
    traction_server::ensure_standard_partitions(pool, now)
        .await
        .map_err(sql)?;

    // The timeline: seeded month, then the offline backlog, then the bursts.
    let per = o.seed_buckets.div_ceil(o.devices).max(2);
    let seed_anchors = per.div_ceil(2);
    let tail_windows = o.backlog_chunks * LINKS_PER_CHUNK + o.rounds + o.burst_rounds + 2;
    let now_window = now / WINDOW_MS * WINDOW_MS;
    let seed_end = now_window - tail_windows * WINDOW_MS;
    let oldest = seed_end - per * (THIRTY_DAYS_MIN as u64 / per).max(2) * 60_000;
    traction_server::partition::ensure_months(
        pool,
        &[traction_server::partition::Month::of_ms(oldest)],
    )
    .await
    .map_err(sql)?;
    let plan = Plan {
        seq_base: seed_anchors,
        backlog_start: seed_end,
        realtime_start: seed_end + o.backlog_chunks * LINKS_PER_CHUNK * WINDOW_MS,
        rounds: o.rounds,
        burst_rounds: o.burst_rounds,
        interval_ms: o.intervals_ms[0],
        backlog_chunks: o.backlog_chunks,
        backlog_percent: o.backlog_percent,
    };

    let started = Instant::now();
    eprintln!("load: enrolling {} devices", o.devices);
    let scope = if o.mixed.enabled() {
        random_hex(32)
    } else {
        String::new()
    };
    enroll(pool, o.devices, &scope).await?;
    if o.mixed.enabled() {
        mixed::prepare(o, pool, &scope).await?;
    }
    eprintln!(
        "load: seeding about {} buckets ({per} per device)",
        per * o.devices
    );
    seed(pool, o, per, seed_end).await?;
    let seeded_buckets: i64 = sqlx::query_scalar("SELECT count(*) FROM work_buckets")
        .fetch_one(pool)
        .await
        .map_err(sql)?;
    sqlx::query("ANALYZE").execute(pool).await.map_err(sql)?;
    Ok(Seeded {
        plan,
        scope,
        buckets: seeded_buckets,
        seconds: started.elapsed().as_secs_f64(),
    })
}

async fn run_stage(
    o: &Opts,
    db_url: &str,
    pool: &PgPool,
    seeded: &Seeded,
    interval_ms: u64,
    report_path: Option<PathBuf>,
) -> Result<bool, String> {
    let plan = Plan {
        interval_ms,
        ..seeded.plan
    };
    let dir = tempfile_dir()?;
    let stage = async {
        if o.mixed.enabled() {
            mixed::refresh_fixture_profile_repo(pool, o.peak_devices).await?;
            let stack = mixed::Stack::start(o, db_url, &dir).await?;
            return measure(
                o,
                pool,
                seeded,
                plan,
                report_path,
                stack.target(),
                mixed::Measurement::Mixed(Some(&stack)),
            )
            .await;
        }
        let port = free_port()?;
        let child = mixed::Process::new(start_server(o, db_url, port, &dir)?);
        let addr = format!("127.0.0.1:{port}");
        wait_for_port(&addr).await?;
        measure(
            o,
            pool,
            seeded,
            plan,
            report_path,
            Target::Direct(addr),
            mixed::Measurement::Ingest(child.id()),
        )
        .await
    }
    .await;
    let _ = std::fs::remove_dir_all(&dir);
    stage
}

async fn wait_for_port(addr: &str) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(60), async {
        while TcpStream::connect(addr).await.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| "the server did not start".into())
}

async fn measure(
    o: &Opts,
    pool: &PgPool,
    seeded: &Seeded,
    plan: Plan,
    report_path: Option<PathBuf>,
    target: Target,
    measurement: mixed::Measurement<'_>,
) -> Result<bool, String> {
    let db_max_connections = traction_server::database_max_connections()?;
    let mixed_load = if let (mixed::Measurement::Mixed(stack), Target::Mixed(client)) =
        (&measurement, &target)
    {
        Some(mixed::Workload::new(o, seeded, plan, client.clone(), *stack).await?)
    } else {
        None
    };
    let sampler = match measurement {
        mixed::Measurement::Ingest(pid) => mixed::sample_ingest(pid),
        mixed::Measurement::Mixed(_) => mixed_load.as_ref().expect("mixed workload").sample(),
    };
    if let Some(load) = &mixed_load {
        tokio::time::sleep_until(load.start).await;
    }
    let driver = Arc::new(DeviceLoad {
        target,
        plan,
        scope: seeded.scope.clone(),
        backlog_barrier: Barrier::new(o.peak_devices as usize),
        round_barrier: Barrier::new(o.peak_devices as usize),
    });
    let load_started = Instant::now();
    let mut tasks = Vec::new();
    for d in 0..o.peak_devices {
        let driver = Arc::clone(&driver);
        tasks.push(tokio::spawn(async move { driver.device_task(d).await }));
    }
    let mut all = Samples::default();
    for task in tasks {
        let s = task.await.map_err(|e| e.to_string())?;
        all.realtime_us.extend(s.realtime_us);
        all.backlog_us.extend(s.backlog_us);
        all.burst_us.extend(s.burst_us);
        all.database_us.extend(s.database_us);
        all.request_body_bytes += s.request_body_bytes;
        all.response_body_bytes += s.response_body_bytes;
        for (k, v) in s.errors {
            *all.errors.entry(k).or_default() += v;
        }
    }
    let load_secs = load_started.elapsed().as_secs_f64();
    let (mixed_report, idle_rss, peak_rss) = if let Some(load) = mixed_load {
        let report = load.finish(pool, sampler).await?;
        let (idle, peak) = (report.idle_axum_mib, report.peak_axum_mib);
        (Some(report), idle, peak)
    } else {
        let sample = sampler.finish().await?;
        (None, sample.idle_axum_mib, sample.peak_axum_mib)
    };
    let mut combined: Vec<u64> = all
        .realtime_us
        .iter()
        .chain(&all.backlog_us)
        .copied()
        .collect();
    combined.sort_unstable();
    all.realtime_us.sort_unstable();
    all.backlog_us.sort_unstable();
    all.burst_us.sort_unstable();
    let (mut acquire, mut transaction): (Vec<u64>, Vec<u64>) = all.database_us.into_iter().unzip();
    acquire.sort_unstable();
    transaction.sort_unstable();
    let p95 = percentile(&combined, 0.95);
    let errors: u64 = all.errors.values().sum();

    // Bytes per bucket, measured over everything the buckets drag along.
    let mut tables = BTreeMap::new();
    for t in [
        "work_buckets",
        "activity_rollups",
        "anchors",
        "timeline_marks",
    ] {
        tables.insert(t, table_bytes(pool, t).await?);
    }
    let total: i64 = tables.values().sum();
    let buckets: i64 = sqlx::query_scalar("SELECT count(*) FROM work_buckets")
        .fetch_one(pool)
        .await
        .map_err(sql)?;
    let bytes_per_bucket = total as f64 / buckets.max(1) as f64;

    let interval_ms = plan.interval_ms;
    let backlog_devices = (0..o.peak_devices)
        .filter(|d| d % 100 < plan.backlog_percent)
        .count() as u64;
    let expected_paced = o.peak_devices * plan.rounds + backlog_devices * plan.backlog_chunks;
    let expected_burst = o.peak_devices * plan.burst_rounds;
    let pass = errors == 0
        && combined.len() as u64 == expected_paced
        && all.burst_us.len() as u64 == expected_burst
        && p95 < o.max_p95_ms
        && peak_rss.is_some_and(|rss| rss < o.max_rss_mb)
        && mixed_report.as_ref().is_none_or(|r| r.pass);

    let report = serde_json::json!({
        "gate": "Gate 1",
        "pass": pass,
        "limits": { "max_p95_ms": o.max_p95_ms, "max_rss_mb": o.max_rss_mb },
        "scale": {
            "enrolled_devices": o.devices,
            "peak_concurrent_devices": o.peak_devices,
            "seeded_buckets": seeded.buckets,
            "paced_rounds": o.rounds,
            "burst_rounds": o.burst_rounds,
            "paced_interval_ms": interval_ms,
            "offered_paced_requests_per_sec": o.peak_devices as f64 * 1000.0 / interval_ms as f64,
            "real_world_peak_requests_per_sec": o.peak_devices as f64 / 120.0,
            "backlog_chunks_per_device": o.backlog_chunks,
            "backlog_device_percent": o.backlog_percent,
            "links_per_backlog_chunk": LINKS_PER_CHUNK,
        },
        "ingest_ms": {
            "requests": combined.len(),
            "expected_paced_including_backlog": expected_paced,
            "expected_burst": expected_burst,
            "paced_requests_per_elapsed_sec": combined.len() as f64 / load_secs,
            "all_requests_per_elapsed_sec": (combined.len() + all.burst_us.len()) as f64 / load_secs,
            "request_body_bytes": all.request_body_bytes,
            "response_body_bytes": all.response_body_bytes,
            "p50": percentile(&combined, 0.50),
            "p95": p95,
            "p99": percentile(&combined, 0.99),
            "max": percentile(&combined, 1.0),
            "realtime_p95": percentile(&all.realtime_us, 0.95),
            "backlog_p95": percentile(&all.backlog_us, 0.95),
            "burst_requests": all.burst_us.len(),
            "burst_p95_informational": percentile(&all.burst_us, 0.95),
        },
        "errors": { "count": errors, "by_kind": all.errors },
        "postgres_ms": {
            "requests": acquire.len(),
            "max_connections": db_max_connections,
            "pool_acquire_p95": percentile(&acquire, 0.95),
            "transaction_p50": percentile(&transaction, 0.50),
            "transaction_p95": percentile(&transaction, 0.95),
            "transaction_p99": percentile(&transaction, 0.99),
        },
        "server_rss_mb": { "idle": idle_rss, "peak": peak_rss },
        "mixed": mixed_report.map(|r| r.data),
        "postgres_bytes": {
            "by_table": tables,
            "total": total,
            "buckets": buckets,
            "bytes_per_bucket_all_in": bytes_per_bucket,
        },
        "timing_sec": { "enroll_and_seed": seeded.seconds, "load": load_secs },
        "ingest_samples_us": { "realtime": all.realtime_us, "offline_backlog": all.backlog_us, "synchronized_burst": all.burst_us },
        "environment": { "os": std::env::consts::OS, "arch": std::env::consts::ARCH },
    });
    let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    if o.mixed.enabled() && report_path.is_some() {
        println!(
            "load: {interval_ms} ms stage, pass={pass}, ingest p95={p95:.2} ms, Axum RSS={peak_rss:?} MiB"
        );
    } else {
        println!("{text}");
    }
    if let Some(path) = report_path {
        std::fs::write(path, &text).map_err(|e| format!("cannot write the report: {e}"))?;
    }
    Ok(pass)
}

fn tempfile_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("traction-load-{}", random_hex(6)));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn free_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| e.to_string())
}

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--serve-mixed-fixture") {
        return match mixed::serve_fixture().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("load fixture: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let opts = match parse_opts() {
        Ok(o) => o,
        Err(message) => {
            eprintln!("load: {message}");
            return ExitCode::from(2);
        }
    };
    match run(opts).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("load: Gate 1 FAILED (see the report)");
            ExitCode::FAILURE
        }
        Err(message) => {
            eprintln!("load: {message}");
            ExitCode::FAILURE
        }
    }
}
