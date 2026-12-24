//! Exercise the Next.js forms through Axum, Postgres and the existing providers.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use traction_server::config::{Config, Github, ServerConfig};

use crate::common::{self, PROJECT, Reply, TestServer, github, http, idp};

const SECOND: &str = "dir:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FOREIGN: &str = "dir:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
pub(super) const WINDOW: u64 = 1_796_000_040_000;
pub(super) const NOW: u64 = WINDOW + 240_000;
const LIST: &str = "/api/owner/projects";
const LINK: &str = "/api/owner/github/link";
const MERGE: &str = "/api/owner/projects/merge";

pub(super) fn body(reply: &Reply) -> Value {
    serde_json::from_str(&reply.body).expect("JSON response")
}

async fn get(url: String, cookie: Option<&str>) -> Reply {
    let headers = cookie
        .map(|value| vec![("cookie", value.to_string())])
        .unwrap_or_default();
    http("GET", url, None, headers, None).await
}

fn cookie(reply: &Reply) -> String {
    reply
        .set_cookie
        .as_ref()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into()
}

pub(super) struct Owner {
    pub(super) cookie: String,
    csrf: String,
    pub(super) id: String,
}

impl Owner {
    pub(super) async fn login(server: &TestServer) -> Self {
        let start = get(format!("{}/auth/sign-in", server.base), None).await;
        assert_eq!(start.status, 302);
        let binding = cookie(&start);
        let provider = get(start.location.unwrap(), None).await;
        assert_eq!(provider.status, 302);
        let completed = get(provider.location.unwrap(), Some(&binding)).await;
        assert_eq!(completed.location.as_deref(), Some("/dashboard"));
        let cookie = cookie(&completed);
        let session = get(format!("{}/auth/session", server.base), Some(&cookie)).await;
        let session = body(&session);
        Self {
            cookie,
            csrf: session["csrf_token"].as_str().unwrap().into(),
            id: session["user_id"].as_str().unwrap().into(),
        }
    }

    async fn write(&self, server: &TestServer, path: &str, form: &Value) -> Reply {
        self.post(server, path, form, &server.base, Some(&self.csrf))
            .await
    }

    async fn post(
        &self,
        server: &TestServer,
        path: &str,
        form: &Value,
        origin: &str,
        csrf: Option<&str>,
    ) -> Reply {
        let mut headers = vec![
            ("cookie", self.cookie.clone()),
            ("origin", origin.to_owned()),
        ];
        headers.extend(csrf.map(|value| ("x-csrf-token", value.to_owned())));
        http(
            "POST",
            format!("{}{path}", server.base),
            None,
            headers,
            Some((form.to_string(), "application/json")),
        )
        .await
    }
}

pub(super) async fn track(server: &TestServer, seed: u8, id: &str, name: &str) -> (String, String) {
    let key = common::device_key(seed);
    let (token, device) = common::pair(server, &key, None).await;
    let mut request = common::heartbeat(&key, 0, 'a', WINDOW, server.state.now_ms());
    let meta = &mut request.projects[0];
    meta.project_id = id.into();
    meta.project_name = name.into();
    meta.project_root_path = format!("/home/u/{name}");
    meta.project_home_relative_path = Some(format!("~/{name}"));
    meta.os_username = "fixture_os_username".into();
    for bucket in &mut request.work_buckets {
        bucket.project_id = id.into();
    }
    let reply = common::send_heartbeat(server, &token, &request).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    (token, device)
}

pub(super) async fn bundle(server: &TestServer, token: &str, project: &str) -> Reply {
    common::post_json(
        format!("{}/v1/bundles", server.base),
        Some(token.into()),
        json!({"project_id": project, "size_bytes": 1024}).to_string(),
    )
    .await
}

async fn authorization(server: &TestServer, owner: &Owner, selection: &Value) -> String {
    let start = owner.write(server, LINK, selection).await;
    assert_eq!(start.status, 200, "{}", start.body);
    let authorize = body(&start);
    let provider = get(
        authorize["authorize_url"].as_str().unwrap().to_owned(),
        None,
    )
    .await;
    assert_eq!(provider.status, 303);
    provider.location.unwrap()
}

async fn check_owner_boundaries(
    server: &TestServer,
    owner: &Owner,
    foreign: &Owner,
    clock: &AtomicU64,
    provider: &github::FakeGithub,
    token: &str,
) {
    assert_ne!(owner.id, foreign.id);
    let url = format!("{}{LIST}", server.base);
    assert_eq!(get(url.clone(), None).await.status, 401);
    assert_eq!(
        http("GET", url.clone(), Some(token.into()), vec![], None)
            .await
            .status,
        401
    );
    let own_projects = get(url.clone(), Some(&owner.cookie)).await;
    assert_eq!(own_projects.cache_control.as_deref(), Some("no-store"));
    assert!(!own_projects.body.contains(FOREIGN));
    let other_projects = body(&get(url, Some(&foreign.cookie)).await);
    assert_eq!(other_projects["projects"].as_array().unwrap().len(), 1);
    assert_eq!(other_projects["projects"][0]["project_id"], FOREIGN);

    let selection = json!({"project_id": SECOND, "repo": github::REPO});
    let merge = json!({"from_id": SECOND, "to_id": PROJECT});
    for (path, form) in [(LINK, &selection), (MERGE, &merge)] {
        for (origin, csrf) in [
            ("https://elsewhere.example", Some(owner.csrf.as_str())),
            (server.base.as_str(), None),
            (server.base.as_str(), Some(foreign.csrf.as_str())),
        ] {
            assert_eq!(
                owner.post(server, path, form, origin, csrf).await.status,
                403
            );
        }
        assert_eq!(foreign.write(server, path, form).await.status, 404);
    }
    let mixed = json!({"from_id": SECOND, "to_id": FOREIGN});
    assert_eq!(owner.write(server, MERGE, &mixed).await.status, 404);

    // Possession of a real callback cannot complete the flow in a different
    // account or even in another session of the same account.
    let callback = authorization(server, owner, &selection).await;
    let same_owner = Owner::login(server).await;
    assert_eq!(same_owner.id, owner.id);
    for cookie in [
        None,
        Some(foreign.cookie.as_str()),
        Some(same_owner.cookie.as_str()),
    ] {
        let refused = get(callback.clone(), cookie).await;
        assert_eq!(refused.status, 303);
        assert_ne!(
            refused.location.as_deref(),
            Some("/connections?result=linked")
        );
    }
    assert_eq!(*provider.state.exchanges.lock().unwrap(), 0);

    clock.fetch_add(10 * 60_000, Ordering::SeqCst);
    let expired = get(callback, Some(&owner.cookie)).await;
    assert_eq!(
        expired.location.as_deref(),
        Some("/connections?result=expired")
    );
    assert_eq!(*provider.state.exchanges.lock().unwrap(), 0);

    let superseded = authorization(server, owner, &selection).await;
    let latest = authorization(server, owner, &selection).await;
    assert_eq!(
        get(superseded, Some(&owner.cookie))
            .await
            .location
            .as_deref(),
        Some("/connections?result=expired")
    );
    *provider.state.grant.lock().unwrap() = github::READONLY_USER_TOKEN;
    let refused = get(latest.clone(), Some(&owner.cookie)).await;
    assert_eq!(
        refused.location.as_deref(),
        Some("/connections?result=access")
    );
    *provider.state.grant.lock().unwrap() = github::USER_TOKEN;
    let replay = get(latest, Some(&owner.cookie)).await;
    assert_eq!(
        replay.location.as_deref(),
        Some("/connections?result=expired")
    );
    assert_eq!(*provider.state.exchanges.lock().unwrap(), 1);
}

#[tokio::test]
#[ignore = "requires packaged Next.js, PostgreSQL 17, and Chromium"]
async fn packaged_next_links_and_merges_projects_through_axum() {
    let database = common::database_url().expect("set TRACTION_TEST_DATABASE_URL");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut browser = Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/web"))
        .arg("scripts/connections.test.mjs")
        .arg(listener.local_addr().unwrap().port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the Next.js browser harness");
    let mut input = browser.stdin.take().unwrap();
    let mut output = BufReader::new(browser.stdout.take().unwrap());
    let mut web_port = String::new();
    output.read_line(&mut web_port).unwrap();
    let web_port = web_port.trim().parse().expect("standalone Next.js port");

    // Same signed issuer as the local demo. Its responses are validated by
    // the production OIDC flow. GitHub uses a separate HTTP test boundary.
    let clock = Arc::new(AtomicU64::new(NOW));
    let now = Arc::clone(&clock);
    let clock_fn: traction_server::app::Clock = Arc::new(move || now.load(Ordering::SeqCst) * 1000);
    let issuer = idp::serve(Arc::clone(&clock_fn), None).await.unwrap();
    let github = github::start().await;
    let oidc_secret = tempfile::NamedTempFile::new().unwrap();
    let github_secret = tempfile::NamedTempFile::new().unwrap();
    let app_key = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(oidc_secret.path(), idp::CLIENT_SECRET).unwrap();
    std::fs::write(github_secret.path(), github::CLIENT_SECRET).unwrap();
    std::fs::write(app_key.path(), github::APP_KEY_PEM).unwrap();
    let blobs = tempfile::tempdir().unwrap();
    let config = Config {
        server: ServerConfig {
            web_port: Some(web_port),
            ..ServerConfig::default()
        },
        auth: idp::auth_config(&issuer, oidc_secret.path()),
        github: Github {
            api_base_url: github.base.clone(),
            oauth_base_url: github.base.replace("127.0.0.1", "localhost"),
            app_id: github::APP_ID.into(),
            private_key_file: Some(app_key.path().to_string_lossy().into_owned()),
            client_id: github::CLIENT_ID.into(),
            client_secret_file: Some(github_secret.path().to_string_lossy().into_owned()),
            ..Github::default()
        },
        blob: traction_server::config::Blob {
            local_dir: blobs.path().to_string_lossy().into_owned(),
            ..Default::default()
        },
        ..Config::default()
    };
    let server = common::start_on(listener, &database, config, Some(clock_fn), None).await;
    let owner = Owner::login(&server).await;
    let (token_a, device_a) = track(&server, 1, PROJECT, "Main folder").await;
    let (token_b, device_b) = track(&server, 2, SECOND, "Local draft").await;
    issuer.set_subject("hc-user-2");
    let foreign = Owner::login(&server).await;
    track(&server, 3, FOREIGN, "Other account folder").await;
    issuer.set_subject("hc-user-1");
    let unlinked = bundle(&server, &token_b, SECOND).await;
    assert_eq!(unlinked.status, 422);
    assert_eq!(body(&unlinked)["error"], "not_linked");

    check_owner_boundaries(&server, &owner, &foreign, &clock, &github, &token_a).await;
    let exchange_count = *github.state.exchanges.lock().unwrap();
    writeln!(
        input,
        "{}",
        json!({
            "origin": server.base,
            "repo": github::REPO,
            "project": PROJECT,
            "draft": SECOND,
            "forbidden": [github::CLIENT_SECRET, github::USER_TOKEN, github::INSTALLATION_TOKEN, "ghr_test", &token_a, &token_b],
        })
    )
    .unwrap();
    drop(input);
    let status = tokio::task::spawn_blocking(move || browser.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "Chromium browser suite failed");
    assert_eq!(*github.state.exchanges.lock().unwrap(), exchange_count + 2);

    let linked: (String, String) = sqlx::query_as("SELECT project_id, full_name FROM linked_repos")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(linked, (SECOND.into(), github::REPO.into()));

    let stored: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT device_id, project_id, sum(human_active_sec)::bigint
         FROM work_buckets WHERE user_id = $1 GROUP BY device_id, project_id",
    )
    .bind(&owner.id)
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(stored.len(), 2);
    assert!(stored.contains(&(device_a, PROJECT.into(), 70)));
    assert!(stored.contains(&(device_b, SECOND.into(), 70)));
    let timeline = http(
        "GET",
        format!(
            "{}/v1/users/{}/projects/{PROJECT}/timeline?from_ms={WINDOW}&to_ms={}",
            server.base,
            owner.id,
            WINDOW + 120_000
        ),
        Some(token_a.clone()),
        vec![],
        None,
    )
    .await;
    let timeline = body(&timeline);
    assert_eq!(
        timeline["minutes"][0]["work_buckets"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(bundle(&server, &token_a, PROJECT).await.status, 200);

    // Sync still works through the daemon endpoint. Subsequent tracking
    // stays visible to the owner and Submission Eligibility uses visibility.
    *github.state.repo_private.lock().unwrap() = true;
    let sync = common::post_json(
        format!("{}/v1/github/projects/{SECOND}/sync", server.base),
        Some(token_b.clone()),
        "{}".into(),
    )
    .await;
    assert_eq!(sync.status, 200, "{}", sync.body);
    let mut next = common::heartbeat(
        &common::device_key(2),
        1,
        'b',
        WINDOW + 120_000,
        server.state.now_ms(),
    );
    next.projects.clear();
    for bucket in &mut next.work_buckets {
        bucket.project_id = SECOND.into();
    }
    assert_eq!(
        common::send_heartbeat(&server, &token_b, &next)
            .await
            .status,
        200
    );
    let private = bundle(&server, &token_a, PROJECT).await;
    assert_eq!(private.status, 422);
    assert_eq!(body(&private)["error"], "repo_not_public");
    let list = body(&get(format!("{}{LIST}", server.base), Some(&owner.cookie)).await);
    assert_eq!(
        list["projects"][0]["repos"],
        json!([{"name": github::REPO, "private": true}])
    );
    assert_eq!(list["projects"][0]["human_active_sec"], 190);
}
