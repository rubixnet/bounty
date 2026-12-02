//! The Hack Club Unified Projects DB exporter (spec 5b-4): upserts one
//! Airtable record per approved or deflated submission through Airtable's
//! "update multiple records" call with `performUpsert`, so a repeated export
//! updates rather than duplicates.
//!
//! A stub only in that its field names are **not verified against the live
//! base** (spec Open question 4); request building, mapping and error
//! handling are real. The token comes from the environment or a file, never
//! the config body. The human-ticked `Automation - Submit to Unified YSWS`
//! checkbox is never written.
//!
//! Retraction: a later `flag` does **not** delete or edit the remote record.
//! Airtable is a shared Hack Club database that humans also edit; removing a
//! row there is a human decision. The caller logs that a record may remain.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{BoxFuture, ExportError, ExportRecord, ProjectDbExporter};
use crate::config::{UnifiedProjectsDb, UnifiedProjectsDbFields};

pub struct UnifiedProjectsDbExporter {
    inner: Arc<Inner>,
}

struct Inner {
    url: String,
    token: String,
    program: String,
    fields: UnifiedProjectsDbFields,
    agent: ureq::Agent,
}

impl UnifiedProjectsDbExporter {
    /// Builds the exporter from `[export.unified_projects_db]`. Refuses a
    /// missing token, base id or program, and a non-https base URL (plain
    /// http only on loopback, for tests and self-hosted dev).
    pub fn from_config(
        config: &UnifiedProjectsDb,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let token = config.token(env).map_err(|e| {
            format!("[export.unified_projects_db] is enabled but its token is not available: {e}")
        })?;
        let base_id_ok = !config.base_id.is_empty()
            && config
                .base_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !base_id_ok {
            return Err("`export.unified_projects_db.base_id` must be an Airtable base id".into());
        }
        if config.program.trim().is_empty() || config.table.trim().is_empty() {
            return Err(
                "`export.unified_projects_db.program` and `.table` must not be empty".into(),
            );
        }
        // Airtable field IDs (`fld...`) cannot be checked this way: an ID that
        // points at the checkbox is indistinguishable from any other ID.
        let mapped = [
            ("hours_spent", Some(&config.fields.hours_spent)),
            ("code_url", Some(&config.fields.code_url)),
            ("approved_at", Some(&config.fields.approved_at)),
            ("ysws_name", Some(&config.fields.ysws_name)),
            ("submission_key", config.fields.submission_key.as_ref()),
        ];
        for (logical, name) in mapped {
            if name.is_some_and(|n| normalise_field_name(n) == SUBMIT_CHECKBOX) {
                return Err(format!(
                    "`export.unified_projects_db.fields.{logical}` must not map to \
                     `Automation - Submit to Unified YSWS`: a human ticks that checkbox"
                ));
            }
        }
        let base = config.base_url.trim_end_matches('/');
        if !traction_core::secure_http_url(base) {
            return Err(
                "`export.unified_projects_db.base_url` must be https (plain http only on loopback)"
                    .into(),
            );
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Ok(Self {
            inner: Arc::new(Inner {
                url: format!(
                    "{base}/v0/{}/{}",
                    config.base_id,
                    percent_encode(&config.table)
                ),
                token,
                program: config.program.clone(),
                fields: config.fields.clone(),
                agent,
            }),
        })
    }
}

impl Inner {
    /// The request body for a record, or a terminal error if it is not one
    /// that may be exported.
    fn body(&self, record: &ExportRecord) -> Result<String, ExportError> {
        let terminal = |m: &str| ExportError::Terminal(m.into());
        if !record.exportable() {
            return Err(terminal("only an approve or deflate Verdict is exported"));
        }
        let (Some(hours), Some(repo), Some(verdict)) =
            (record.approved_hours, &record.repo_url, &record.verdict)
        else {
            return Err(terminal(
                "the record has no approved hours or no public repo URL",
            ));
        };
        let f = &self.fields;
        let mut fields = Map::new();
        fields.insert(f.hours_spent.clone(), json!(hours));
        fields.insert(f.code_url.clone(), json!(repo));
        fields.insert(f.approved_at.clone(), json!(iso8601(verdict.decided_at_ms)));
        fields.insert(f.ysws_name.clone(), json!(self.program));
        let merge_on = match &f.submission_key {
            Some(key) => {
                fields.insert(key.clone(), json!(record.bundle_id));
                key.clone()
            }
            None => f.code_url.clone(),
        };
        let body = json!({
            "performUpsert": { "fieldsToMergeOn": [merge_on] },
            "typecast": false,
            "records": [{ "fields": Value::Object(fields) }],
        });
        Ok(body.to_string())
    }

    fn send(&self, body: &str) -> Result<(), ExportError> {
        let mut response = self
            .agent
            .patch(&self.url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(body.as_bytes())
            // The transport error text can name the URL, never the token.
            .map_err(|e| ExportError::Retryable(format!("airtable unreachable: {e}")))?;
        let status = response.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        // Only Airtable's error `type` (a code), never the free-text message.
        let kind = response
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|b| serde_json::from_str::<Value>(&b).ok())
            .and_then(|v| v["error"]["type"].as_str().map(str::to_owned))
            .filter(|k| k.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
            .unwrap_or_default();
        let message = format!("airtable answered {status} {kind}");
        match status {
            408 | 429 | 500..=599 => Err(ExportError::Retryable(message)),
            _ => Err(ExportError::Terminal(message)),
        }
    }
}

impl ProjectDbExporter for UnifiedProjectsDbExporter {
    fn name(&self) -> &'static str {
        "unified_projects_db"
    }

    fn export<'a>(&'a self, record: &'a ExportRecord) -> BoxFuture<'a, Result<(), ExportError>> {
        Box::pin(async move {
            let body = self.inner.body(record)?;
            let inner = Arc::clone(&self.inner);
            tokio::task::spawn_blocking(move || inner.send(&body))
                .await
                .map_err(|e| ExportError::Retryable(format!("export task failed: {e}")))?
        })
    }
}

/// Percent-encodes a path segment (RFC 3986 unreserved characters kept).
fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `2026-12-02T10:30:05.123Z` for milliseconds since the Unix epoch.
fn iso8601(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The normalised form of the checkbox a human ticks (see
/// [`normalise_field_name`]).
const SUBMIT_CHECKBOX: &str = "automation - submit to unified ysws";

/// Trim, lowercase, fold hyphen/en-dash/em-dash to ` - ` and collapse
/// whitespace runs, so spelling variants of one Airtable field name compare equal.
fn normalise_field_name(name: &str) -> String {
    let folded: String = name
        .chars()
        .flat_map(|c| match c {
            // Spaces around the dash are insignificant: `A-B` equals `A - B`.
            '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' => vec![' ', '-', ' '],
            c => vec![c],
        })
        .collect();
    folded
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_iso_8601_utc() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601(1_796_207_405_123), "2026-12-02T10:30:05.123Z");
        // Leap day.
        assert_eq!(iso8601(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
    }

    #[test]
    fn table_names_are_percent_encoded() {
        assert_eq!(percent_encode("Approved Projects"), "Approved%20Projects");
        assert_eq!(percent_encode("a/b?c"), "a%2Fb%3Fc");
    }
}
