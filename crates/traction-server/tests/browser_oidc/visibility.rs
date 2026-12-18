//! One Axum/Next/Postgres stack, two OIDC owners and a credential-free reader.
use std::io::{BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use traction_server::config::{Config, Github, ServerConfig};

use super::connections::{NOW, Owner, body, bundle, track};
use super::read_line;
use crate::common::{self, PROJECT, TestServer, github, idp};

fn project(byte: char) -> String {
    format!("dir:{}", byte.to_string().repeat(64))
}

async fn link(server: &TestServer, token: &str, project: &str) {
    let reply = common::post_json(
        format!("{}/v1/github/link", server.base),
        Some(token.into()),
        json!({"project_id": project, "repo": github::REPO, "user_token": github::USER_TOKEN})
            .to_string(),
    )
    .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
}

pub(super) async fn seed_link(
    server: &TestServer,
    owner: &Owner,
    project: &str,
    repo: (i64, &str, bool, i64),
) {
    let (id, name, private, checked) = repo;
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         VALUES ($1, $2, $3, $4, 1, $5, $6, $5)",
    )
    .bind(&owner.id)
    .bind(project)
    .bind(id)
    .bind(name)
    .bind(checked)
    .bind(private)
    .execute(&server.pool)
    .await
    .unwrap();
    if checked > 0 {
        sqlx::query("INSERT INTO repo_sharing_checks VALUES ($1, $2, $3)")
            .bind(id)
            .bind(private)
            .bind(checked)
            .execute(&server.pool)
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires packaged Next.js, PostgreSQL 17, and Chromium"]
async fn packaged_next_withdraws_profiles_and_projects_through_axum() {
    let database = common::database_url().expect("set TRACTION_TEST_DATABASE_URL");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut browser = Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/web"))
        .arg("scripts/visibility.test.mjs")
        .arg(listener.local_addr().unwrap().port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the Next.js browser harness");
    let mut input = browser.stdin.take().unwrap();
    let mut output = BufReader::new(browser.stdout.take().unwrap());
    let web_port = read_line(&mut output)
        .parse()
        .expect("standalone Next.js port");

    let clock = Arc::new(AtomicU64::new(NOW));
    let now = Arc::clone(&clock);
    let clock_fn: traction_server::app::Clock = Arc::new(move || now.load(Ordering::SeqCst) * 1000);
    let issuer = idp::serve(Arc::clone(&clock_fn), None).await.unwrap();
    let github = github::start().await;
    let oidc_secret = tempfile::NamedTempFile::new().unwrap();
    let app_key = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(oidc_secret.path(), idp::CLIENT_SECRET).unwrap();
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
            app_id: github::APP_ID.into(),
            private_key_file: Some(app_key.path().to_string_lossy().into_owned()),
            public_visibility_ttl_sec: 5,
            ..Github::default()
        },
        blob: traction_server::config::Blob {
            local_dir: blobs.path().to_string_lossy().into_owned(),
            ..Default::default()
        },
        ..Config::default()
    };
    let server = common::start_on(listener, &database, config, Some(clock_fn), None).await;
    let a = Owner::login(&server).await;
    let (duplicate, stable, private, legacy, unlinked, other) = (
        project('b'),
        project('c'),
        project('d'),
        project('e'),
        project('f'),
        project('1'),
    );
    let (main_token, main_device) = track(&server, 1, PROJECT, "Primary local folder").await;
    let (duplicate_token, duplicate_device) =
        track(&server, 2, &duplicate, "Secondary local folder").await;
    link(&server, &main_token, PROJECT).await;
    link(&server, &duplicate_token, &duplicate).await;
    for (seed, id, name) in [
        (3, &stable, "Local lighthouse folder"),
        (4, &private, "Private local folder"),
        (5, &legacy, "Legacy local folder"),
        (6, &unlinked, "Unlinked local folder"),
    ] {
        track(&server, seed, id, name).await;
    }
    seed_link(
        &server,
        &a,
        &stable,
        (90, "fixture/Lighthouse", false, NOW as i64),
    )
    .await;
    seed_link(
        &server,
        &a,
        &private,
        (91, "fixture/Private-repo-name", true, NOW as i64),
    )
    .await;
    // A link predating visibility checks (checked_at_ms = 0) cannot borrow
    // evidence of publicity from another Project on the same repository.
    seed_link(&server, &a, &legacy, (1_296_269, github::REPO, false, 0)).await;

    issuer.set_subject("hc-user-2");
    let b = Owner::login(&server).await;
    let (other_token, other_device) = track(&server, 7, &other, "Second owner folder").await;
    link(&server, &other_token, &other).await;
    issuer.set_subject("hc-user-1");

    writeln!(
        input,
        "{}",
        json!({
            "origin": server.base,
            "owners": [&a.id, &b.id],
            "project": PROJECT,
            "duplicate": duplicate,
            "forbidden": [
                &a.id, &b.id, PROJECT, &duplicate, &stable, &private, &legacy, &unlinked, &other,
                &main_device, &duplicate_device, &other_device,
                &main_token, &duplicate_token, &other_token,
                "Primary local folder", "Secondary local folder", "Local lighthouse folder",
                "Private local folder", "Legacy local folder", "Unlinked local folder",
                "Second owner folder", "Private-repo-name", "fixture_os_username",
                "/home/u/", "Ada Lovelace", "hc-user-", "project_id", "linked_repo",
                "csrf_token", "timeline_marks", "verdict", github::REPO, "github_repo_id"
            ],
        })
    )
    .unwrap();
    assert_eq!(read_line(&mut output), "second-owner");
    issuer.set_subject("hc-user-2");
    writeln!(input, "ready").unwrap();

    assert_eq!(read_line(&mut output), "profile-opted-out");
    assert_eq!(bundle(&server, &main_token, PROJECT).await.status, 200);
    writeln!(input, "ready").unwrap();

    assert_eq!(read_line(&mut output), "visibility-expired");
    let now = clock.fetch_add(5_000, Ordering::SeqCst) as i64 + 5_000;
    // Keep the unrelated repository visible while the original checks expire.
    sqlx::query("UPDATE linked_repos SET checked_at_ms = $1 WHERE github_repo_id = 90")
        .bind(now)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE repo_sharing_checks SET checked_at_ms = $1 WHERE github_repo_id = 90")
        .bind(now)
        .execute(&server.pool)
        .await
        .unwrap();
    writeln!(input, "ready").unwrap();

    assert_eq!(read_line(&mut output), "visibility-restored");
    for (token, project) in [
        (&main_token, PROJECT),
        (&duplicate_token, &*duplicate),
        (&other_token, &*other),
    ] {
        let sync = common::post_json(
            format!("{}/v1/github/projects/{project}/sync", server.base),
            Some(token.clone()),
            "{}".into(),
        )
        .await;
        assert_eq!(sync.status, 200, "{}", sync.body);
    }
    writeln!(input, "ready").unwrap();

    assert_eq!(read_line(&mut output), "repo-private");
    clock.fetch_add(1, Ordering::SeqCst);
    *github.state.repo_private.lock().unwrap() = true;
    let sync = common::post_json(
        format!("{}/v1/github/projects/{PROJECT}/sync", server.base),
        Some(main_token.clone()),
        "{}".into(),
    )
    .await;
    assert_eq!(sync.status, 200, "{}", sync.body);
    let refused = bundle(&server, &main_token, PROJECT).await;
    assert_eq!(refused.status, 422);
    assert_eq!(body(&refused)["error"], "repo_not_public");
    writeln!(input, "ready").unwrap();
    drop(input);
    assert!(
        browser.wait().unwrap().success(),
        "Chromium browser suite failed"
    );
}
