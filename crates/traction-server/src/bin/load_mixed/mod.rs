//! Step 6 mixed-load fixture and client. The production server has no fixture routes.
mod resources;
pub(super) use resources::{Sampler, sample_ingest};
mod storage;
mod web;

#[cfg(not(test))]
#[path = "../../../tests/common/github.rs"]
mod github;
#[cfg(test)]
#[path = "../../../tests/common/mod.rs"]
mod test_support;
#[cfg(test)]
use test_support::github;
#[cfg(test)]
mod tests;

use super::*;
use axum::http::{Method, StatusCode};
use reqwest::{Response, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use tokio::sync::watch;
use tokio::task::JoinHandle;

const VERSION: &str = "mixed-v1";
const BUCKET: &str = "traction-load";
const FIXTURE_REPO_ID: i64 = 1_296_269;
pub(super) const SUBMISSIONS: u64 = 6;

#[derive(Default)]
pub(super) struct Options {
    pub base: Option<Url>,
    pub prepare_dataset: Option<PathBuf>,
    dataset: Option<PathBuf>,
    standalone: Option<PathBuf>,
    frames: Option<PathBuf>,
    revision: Option<String>,
    s3_backend: Option<Url>,
    object_dir: Option<PathBuf>,
    fixture_smoke: bool,
    object_operations: Option<PathBuf>,
    postgres_pid: Option<u32>,
    object_store_pid: Option<u32>,
    axum_pid: Option<u32>,
    next_pid: Option<u32>,
    proxy_pid: Option<u32>,
}

fn origin(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|_| "invalid origin")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("expected a bare HTTP(S) origin".into());
    }
    Ok(url)
}

impl Options {
    pub fn parse(
        &mut self,
        flag: &str,
        value: &mut impl FnMut() -> Result<String, String>,
    ) -> Result<(), String> {
        let pid = |s: String| {
            s.parse::<u32>()
                .ok()
                .filter(|&p| p > 1)
                .ok_or("invalid PID")
        };
        match flag {
            "--base-url" => self.base = Some(origin(&value()?)?),
            "--prepare-dataset" => self.prepare_dataset = Some(value()?.into()),
            "--dataset" => self.dataset = Some(value()?.into()),
            "--standalone" => self.standalone = Some(value()?.into()),
            "--frames" => self.frames = Some(value()?.into()),
            "--revision" => self.revision = Some(value()?),
            "--s3-backend" => self.s3_backend = Some(origin(&value()?)?),
            "--object-dir" => self.object_dir = Some(value()?.into()),
            "--fixture-smoke" => self.fixture_smoke = true,
            "--object-operations" => self.object_operations = Some(value()?.into()),
            "--postgres-pid" => self.postgres_pid = Some(pid(value()?)?),
            "--object-store-pid" => self.object_store_pid = Some(pid(value()?)?),
            "--axum-pid" => self.axum_pid = Some(pid(value()?)?),
            "--next-pid" => self.next_pid = Some(pid(value()?)?),
            "--proxy-pid" => self.proxy_pid = Some(pid(value()?)?),
            _ => return Err(format!("unknown flag {flag}")),
        }
        Ok(())
    }

    pub fn enabled(&self) -> bool {
        self.standalone.is_some() || self.prepare_dataset.is_some() || self.base.is_some()
    }

    pub fn validate(&self, o: &Opts) -> Result<(), String> {
        if !self.enabled() {
            return Ok(());
        }
        if o.devices
            < o.peak_devices
                + web::owners(o.intervals_ms.iter().copied().min().unwrap())
                + SUBMISSIONS
        {
            return Err("dataset needs additional devices for owner SSE and submissions".into());
        }
        if self.prepare_dataset.is_some() {
            if !o.keep_db || self.base.is_some() || self.standalone.is_some() {
                return Err(
                    "--prepare-dataset requires --keep-db and creates a fresh database".into(),
                );
            }
            return Ok(());
        }
        if self.frames.is_none()
            || self
                .revision
                .as_ref()
                .is_none_or(|r| r.len() != 40 || !r.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("mixed load requires --frames and --revision (40 hex characters)".into());
        }
        if self.base.is_some() {
            if self.dataset.is_none() || o.intervals_ms.len() != 1 || self.standalone.is_some() {
                return Err("--base-url requires --dataset and exactly one stage".into());
            }
        } else if !self.fixture_smoke && self.s3_backend.is_none() {
            return Err("mixed evidence requires --s3-backend".into());
        }
        if let Some(backend) = &self.s3_backend
            && (backend.scheme() != "http"
                || backend.host_str() != Some("127.0.0.1")
                || self.object_dir.is_none())
        {
            return Err("fixture S3 requires a loopback HTTP origin and --object-dir".into());
        }
        if !self.fixture_smoke && (self.postgres_pid.is_none() || self.object_store_pid.is_none()) {
            return Err("mixed evidence requires --postgres-pid and --object-store-pid".into());
        }
        if self.base.is_some()
            && (self.fixture_smoke
                || self.axum_pid.is_none()
                || self.next_pid.is_none()
                || self.object_dir.is_none()
                || self.object_operations.is_none())
        {
            return Err("deployed evidence requires the local server PIDs, --object-dir and --object-operations".into());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Dataset {
    format: String,
    database: String,
    devices: u64,
    peak_devices: u64,
    seed_buckets: u64,
    seeded: Seeded,
}

pub(super) fn save_dataset(
    o: &Opts,
    seeded: &Seeded,
    path: &Path,
    name: &str,
) -> Result<(), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    let dataset = Dataset {
        format: VERSION.into(),
        database: name.into(),
        devices: o.devices,
        peak_devices: o.peak_devices,
        seed_buckets: o.seed_buckets,
        seeded: Seeded {
            plan: seeded.plan,
            scope: seeded.scope.clone(),
            buckets: seeded.buckets,
            seconds: seeded.seconds,
        },
    };
    file.write_all(&serde_json::to_vec(&dataset).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    eprintln!("load: prepared fixture database {name}");
    Ok(())
}

pub(super) async fn run_deployed(o: &Opts, base: &Url) -> Result<bool, String> {
    let data =
        std::fs::read(o.mixed.dataset.as_ref().expect("validated")).map_err(|e| e.to_string())?;
    let data: Dataset = serde_json::from_slice(&data).map_err(|_| "invalid fixture dataset")?;
    if data.format != VERSION
        || data.seeded.scope.len() != 64
        || data.devices != o.devices
        || data.peak_devices != o.peak_devices
        || data.seed_buckets != o.seed_buckets
        || data.seeded.plan.rounds != o.rounds
        || data.seeded.plan.burst_rounds != o.burst_rounds
        || data.seeded.plan.backlog_percent != o.backlog_percent
        || data.seeded.plan.backlog_chunks != o.backlog_chunks
    {
        return Err("dataset does not match the requested workload".into());
    }
    let pool = connect_pool(&o.database_url, 2).await?;
    let (name, scoped, first_window_count): (String, bool, i64) = sqlx::query_as(
        "SELECT current_database(), EXISTS(SELECT 1 FROM devices WHERE id='ld0' AND token_hash=$1),
                (SELECT count(*) FROM anchors WHERE device_id='ld0' AND seq >= $2)",
    )
    .bind(hash_secret(&token_of(0, &data.seeded.scope)).as_slice())
    .bind(data.seeded.plan.seq_base as i64)
    .fetch_one(&pool)
    .await
    .map_err(sql)?;
    if name != data.database || !scoped || first_window_count != 0 {
        return Err("base URL mode requires its own fresh, matching fixture database".into());
    }
    let plan = Plan {
        interval_ms: o.intervals_ms[0],
        ..data.seeded.plan
    };
    let client = Client::new(base.clone())?;
    // Verify that the origin knows the scoped identities before load starts.
    web::preflight(&client, &data.seeded.scope, o.peak_devices).await?;
    measure(
        o,
        &pool,
        &data.seeded,
        plan,
        o.report.clone(),
        Target::Mixed(client),
        Measurement::Mixed(None),
    )
    .await
}

pub(super) async fn prepare(o: &Opts, pool: &PgPool, scope: &str) -> Result<(), String> {
    let expires = now_ms() as i64 + 2 * 60 * 60 * 1000;
    let count = web::owners(o.intervals_ms.iter().copied().min().unwrap());
    for d in o.peak_devices..o.peak_devices + count {
        sqlx::query(
            "INSERT INTO owner_sessions (token_hash, user_id, expires_at_ms) VALUES ($1,$2,$3)",
        )
        .bind(hash_secret(&web::owner_token(scope, d)).as_slice())
        .bind(format!("lu{d}"))
        .bind(expires)
        .execute(pool)
        .await
        .map_err(sql)?;
    }
    sqlx::query("UPDATE users SET public_handle = $1 WHERE id = $2")
        .bind(format!("builder-{:032x}", o.peak_devices))
        .bind(format!("lu{}", o.peak_devices))
        .execute(pool)
        .await
        .map_err(sql)?;
    let checked = now_ms() as i64;
    sqlx::query("INSERT INTO repo_sharing_checks VALUES ($1, FALSE, $2)")
        .bind(FIXTURE_REPO_ID)
        .bind(checked)
        .execute(pool)
        .await
        .map_err(sql)?;
    // A fresh, public link whose live eligibility is rechecked at completion.
    // Submission devices have no seeded rows or anchors, so every signed row
    // and matching Anchor seen by the verifier came through the public origin.
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         SELECT user_id, project_id, $3, $4, $5, $2, FALSE, $2
         FROM projects WHERE user_id = ANY($1)",
    )
    .bind(
        (o.devices - SUBMISSIONS..o.devices)
            .chain([o.peak_devices])
            .map(|d| format!("lu{d}"))
            .collect::<Vec<_>>(),
    )
    .bind(checked)
    .bind(FIXTURE_REPO_ID)
    .bind(github::REPO)
    .bind(github::INSTALLATION_ID)
    .execute(pool)
    .await
    .map_err(sql)?;
    Ok(())
}

/// The local stage can inherit a public check from before the long seed and
/// clone. Renew only the known public profile fixture and its repository check.
pub(super) async fn refresh_fixture_profile_repo(
    pool: &PgPool,
    profile_device: u64,
) -> Result<(), String> {
    sqlx::query(
        "WITH checked_link AS (
             UPDATE linked_repos l SET checked_at_ms = $1
             FROM repo_sharing_checks r
             WHERE l.user_id = $2 AND l.project_id = $3 AND l.github_repo_id = $4
               AND l.full_name = $5 AND l.installation_id = $6
               AND l.github_repo_id = r.github_repo_id
               AND NOT l.repo_private AND NOT r.repo_private
               AND l.checked_at_ms > 0 AND r.checked_at_ms > 0
             RETURNING l.github_repo_id
         )
         UPDATE repo_sharing_checks r SET checked_at_ms = $1
         FROM checked_link l WHERE r.github_repo_id = l.github_repo_id",
    )
    .bind(now_ms() as i64)
    .bind(format!("lu{profile_device}"))
    .bind(project_of(profile_device))
    .bind(FIXTURE_REPO_ID)
    .bind(github::REPO)
    .bind(github::INSTALLATION_ID)
    .execute(pool)
    .await
    .map_err(sql)?;
    Ok(())
}

#[derive(Clone)]
pub(super) struct Client {
    base: Url,
    http: reqwest::Client,
}

impl Client {
    fn new(base: Url) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .http1_only()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2000)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { base, http })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, self.base.join(path).expect("valid workload path"))
    }

    async fn ingest_reply(&self, token: &str, body: Vec<u8>) -> Result<(Response, u64), String> {
        let bytes = body.len() as u64;
        let result = self
            .request(Method::POST, "/v1/anchors")
            .bearer_auth(token)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(http_error)?;
        Ok((result, bytes))
    }

    pub async fn ingest(&self, token: &str, body: Vec<u8>) -> std::io::Result<PostReply> {
        let error = std::io::Error::other;
        let (reply, _) = self.ingest_reply(token, body).await.map_err(error)?;
        let status = reply.status().as_u16();
        let database_timing = reply
            .headers()
            .get("server-timing")
            .and_then(|h| h.to_str().ok())
            .and_then(database_timing);
        let body = reply.bytes().await.map_err(http_error).map_err(error)?;
        Ok(PostReply {
            status,
            database_timing,
            bytes: body.len() as u64,
            accepted: serde_json::from_slice::<traction_core::sync::HeartbeatResponse>(&body)
                .is_ok_and(|r| r.rejected.is_empty()),
        })
    }
}

fn http_error(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

pub(super) struct Process(Child);

impl Process {
    pub fn new(child: Child) -> Self {
        Self(child)
    }
    pub fn id(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) struct Stack {
    target: Target,
    axum: Process,
    next: Process,
    operations: Option<PathBuf>,
    object_dir: PathBuf,
}

impl Stack {
    pub async fn start(o: &Opts, db_url: &str, dir: &Path) -> Result<Self, String> {
        let entry = o
            .mixed
            .standalone
            .as_ref()
            .expect("validated")
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !entry.is_file() {
            return Err("--standalone must point to the packaged apps/web/server.js".into());
        }
        let public_dir = entry.parent().expect("absolute entry").join("public/legal");
        let notice = std::fs::read(public_dir.join("web-dependencies.json"))
            .map_err(|e| format!("packaged web revision: {e}"))?;
        let notice: Value = serde_json::from_slice(&notice)
            .map_err(|_| "invalid packaged web dependency notice")?;
        if notice["revision"].as_str() != o.mixed.revision.as_deref() {
            return Err("standalone package revision differs from --revision".into());
        }
        let port = free_port()?;
        let web_port = free_port()?;
        let public = format!("http://127.0.0.1:{port}");
        let app_key = dir.join("fixture-app.pem");
        std::fs::write(&app_key, github::APP_KEY_PEM).map_err(|e| e.to_string())?;
        let config_path = dir.join("server.toml");
        let blob = if o.mixed.s3_backend.is_some() {
            format!(
                "provider = \"r2\"\nr2_endpoint = {public:?}\nr2_bucket = {BUCKET:?}\nr2_region = \"us-east-1\""
            )
        } else {
            format!("local_dir = {:?}", dir.join("blobs").to_string_lossy())
        };
        std::fs::write(&config_path, format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = {public:?}\nweb_port = {web_port}\nbenchmark_timing = true\n\
             [auth]\nprovider = \"hackclub\"\nclient_id = \"traction-load\"\nclient_secret_env = \"TRACTION_LOAD_UNUSED_OIDC_SECRET\"\n\
             [github]\napp_id = {:?}\nprivate_key_file = {:?}\n[blob]\n{blob}\n",
             github::APP_ID, app_key.to_string_lossy()
        )).map_err(|e| e.to_string())?;
        let next = Process::new(
            Command::new("node")
                .arg(&entry)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .current_dir(entry.parent().expect("absolute entry"))
                .env("HOSTNAME", "127.0.0.1")
                .env("PORT", web_port.to_string())
                .env("NEXT_TELEMETRY_DISABLED", "1")
                .env("TRACTION_AXUM_PORT", port.to_string())
                .stdout(Stdio::null())
                .spawn()
                .map_err(|e| format!("standalone: {e}"))?,
        );
        let operations = dir.join("operations.jsonl");
        let mut server = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        server
            .arg("--serve-mixed-fixture")
            .arg(config_path)
            .env("TRACTION_DATABASE_URL", db_url)
            .env("TRACTION_LOAD_UNUSED_OIDC_SECRET", random_hex(32));
        if let Some(backend) = &o.mixed.s3_backend {
            server.arg(backend.as_str()).arg(&operations);
        }
        let axum = Process::new(server.spawn().map_err(|e| format!("Axum fixture: {e}"))?);
        wait_for_port(&format!("127.0.0.1:{web_port}")).await?;
        wait_for_port(&format!("127.0.0.1:{port}")).await?;
        Ok(Self {
            target: Target::Mixed(Client::new(origin(&public)?)?),
            axum,
            next,
            operations: o.mixed.s3_backend.as_ref().map(|_| operations),
            object_dir: o
                .mixed
                .object_dir
                .clone()
                .unwrap_or_else(|| dir.join("blobs")),
        })
    }

    pub fn target(&self) -> Target {
        self.target.clone()
    }
}

// The fixture adds only a loopback S3 relay to the production router. SigV4
// sees the original authority and path, including the signed length.
pub(super) async fn serve_fixture() -> Result<(), String> {
    let mut args = std::env::args().skip(2);
    let path = args.next().ok_or("fixture needs config")?;
    let mut cfg =
        traction_server::config::Config::load(Path::new(&path)).map_err(|e| e.to_string())?;
    let bind: std::net::SocketAddr = cfg.server.bind.parse().map_err(|_| "invalid bind")?;
    if !bind.ip().is_loopback() {
        return Err("fixture requires loopback".into());
    }
    let github = github::start().await;
    cfg.github.api_base_url = github.base.clone();
    let mut router = traction_server::app::router(traction_server::start(cfg).await?);
    if let Some(backend) = args.next() {
        let backend = origin(&backend)?;
        if backend.scheme() != "http" || backend.host_str() != Some("127.0.0.1") {
            return Err("fixture S3 requires loopback".into());
        }
        let path = args.next().ok_or("missing operations log")?;
        router = router.merge(storage::relay(backend, &path)?);
    }
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| e.to_string())?;
    axum::serve(listener, router)
        .await
        .map_err(|e| e.to_string())
}

pub(super) enum Measurement<'a> {
    Ingest(u32),
    Mixed(Option<&'a Stack>),
}

pub(super) struct Workload {
    pub start: tokio::time::Instant,
    stop: watch::Sender<bool>,
    web: JoinHandle<Value>,
    owners: Vec<JoinHandle<Result<web::SseMetrics, String>>>,
    storage: JoinHandle<Vec<Result<storage::Submitted, String>>>,
    settings: Value,
    resource_roots: BTreeMap<&'static str, u32>,
    operations: Option<PathBuf>,
    object_dir: Option<PathBuf>,
    require_evidence: bool,
}

pub(super) struct Report {
    pub pass: bool,
    pub idle_axum_mib: Option<f64>,
    pub peak_axum_mib: Option<f64>,
    pub data: Value,
}

impl Workload {
    pub async fn new(
        o: &Opts,
        seeded: &Seeded,
        plan: Plan,
        client: Client,
        stack: Option<&Stack>,
    ) -> Result<Self, String> {
        let opts = &o.mixed;
        let owner_count = web::owners(plan.interval_ms);
        let page_rate = web::page_rate(plan.interval_ms);
        let frames = storage::load_frames(opts.frames.as_ref().expect("validated"))?;
        let profile = web::preflight(&client, &seeded.scope, o.peak_devices).await?;
        let (stop, running) = watch::channel(false);
        let start = tokio::time::Instant::now() + Duration::from_millis(200);
        let mut resource_roots = BTreeMap::from([("generator", std::process::id())]);
        for (name, pid) in [
            ("axum", stack.map(|s| s.axum.id()).or(opts.axum_pid)),
            ("next", stack.map(|s| s.next.id()).or(opts.next_pid)),
            ("postgres", opts.postgres_pid),
            ("object_store", opts.object_store_pid),
            ("public_edge_proxy", opts.proxy_pid),
        ] {
            if let Some(pid) = pid {
                resource_roots.insert(name, pid);
            }
        }
        let expected_buckets = o.seed_buckets.div_ceil(o.devices).max(2);
        let first_owner = o.peak_devices;
        let first_window = plan.realtime_start;
        let mut owners = Vec::new();
        for index in 0..owner_count {
            let client = client.clone();
            let scope = seeded.scope.clone();
            let running = running.clone();
            owners.push(tokio::spawn(async move {
                tokio::time::sleep_until(start).await;
                web::Owner {
                    client,
                    scope,
                    device: first_owner + index,
                    seeded_buckets: expected_buckets,
                    plan,
                    index,
                }
                .run(running)
                .await
            }));
        }
        let web_client = client.clone();
        let scope = seeded.scope.clone();
        let web_scope = scope.clone();
        let first_submission = o.devices - SUBMISSIONS;
        let spacing = (plan.interval_ms * plan.rounds / (SUBMISSIONS + 1)).clamp(450, 5500);
        Ok(Self {
            start,
            web: tokio::spawn(async move {
                tokio::time::sleep_until(start).await;
                web::pages(
                    web_client,
                    web_scope,
                    first_owner,
                    owner_count,
                    profile,
                    page_rate,
                    running,
                )
                .await
            }),
            storage: tokio::spawn(async move {
                tokio::time::sleep_until(start).await;
                storage::submit_mix(
                    client,
                    scope,
                    first_submission,
                    first_window,
                    frames,
                    spacing,
                )
                .await
            }),
            stop,
            owners,
            resource_roots,
            settings: json!({
                "dataset": VERSION, "phase_seed": {"device_multiplier": 2_654_435_761_u64, "round_multiplier": 40_503, "mix_multiplier": 0x9E37_79B9_u64},
                "revision": opts.revision, "public_origin": "Axum", "http": "HTTP/1.1, identity encoding",
                "profile": if plan.interval_ms > 4000 { "normal" } else { "peak" },
                "page_visits_per_sec": page_rate, "owner_sse_connections": owner_count,
                "owner_accounts": o.devices, "devices": o.devices, "submission_devices": SUBMISSIONS,
                "object_store": if stack.is_some() && opts.s3_backend.is_none() { "local filesystem smoke" } else { "S3-compatible" },
                "fixture_smoke": opts.fixture_smoke,
                "fixture_seed_end_unix_ms": plan.backlog_start,
                "submitted_archive_start_spacing_ms": spacing,
                "proxy": { "web_upstream": "loopback HTTP", "client_protocol": "HTTP/1.1",
                    "s3_upload": "same origin signed path", "separate_public_edge": opts.proxy_pid.is_some() },
                "archive_corpus": "scripts/load-frames.mjs, 36 at 1280x720 quality 0.15, 9 at 1600x900 quality 0.5",

                "decision_engine": if stack.is_some() { "heuristic" } else { "deployed configuration" },
                "web_asset_policy": "cold page visits, all same-origin link/script assets referenced by HTML",
                "sse_policy": "connected refresh; disconnect, ingest while away, reconnect and recover totals",
                "versions": resources::versions(),
            }),
            operations: stack
                .and_then(|s| s.operations.clone())
                .or_else(|| opts.object_operations.clone()),
            object_dir: stack
                .map(|s| s.object_dir.clone())
                .or_else(|| opts.object_dir.clone()),
            require_evidence: !opts.fixture_smoke,
        })
    }

    pub fn sample(&self) -> Sampler {
        resources::Sampler::start(self.resource_roots.clone())
    }

    pub async fn finish(self, pool: &PgPool, sampler: Sampler) -> Result<Report, String> {
        // Submissions and SSE assertions get a bounded drain while web load
        // continues. The resource samples cover the drain as well.
        let results = self.storage.await;
        let _ = self.stop.send(true);
        let mut sse = Vec::new();
        let mut errors = Vec::new();
        for owner in self.owners {
            match owner.await.map_err(|e| e.to_string())? {
                Ok(result) => sse.push(result),
                Err(error) => errors.push(error),
            }
        }
        let web = self.web.await.map_err(|e| e.to_string())?;
        let resources = sampler.finish().await?;
        let storage = storage::verify(
            pool,
            results.map_err(|e| e.to_string())?,
            self.operations.as_deref(),
            self.object_dir.as_deref(),
        )
        .await?;
        let db = resources::postgres(pool).await?;
        let pass = errors.is_empty()
            && web["pass"] == true
            && storage["pass"] == true
            && (!self.require_evidence
                || (resources.full_host && resources.peak_axum_mib.is_some()));
        Ok(Report {
            pass,
            idle_axum_mib: resources.idle_axum_mib,
            peak_axum_mib: resources.peak_axum_mib,
            data: json!({ "pass": pass, "settings": self.settings, "resources": resources.data,
                "postgres": db, "web": web, "sse": web::sse_report(sse, errors),
                "submissions": storage }),
        })
    }
}
