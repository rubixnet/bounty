use super::*;
use traction_server::config::{Blob, Config};

#[tokio::test]
async fn an_aged_fixture_stage_restores_only_the_public_profile_marker() {
    let Some(database) = test_support::database_url() else {
        return;
    };
    let blobs = tempfile::tempdir().unwrap();
    let config = Config {
        blob: Blob {
            local_dir: blobs.path().to_str().unwrap().into(),
            ..Blob::default()
        },
        ..Config::default()
    };
    let server = test_support::start(&database, config, None).await;
    let opts = Opts {
        database_url: database,
        server_bin: None,
        devices: 128,
        seed_buckets: 512,
        peak_devices: 12,
        rounds: 1,
        burst_rounds: 0,
        intervals_ms: vec![5000, 2000],
        backlog_chunks: 1,
        backlog_percent: 10,
        max_p95_ms: 50.0,
        max_rss_mb: 512.0,
        report: None,
        keep_db: false,
        mixed: Options {
            fixture_smoke: true,
            standalone: Some(PathBuf::from("unused-by-database-test")),
            ..Options::default()
        },
    };
    super::super::prepare(&opts, &server.pool).await.unwrap();
    let pool = &server.pool;
    let fresh = now_ms() as i64;
    let expired = fresh - 901_000;
    sqlx::query("UPDATE repo_sharing_checks SET checked_at_ms = $1")
        .bind(expired)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE linked_repos SET checked_at_ms = $1")
        .bind(expired)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE projects SET share_on_profile = FALSE WHERE user_id = 'lu123'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET profile_public = FALSE WHERE id = 'lu124'")
        .execute(pool)
        .await
        .unwrap();
    // A private repository-wide check hides all of its links, even where the
    // link says public. A different expired check stays outside the refresh.
    sqlx::query("INSERT INTO repo_sharing_checks VALUES (90, FALSE, $1), (91, TRUE, $2)")
        .bind(expired)
        .bind(fresh)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE linked_repos SET checked_at_ms = $1, repo_private = (user_id = 'lu122'),
           github_repo_id = CASE user_id WHEN 'lu125' THEN 90 WHEN 'lu126' THEN 91
                            ELSE github_repo_id END
         WHERE user_id IN ('lu122', 'lu123', 'lu124', 'lu125', 'lu126')",
    )
    .bind(fresh)
    .execute(pool)
    .await
    .unwrap();

    let client = Client::new(origin(&server.base).unwrap()).unwrap();
    async fn profile(client: &Client, pool: &PgPool, user: &str) -> (StatusCode, Value) {
        let handle: String = sqlx::query_scalar("SELECT public_handle FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(pool)
            .await
            .unwrap();
        let reply = client
            .request(Method::GET, &format!("/api/public/profiles/{handle}"))
            .send()
            .await
            .unwrap();
        let status = reply.status();
        let (body, _) = web::response(reply, status).await.unwrap();
        (status, body)
    }

    let (status, aged) = profile(&client, pool, "lu12").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(aged["projects"], json!([]));
    assert_eq!(aged["totals"]["human_active_sec"], 0);

    refresh_fixture_profile_repo(pool, opts.peak_devices)
        .await
        .unwrap();

    let (_, refreshed) = profile(&client, pool, "lu12").await;
    assert_eq!(refreshed["projects"][0]["project_name"], "Hello-World");
    assert_eq!(
        refreshed["totals"],
        json!({"human_active_sec": 160, "agent_compute_sec": 80, "struggle_credit_sec": 80})
    );
    for hidden in ["lu122", "lu123", "lu125", "lu126", "lu127"] {
        let (status, body) = profile(&client, pool, hidden).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["projects"], json!([]), "{hidden}");
        assert_eq!(body["totals"]["human_active_sec"], 0, "{hidden}");
    }
    assert_eq!(
        profile(&client, pool, "lu124").await.0,
        StatusCode::NOT_FOUND
    );
}
