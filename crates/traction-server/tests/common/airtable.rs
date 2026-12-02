//! A local HTTP server shaped like Airtable's REST API, for the Unified
//! Projects DB exporter tests (an external third-party service, so a test
//! double is allowed). It implements only "update multiple records" with
//! `performUpsert` (`PATCH /v0/{baseId}/{table}`), following Airtable's
//! documented request and response shapes, and keeps the table in memory so a
//! repeated upsert can be seen to update rather than duplicate.
//!
//! It checks what Airtable checks: the bearer token (`401`), the base and
//! table (`404`), the body shape (`422`), unknown field names (`422`), and
//! that each merge field is present in the record. It cannot know the live
//! Hack Club base: the field names are whatever the test says exist.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::patch;
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

pub const BASE_ID: &str = "appTestBase123456";
pub const TABLE: &str = "Approved Projects";
pub const TOKEN: &str = "patTestToken.secret";

pub struct Request {
    /// The raw request target (path as sent, percent-encoded).
    pub target: String,
    pub authorization: String,
    pub content_type: String,
    pub body: Value,
}

pub struct AirtableState {
    pub requests: Mutex<Vec<Request>>,
    /// The records now in the table (their `fields`).
    pub records: Mutex<Vec<Map<String, Value>>>,
    /// Field names the table has; any other name is a `422`.
    pub known_fields: Mutex<Vec<String>>,
    /// Statuses to answer upcoming (authorised, well-addressed) requests
    /// with instead of upserting, in order.
    pub fail_with: Mutex<Vec<u16>>,
}

pub struct FakeAirtable {
    pub base: String,
    pub state: Arc<AirtableState>,
    task: JoinHandle<()>,
}

impl Drop for FakeAirtable {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeAirtable {
    pub fn request_count(&self) -> usize {
        self.state.requests.lock().unwrap().len()
    }

    pub fn records(&self) -> Vec<Map<String, Value>> {
        self.state.records.lock().unwrap().clone()
    }

    /// Every request body as one string (for canary scans).
    pub fn all_bodies(&self) -> String {
        self.state
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.body.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn error(status: u16, kind: &str) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"error": {"type": kind, "message": "test double"}})),
    )
        .into_response()
}

async fn upsert(
    State(state): State<Arc<AirtableState>>,
    Path((base, table)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state.requests.lock().unwrap().push(Request {
        target: uri.to_string(),
        authorization: header("authorization"),
        content_type: header("content-type"),
        body: parsed.clone(),
    });
    if header("authorization") != format!("Bearer {TOKEN}") {
        return error(401, "AUTHENTICATION_REQUIRED");
    }
    if base != BASE_ID || table != TABLE {
        return error(404, "NOT_FOUND");
    }
    {
        let mut fail = state.fail_with.lock().unwrap();
        if !fail.is_empty() {
            return error(fail.remove(0), "INJECTED_FAILURE");
        }
    }
    let merge: Vec<String> = parsed["performUpsert"]["fieldsToMergeOn"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let Some(incoming) = parsed["records"].as_array().filter(|r| !r.is_empty()) else {
        return error(422, "INVALID_REQUEST_BODY");
    };
    if merge.is_empty() || incoming.len() > 10 {
        return error(422, "INVALID_REQUEST_BODY");
    }
    let known = state.known_fields.lock().unwrap().clone();
    let mut created = vec![];
    let mut updated = vec![];
    let mut table_rows = state.records.lock().unwrap();
    for record in incoming {
        let Some(fields) = record["fields"].as_object() else {
            return error(422, "INVALID_REQUEST_BODY");
        };
        if fields.keys().any(|k| !known.contains(k)) {
            return error(422, "UNKNOWN_FIELD_NAME");
        }
        if merge.iter().any(|m| !fields.contains_key(m)) {
            return error(422, "INVALID_REQUEST_BODY");
        }
        let matches: Vec<usize> = table_rows
            .iter()
            .enumerate()
            .filter(|(_, row)| merge.iter().all(|m| row.get(m) == fields.get(m)))
            .map(|(i, _)| i)
            .collect();
        match matches.as_slice() {
            [] => {
                table_rows.push(fields.clone());
                created.push(format!("rec{:014}", table_rows.len()));
            }
            [i] => {
                for (k, v) in fields {
                    table_rows[*i].insert(k.clone(), v.clone());
                }
                updated.push(format!("rec{:014}", i + 1));
            }
            _ => return error(422, "INVALID_REQUEST_BODY"),
        }
    }
    let all: Vec<Value> = created
        .iter()
        .chain(&updated)
        .map(|id| json!({"id": id, "createdTime": "2026-12-02T00:00:00.000Z", "fields": {}}))
        .collect();
    Json(json!({"records": all, "createdRecords": created, "updatedRecords": updated}))
        .into_response()
}

/// Starts a server whose table has the default Unified Projects DB field
/// names (plus any in `extra_fields`).
pub async fn start(extra_fields: &[&str]) -> FakeAirtable {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut known: Vec<String> = ["Hours Spent", "Code URL", "Approved At", "YSWS-Name"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    known.extend(extra_fields.iter().map(|s| (*s).to_owned()));
    let state = Arc::new(AirtableState {
        requests: Mutex::new(vec![]),
        records: Mutex::new(vec![]),
        known_fields: Mutex::new(known),
        fail_with: Mutex::new(vec![]),
    });
    let app = axum::Router::new()
        .route("/v0/{base}/{table}", patch(upsert))
        .with_state(Arc::clone(&state));
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    FakeAirtable { base, state, task }
}
