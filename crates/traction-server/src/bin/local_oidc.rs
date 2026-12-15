//! Starts Traction and its signed OIDC fixture on separate loopback ports.
//! This entry point requires the `local-oidc` feature.

#[path = "../../tests/common/idp.rs"]
mod idp;

use std::num::NonZeroU16;
use std::process::ExitCode;

use traction_server::app::{router, system_clock};
use traction_server::config::{Config, ServerConfig};
use traction_server::oidc::OidcSettings;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("traction-oidc-demo: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let mut port = 8080;
    let mut web_port = None;
    let mut behaviour = idp::Behaviour::Good;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                port = args.next()
                    .and_then(|value| value.parse().ok())
                    .ok_or("--port requires a port number")?;
            }
            "--web-port" => {
                web_port = Some(args.next()
                    .and_then(|value| value.parse::<NonZeroU16>().ok())
                    .ok_or("--web-port requires a nonzero port number")?);
            }
            "--invalid-token" => {
                behaviour = match args.next().as_deref() {
                    Some("issuer") => idp::Behaviour::WrongIssuer,
                    Some("signature") => idp::Behaviour::SignedByAnotherKey,
                    _ => return Err("--invalid-token expects issuer or signature".into()),
                };
            }
            _ => return Err("usage: traction-oidc-demo --web-port <port> [--port <port>] [--invalid-token issuer|signature]".into()),
        }
    }
    let web_port = web_port.ok_or("--web-port is required")?;
    let database_url = std::env::var("TRACTION_DEMO_DATABASE_URL")
        .map_err(|_| "TRACTION_DEMO_DATABASE_URL is required")?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|error| format!("cannot bind the demo listener: {error}"))?;
    let addr = listener.local_addr().map_err(|error| error.to_string())?;
    let origin = format!("http://{addr}");
    let issuer = idp::serve(system_clock(), Some(format!("{origin}/auth/callback")))
        .await
        .map_err(|error| format!("cannot bind the demo issuer: {error}"))?;
    issuer.set_behaviour(behaviour);
    let auth = idp::oidc_config(&issuer);
    let settings = OidcSettings::from_config(&auth, idp::CLIENT_SECRET.into(), &origin)?;
    let config = Config {
        server: ServerConfig {
            bind: addr.to_string(),
            public_url: origin.clone(),
            web_port: Some(web_port),
            ..ServerConfig::default()
        },
        auth,
        ..Config::default()
    };
    let state = traction_server::start_demo(config, &database_url, settings).await?;
    println!("{origin}");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|error| error.to_string())
}
