//! The default exporter: the record as a pretty JSON document, one file per
//! submission in a configured directory. `$0`, no network.

use std::path::PathBuf;

use super::{BoxFuture, ExportError, ExportRecord, ProjectDbExporter};

pub struct JsonAuditExporter {
    dir: PathBuf,
}

impl JsonAuditExporter {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The document for a record: the same bytes every time for the same
    /// record, so a repeated export rewrites an identical file.
    pub fn document(record: &ExportRecord) -> Result<String, ExportError> {
        serde_json::to_string_pretty(record).map_err(|e| ExportError::Terminal(e.to_string()))
    }

    fn write(&self, record: &ExportRecord) -> Result<(), ExportError> {
        // The bundle id names the file; refuse anything that could climb out.
        let id = &record.bundle_id;
        let safe = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !safe {
            return Err(ExportError::Terminal(
                "bundle id is not a safe file name".into(),
            ));
        }
        let body = Self::document(record)?;
        std::fs::create_dir_all(&self.dir).map_err(|e| ExportError::Retryable(e.to_string()))?;
        let target = self.dir.join(format!("{id}.json"));
        let temp = self.dir.join(format!(".{id}.json.tmp"));
        std::fs::write(&temp, body).map_err(|e| ExportError::Retryable(e.to_string()))?;
        std::fs::rename(&temp, &target).map_err(|e| ExportError::Retryable(e.to_string()))
    }
}

impl ProjectDbExporter for JsonAuditExporter {
    fn name(&self) -> &'static str {
        "json_audit"
    }

    fn export<'a>(&'a self, record: &'a ExportRecord) -> BoxFuture<'a, Result<(), ExportError>> {
        Box::pin(async move { self.write(record) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{TriageSummary, VerificationResult};

    fn record(id: &str) -> ExportRecord {
        ExportRecord {
            bundle_id: id.into(),
            logged_sec: 60,
            logged_hours: 0.02,
            approved_sec: None,
            approved_hours: None,
            verdict: None,
            triage: TriageSummary {
                colour: "green".into(),
                reasons: vec![],
            },
            repo_url: None,
            verification: VerificationResult {
                verified: true,
                failure_code: None,
            },
            engine_id: "heuristic".into(),
            rubric_version: "r".into(),
        }
    }

    #[tokio::test]
    async fn exporting_twice_leaves_one_identical_file() {
        let dir = tempfile::tempdir().unwrap();
        let exporter = JsonAuditExporter::new(dir.path().join("out"));
        exporter.export(&record("b1")).await.unwrap();
        let path = dir.path().join("out/b1.json");
        let first = std::fs::read(&path).unwrap();
        exporter.export(&record("b1")).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), first);
        assert_eq!(
            std::fs::read_dir(dir.path().join("out")).unwrap().count(),
            1
        );
    }

    #[tokio::test]
    async fn an_unsafe_bundle_id_is_a_terminal_error() {
        let dir = tempfile::tempdir().unwrap();
        let exporter = JsonAuditExporter::new(dir.path());
        let error = exporter.export(&record("../x")).await.unwrap_err();
        assert!(matches!(error, ExportError::Terminal(_)));
    }

    #[tokio::test]
    async fn an_unwritable_directory_is_retryable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        let exporter = JsonAuditExporter::new(file.join("sub"));
        let error = exporter.export(&record("b1")).await.unwrap_err();
        assert!(matches!(error, ExportError::Retryable(_)));
    }
}
