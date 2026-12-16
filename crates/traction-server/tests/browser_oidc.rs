//! Chromium starts at Next.js and follows the production OIDC path through Axum.
#![cfg(feature = "local-oidc")]

mod common;
#[path = "browser_oidc/connections.rs"]
mod connections;
#[path = "browser_oidc/dashboard.rs"]
mod dashboard;
#[path = "browser_oidc/visibility.rs"]
mod visibility;

use std::{io::BufRead, process::Command};

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

fn read_line(output: &mut impl BufRead) -> String {
    let mut line = String::new();
    assert_ne!(output.read_line(&mut line).unwrap(), 0, "browser stopped");
    line.trim().to_owned()
}

#[tokio::test]
#[ignore = "requires packaged Next.js, PostgreSQL 17, and Chromium"]
async fn packaged_next_signs_in_and_out_through_axum() {
    let database =
        common::database_url().expect("set TRACTION_TEST_DATABASE_URL for the browser test");
    let (prefix, _) = database.rsplit_once('/').unwrap();
    let admin = PgPoolOptions::new().connect(&database).await.unwrap();
    let name = format!("traction_web_{}", traction_server::token::random_hex(6));
    database_command(&admin, format!("CREATE DATABASE {name}")).await;
    let status = Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/web"))
        .arg("scripts/oidc.test.mjs")
        .arg(env!("CARGO_BIN_EXE_traction-oidc-demo"))
        .env("TRACTION_DEMO_DATABASE_URL", format!("{prefix}/{name}"))
        .env_remove("TRACTION_TEST_DATABASE_URL")
        .status();
    database_command(&admin, format!("DROP DATABASE {name} WITH (FORCE)")).await;
    assert!(status.expect("run Chromium browser suite").success());
}

async fn database_command(pool: &PgPool, command: String) {
    sqlx::query(sqlx::AssertSqlSafe(command))
        .execute(pool)
        .await
        .unwrap();
}
