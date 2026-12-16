//! Pages and assets. Axum keeps the API, auth and review routes, and gives
//! Next only the data it needs to render a signed-in dashboard.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;
use axum::{Json, Router, middleware::map_response};
use futures_util::stream::{self, StreamExt};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use percent_encoding::percent_decode_str;

use crate::app::AppState;
use crate::config::ServerConfig;
use crate::owner::{self, dashboard::Dashboard};
use crate::token::random_hex;

const RENDER_REF: &str = "x-traction-dashboard-render";
type Renders = Arc<Mutex<HashMap<String, Dashboard>>>;

/// A one-time reference to an already authorized snapshot. Drop also clears
/// unread snapshots when Next refuses the request or the render is cancelled.
struct Render {
    key: String,
    renders: Renders,
}

impl Drop for Render {
    fn drop(&mut self) {
        self.renders.lock().unwrap().remove(&self.key);
    }
}

#[derive(Clone)]
pub struct Web {
    port: Option<std::num::NonZeroU16>,
    client: Client<hyper_util::client::legacy::connect::HttpConnector, Body>,
    renders: Renders,
}

impl Web {
    pub fn new(server: &ServerConfig) -> Self {
        Self {
            port: server.web_port,
            client: Client::builder(TokioExecutor::new()).build_http(),
            renders: Renders::default(),
        }
    }

    pub fn routes(&self) -> Router<Arc<AppState>> {
        let renders = Arc::clone(&self.renders);
        Router::new()
            .route(
                "/api/internal/web/dashboard",
                post(move |headers: HeaderMap| async move {
                    let snapshot = headers
                        .get(RENDER_REF)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|key| renders.lock().unwrap().remove(key));
                    snapshot.map(Json).ok_or(StatusCode::NOT_FOUND)
                }),
            )
            .layer(map_response(owner::uncacheable))
    }

    pub async fn serve(self, state: &AppState, request: Request) -> Response {
        let section = first_segment(request.uri().path());
        let dashboard = section == "dashboard";
        let no_store = dashboard || matches!(section.as_ref(), "connections" | "visibility" | "u");
        let mut response = self.proxy(state, request, dashboard, no_store).await;
        if no_store {
            response = owner::uncacheable(response).await;
            response.headers_mut().remove(header::ETAG);
            response.headers_mut().remove(header::LAST_MODIFIED);
        }
        response
    }

    async fn proxy(
        self,
        state: &AppState,
        mut request: Request,
        dashboard: bool,
        no_store: bool,
    ) -> Response {
        let Some(port) = self.port else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if !is_web_path(request.uri().path()) {
            return StatusCode::NOT_FOUND.into_response();
        }
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, HEAD")],
            )
                .into_response();
        }
        let Some(target) = request.uri().path_and_query() else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let uri = Uri::builder()
            .scheme("http")
            .authority(format!("127.0.0.1:{port}"))
            .path_and_query(target.clone())
            .build();
        let Ok(uri) = uri else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        strip_hop_by_hop(request.headers_mut());
        let mut upstream = Request::builder().method(request.method()).uri(uri);
        let render = if dashboard {
            let owner = match owner::session(state, request.headers()).await {
                Ok(owner) => owner,
                Err(error) if error.status == StatusCode::UNAUTHORIZED => {
                    return Redirect::to("/sign-in").into_response();
                }
                Err(error) => return error.into_response(),
            };
            let snapshot = match owner::dashboard::snapshot(state, owner).await {
                Ok(snapshot) => snapshot,
                Err(error) => return error.into_response(),
            };
            let key = random_hex(32);
            upstream = upstream.header(RENDER_REF, &key);
            self.renders.lock().unwrap().insert(key.clone(), snapshot);
            Some(Render {
                key,
                renders: Arc::clone(&self.renders),
            })
        } else {
            None
        };
        // Preserve content negotiation, RSC navigation and conditional asset
        // reads. Never relay Host, forwarded headers or internal Next headers.
        for name in [
            "accept",
            "accept-encoding",
            "accept-language",
            "user-agent",
            "rsc",
            "next-router-state-tree",
            "next-router-prefetch",
            "next-url",
        ] {
            if let Some(value) = request.headers().get(name) {
                upstream = upstream.header(name, value);
            }
        }
        if !no_store {
            for name in ["if-none-match", "if-modified-since", "range", "if-range"] {
                if let Some(value) = request.headers().get(name) {
                    upstream = upstream.header(name, value);
                }
            }
        }
        let Ok(upstream) = upstream.body(Body::empty()) else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        match tokio::time::timeout(Duration::from_secs(10), self.client.request(upstream)).await {
            Ok(Ok(mut response)) => {
                strip_hop_by_hop(response.headers_mut());
                response.headers_mut().remove(header::SET_COOKIE);
                response.map(|body| {
                    let body = Body::new(body);
                    match render {
                        // Next can send headers before its page finishes rendering.
                        Some(render) => Body::from_stream(stream::unfold(
                            (body.into_data_stream(), render),
                            |(mut body, render)| async move {
                                body.next().await.map(|chunk| (chunk, (body, render)))
                            },
                        )),
                        None => body,
                    }
                })
            }
            Ok(Err(_)) => StatusCode::BAD_GATEWAY.into_response(),
            Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
        }
    }
}

fn first_segment(path: &str) -> std::borrow::Cow<'_, str> {
    let segment = path
        .strip_prefix('/')
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    percent_decode_str(segment).decode_utf8_lossy()
}

// Reject ambiguous paths before Next can normalize them into an Axum route.
// Decode only for validation. Forward the original path and query unchanged.
fn is_web_path(path: &str) -> bool {
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    for (index, raw) in path.split_terminator('/').enumerate() {
        let Ok(segment) = percent_decode_str(raw).decode_utf8() else {
            return false;
        };
        // A remaining '%' could introduce another escape on a second decode.
        if matches!(segment.as_ref(), "" | "." | "..")
            || segment.contains(['/', '\\', '%', '?', '#'])
            || segment.chars().any(char::is_control)
        {
            return false;
        }
        if index == 0 && matches!(segment.as_ref(), "auth" | "v1" | "api" | "review") {
            return false;
        }
    }
    true
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    // Each Connection field can nominate additional headers for this hop only.
    let nominated: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b','))
        .filter_map(|name| HeaderName::from_bytes(name.trim_ascii()).ok())
        .collect();
    for name in nominated {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}
