//! Public pages and assets only. Axum keeps every API, auth and review route,
//! including misses under those prefixes. No browser credentials go to Next.
use std::time::Duration;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use percent_encoding::percent_decode_str;

use crate::config::ServerConfig;

#[derive(Clone)]
pub struct Web {
    port: Option<std::num::NonZeroU16>,
    client: Client<hyper_util::client::legacy::connect::HttpConnector, Body>,
}

impl Web {
    pub fn new(server: &ServerConfig) -> Self {
        Self {
            port: server.web_port,
            client: Client::builder(TokioExecutor::new()).build_http(),
        }
    }

    pub async fn serve(self, mut request: Request) -> Response {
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
        // Preserve content negotiation, RSC navigation and conditional asset
        // reads. Never relay Host, forwarded headers or internal Next headers.
        for name in [
            "accept",
            "accept-encoding",
            "accept-language",
            "user-agent",
            "if-none-match",
            "if-modified-since",
            "range",
            "if-range",
            "rsc",
            "next-router-state-tree",
            "next-router-prefetch",
            "next-url",
        ] {
            if let Some(value) = request.headers().get(name) {
                upstream = upstream.header(name, value);
            }
        }
        let Ok(upstream) = upstream.body(Body::empty()) else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        match tokio::time::timeout(Duration::from_secs(10), self.client.request(upstream)).await {
            Ok(Ok(mut response)) => {
                strip_hop_by_hop(response.headers_mut());
                response.headers_mut().remove(header::SET_COOKIE);
                response.map(Body::new)
            }
            Ok(Err(_)) => StatusCode::BAD_GATEWAY.into_response(),
            Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
        }
    }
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
