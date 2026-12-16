use super::*;
use futures_util::StreamExt;
use std::collections::BTreeSet;
use tokio::task::JoinSet;

pub(super) fn owners(interval_ms: u64) -> u64 {
    if interval_ms > 4000 { 24 } else { 96 }
}

pub(super) fn page_rate(interval_ms: u64) -> u64 {
    if interval_ms > 4000 { 2 } else { 8 }
}

pub(super) fn owner_token(scope: &str, d: u64) -> String {
    hex_encode(&hash_secret(&format!("{scope}:owner:{d}")))
}

fn cookie(client: &Client, scope: &str, d: u64) -> String {
    let prefix = if client.base.scheme() == "https" {
        "__Host-"
    } else {
        ""
    };
    format!("{prefix}traction_owner={}", owner_token(scope, d))
}

pub(super) async fn preflight(client: &Client, scope: &str, d: u64) -> Result<String, String> {
    let res = client
        .request(Method::GET, "/auth/session")
        .header("cookie", cookie(client, scope, d))
        .send()
        .await
        .map_err(http_error)?;
    let owner: Value = response(res, StatusCode::OK).await?.0;
    if owner["display_name"] != format!("lu{d}") {
        return Err("fixture owner session does not match the workload".into());
    }
    let res = client
        .request(Method::GET, "/api/owner/live")
        .send()
        .await
        .map_err(http_error)?;
    if res.status() != StatusCode::UNAUTHORIZED {
        return Err("anonymous live connection was not refused".into());
    }
    // The fixture handle is deterministic and independent of a user's login.
    Ok(format!("/u/builder-{d:032x}"))
}

pub(super) async fn response<T: serde::de::DeserializeOwned>(
    res: Response,
    expected: StatusCode,
) -> Result<(T, u64), String> {
    if res.status() != expected {
        return Err(format!("expected {expected}, received {}", res.status()));
    }
    let bytes = res.bytes().await.map_err(http_error)?;
    let value = serde_json::from_slice(&bytes).map_err(|_| "invalid response JSON")?;
    Ok((value, bytes.len() as u64))
}

#[derive(Default, Serialize)]
pub(super) struct SseMetrics {
    connections: u64,
    reconnects: u64,
    refresh_events: u64,
    keepalive_events: u64,
    body_bytes: u64,
    snapshot_responses: u64,
    snapshot_body_bytes: u64,
    update_to_refresh_us: u64,
    update_to_totals_us: u64,
    reconnect_to_totals_us: u64,
    heartbeat_request_body_bytes: u64,
    heartbeat_response_body_bytes: u64,
    connected_us: u64,
    expected_human_active_sec: u64,
}

struct Stream {
    chunks: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = reqwest::Result<axum::body::Bytes>> + Send>,
    >,
    pending: Vec<u8>,
    started: Instant,
}

impl Stream {
    async fn open(client: &Client, cookie: &str, m: &mut SseMetrics) -> Result<Self, String> {
        let started = Instant::now();
        let res = client
            .request(Method::GET, "/api/owner/live")
            .header("cookie", cookie)
            .header("accept", "text/event-stream")
            .send()
            .await
            .map_err(http_error)?;
        if res.status() != StatusCode::OK
            || !res
                .headers()
                .get("content-type")
                .is_some_and(|h| h.as_bytes().starts_with(b"text/event-stream"))
        {
            return Err(format!("owner SSE refused: {}", res.status()));
        }
        m.connections += 1;
        Ok(Self {
            chunks: Box::pin(res.bytes_stream()),
            pending: Vec::new(),
            started,
        })
    }

    // Keep partial chunks across a cancelled select so measurement remains
    // correct if the stop signal and a keepalive arrive together.
    async fn event(&mut self, m: &mut SseMetrics) -> Result<bool, String> {
        loop {
            if let Some(end) = self.pending.windows(2).position(|p| p == b"\n\n") {
                let event: Vec<_> = self.pending.drain(..end + 2).collect();
                if event.starts_with(b":") {
                    m.keepalive_events += 1;
                    return Ok(false);
                }
                if event.starts_with(b"event: refresh\n") {
                    m.refresh_events += 1;
                    return Ok(true);
                }
                return Err("unexpected owner SSE event".into());
            }
            let chunk = self
                .chunks
                .next()
                .await
                .ok_or("owner SSE closed")?
                .map_err(http_error)?;
            m.body_bytes += chunk.len() as u64;
            self.pending.extend_from_slice(&chunk);
        }
    }

    async fn refresh(&mut self, m: &mut SseMetrics) -> Result<(), String> {
        tokio::time::timeout(Duration::from_secs(20), async {
            while !self.event(m).await? {}
            Ok(())
        })
        .await
        .map_err(|_| "owner refresh deadline")?
    }

    fn close(self, m: &mut SseMetrics) {
        m.connected_us += self.started.elapsed().as_micros() as u64;
    }
}

async fn snapshot(
    client: &Client,
    cookie: &str,
    m: &mut SseMetrics,
    buckets: u64,
) -> Result<(), String> {
    let res = client
        .request(Method::GET, "/api/owner/dashboard")
        .header("cookie", cookie)
        .send()
        .await
        .map_err(http_error)?;
    let (data, bytes): (Value, _) = response(res, StatusCode::OK).await?;
    m.snapshot_responses += 1;
    m.snapshot_body_bytes += bytes;
    if data["totals"]
        != json!({
            "human_active_sec": buckets * 40,
            "agent_compute_sec": buckets * 20,
            "struggle_credit_sec": buckets * 20
        })
    {
        return Err(format!(
            "owner totals differ from expected totals for {buckets} buckets"
        ));
    }
    m.expected_human_active_sec = buckets * 40;
    Ok(())
}

async fn update(
    client: &Client,
    scope: &str,
    d: u64,
    plan: Plan,
    i: u64,
    m: &mut SseMetrics,
) -> Result<(), String> {
    let req = heartbeat(
        &key_for(d, scope),
        d,
        plan.seq_base + i,
        plan.realtime_start + i * WINDOW_MS,
        1,
        SyncMode::Realtime,
    );
    let body = serde_json::to_vec(&req).map_err(|e| e.to_string())?;
    let (reply, bytes) = client.ingest_reply(&token_of(d, scope), body).await?;
    let (result, reply_bytes): (traction_core::sync::HeartbeatResponse, _) =
        response(reply, StatusCode::OK).await?;
    if !result.rejected.is_empty() {
        return Err("owner heartbeat rejected rows".into());
    }
    m.heartbeat_request_body_bytes += bytes;
    m.heartbeat_response_body_bytes += reply_bytes;
    Ok(())
}

pub(super) struct Owner {
    pub client: Client,
    pub scope: String,
    pub device: u64,
    pub seeded_buckets: u64,
    pub plan: Plan,
    pub index: u64,
}

impl Owner {
    pub async fn run(self, mut stop: watch::Receiver<bool>) -> Result<SseMetrics, String> {
        let Self {
            client,
            scope,
            device,
            seeded_buckets,
            plan,
            index,
        } = self;
        let mut m = SseMetrics::default();
        let cookie = cookie(&client, &scope, device);
        let mut stream = Stream::open(&client, &cookie, &mut m).await?;
        stream.refresh(&mut m).await?;
        snapshot(&client, &cookie, &mut m, seeded_buckets).await?;
        tokio::time::sleep(phase(device, 55, 2500)).await;
        let sent = Instant::now();
        let mut ingest = SseMetrics::default();
        let (_, refresh_us) = tokio::try_join!(
            update(&client, &scope, device, plan, 0, &mut ingest),
            async {
                stream.refresh(&mut m).await?;
                Ok(sent.elapsed().as_micros() as u64)
            }
        )?;
        m.update_to_refresh_us = refresh_us;
        m.heartbeat_request_body_bytes += ingest.heartbeat_request_body_bytes;
        m.heartbeat_response_body_bytes += ingest.heartbeat_response_body_bytes;
        snapshot(&client, &cookie, &mut m, seeded_buckets + 2).await?;
        m.update_to_totals_us = sent.elapsed().as_micros() as u64;

        stream.close(&mut m);
        tokio::time::sleep(Duration::from_millis(300 + 7 * index)).await;
        update(&client, &scope, device, plan, 1, &mut m).await?;
        let reconnect = Instant::now();
        let mut stream = Stream::open(&client, &cookie, &mut m).await?;
        m.reconnects += 1;
        stream.refresh(&mut m).await?;
        snapshot(&client, &cookie, &mut m, seeded_buckets + 4).await?;
        m.reconnect_to_totals_us = reconnect.elapsed().as_micros() as u64;
        while !*stop.borrow() {
            tokio::select! {
                event = stream.event(&mut m) => { event?; }
                signal = stop.changed() => { if signal.is_err() { break; } }
            }
        }
        stream.close(&mut m);
        Ok(m)
    }
}

pub(super) fn sse_report(subscribers: Vec<SseMetrics>, errors: Vec<String>) -> Value {
    let sum = |get: fn(&SseMetrics) -> u64| subscribers.iter().map(get).sum::<u64>();
    let p95 = |get: fn(&SseMetrics) -> u64| {
        let mut us: Vec<_> = subscribers.iter().map(get).collect();
        us.sort_unstable();
        percentile(&us, 0.95)
    };
    json!({
        "connections": sum(|m| m.connections),
        "reconnects": sum(|m| m.reconnects),
        "refresh_events": sum(|m| m.refresh_events),
        "keepalive_events": sum(|m| m.keepalive_events),
        "connected_us": sum(|m| m.connected_us),
        "sse_response_body_bytes": sum(|m| m.body_bytes),
        "snapshot_response_body_bytes": sum(|m| m.snapshot_body_bytes),
        "heartbeat_request_body_bytes": sum(|m| m.heartbeat_request_body_bytes),
        "heartbeat_response_body_bytes": sum(|m| m.heartbeat_response_body_bytes),
        "update_to_refresh_p95_ms": p95(|m| m.update_to_refresh_us),
        "update_to_totals_p95_ms": p95(|m| m.update_to_totals_us),
        "reconnect_to_totals_p95_ms": p95(|m| m.reconnect_to_totals_us),
        "subscribers": subscribers, "errors": errors,
    })
}

#[derive(Default)]
struct Traffic {
    bytes: u64,
    request_us: Vec<u64>,
}

impl Traffic {
    fn add(&mut self, other: Self) {
        self.bytes += other.bytes;
        self.request_us.extend(other.request_us);
    }

    fn report(mut self) -> Value {
        self.request_us.sort_unstable();
        json!({ "requests": self.request_us.len(), "response_body_bytes": self.bytes,
            "p50_ms": percentile(&self.request_us, 0.50), "p95_ms": percentile(&self.request_us, 0.95),
            "max_ms": percentile(&self.request_us, 1.0), "request_us": self.request_us })
    }
}

fn asset_paths(html: &str) -> BTreeSet<&str> {
    ["href=\"", "src=\""]
        .into_iter()
        .flat_map(|attr| {
            html.split(attr)
                .skip(1)
                .filter_map(|value| value.split_once('"').map(|(path, _)| path))
        })
        .filter(|path| path.starts_with("/_next/") && !path.contains(['&', '<', '>', '\\']))
        .collect()
}

async fn visit(
    client: &Client,
    path: &str,
    marker: &str,
    token: Option<String>,
) -> Result<(Traffic, Traffic), String> {
    let started = Instant::now();
    let req = client
        .request(Method::GET, path)
        .header("accept", "text/html");
    let req = match token {
        Some(token) => req.header("cookie", token),
        None => req,
    };
    let res = req.send().await.map_err(http_error)?;
    if res.status() != StatusCode::OK
        || !res
            .headers()
            .get("content-type")
            .is_some_and(|h| h.as_bytes().starts_with(b"text/html"))
    {
        return Err(format!("page {path} returned {}", res.status()));
    }
    let html = res.text().await.map_err(http_error)?;
    if !html.contains("<!DOCTYPE html>") || !html.contains(marker) {
        return Err(format!(
            "page {path} is missing its server-rendered content"
        ));
    }
    let page = Traffic {
        bytes: html.len() as u64,
        request_us: vec![started.elapsed().as_micros() as u64],
    };
    let paths = asset_paths(&html);
    if paths.is_empty() {
        return Err(format!("page {path} references no packaged assets"));
    }
    let reads = paths.into_iter().map(|asset| async move {
        let started = Instant::now();
        let res = client
            .request(Method::GET, asset)
            .send()
            .await
            .map_err(http_error)?;
        if res.status() != StatusCode::OK
            || res
                .headers()
                .get("content-type")
                .is_some_and(|h| h.as_bytes().starts_with(b"text/html"))
        {
            return Err(format!("packaged asset returned {}", res.status()));
        }
        let bytes = res.bytes().await.map_err(http_error)?;
        if bytes.is_empty() {
            return Err("packaged asset was empty".into());
        }
        Ok(Traffic {
            bytes: bytes.len() as u64,
            request_us: vec![started.elapsed().as_micros() as u64],
        })
    });
    let mut assets = Traffic::default();
    for read in futures_util::future::join_all(reads).await {
        assets.add(read?);
    }
    Ok((page, assets))
}

pub(super) async fn pages(
    client: Client,
    scope: String,
    first_owner: u64,
    owners: u64,
    profile: String,
    page_rate: u64,
    mut stop: watch::Receiver<bool>,
) -> Value {
    let mut tasks = JoinSet::new();
    let mut tick = tokio::time::interval(Duration::from_millis(1000 / page_rate));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut scheduled = 0;
    let mut errors = Vec::new();
    let mut pages: BTreeMap<&str, Traffic> = BTreeMap::new();
    let mut assets = Traffic::default();
    let started = Instant::now();
    let mut record = |answer| match answer {
        Ok((class, Ok((page, files)))) => {
            pages.entry(class).or_default().add(page);
            assets.add(files);
        }
        Ok((_, Err(error))) => errors.push(error),
        Err(_) => errors.push("web task terminated".into()),
    };
    while !*stop.borrow() {
        tokio::select! {
            signal = stop.changed() => { if signal.is_err() { break; } }
            Some(answer) = tasks.join_next(), if !tasks.is_empty() => record(answer),
            _ = tick.tick() => {
                let client = client.clone();
                let profile = profile.clone();
                let device = first_owner + (scheduled / 3) % owners;
                let token = cookie(&client, &scope, device);
                let index = scheduled;
                scheduled += 1;
                tasks.spawn(async move {
                    match index % 3 {
                        0 => ("landing", visit(&client, "/", "Traction", None).await),
                        1 => ("dashboard", visit(&client, "/dashboard", ">Human Active Time<", Some(token)).await),
                        _ => ("public_profile", visit(&client, &profile, ">Hello-World<", None).await),
                    }
                });
            }
        }
    }
    while let Some(answer) = tasks.join_next().await {
        record(answer);
    }
    json!({ "pass": errors.is_empty() && pages.len() == 3, "errors": errors,
        "scheduled_visits": scheduled, "elapsed_sec": started.elapsed().as_secs_f64(),
        "pages": pages.into_iter().map(|(k, v)| (k, v.report())).collect::<BTreeMap<_, _>>(),
        "assets": assets.report() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_same_origin_packaged_assets_are_selected_once() {
        let html = r#"<link href="/_next/static/app.css"><link href="/_next/static/app.css"><script src="/_next/app.js"></script><script src="https://other/_next/no"></script><link href="//other/_next/no">"#;
        assert_eq!(
            asset_paths(html),
            BTreeSet::from(["/_next/app.js", "/_next/static/app.css"])
        );
    }
}
