//! Seam: `UnifiedProjectsDbExporter` against a local HTTP server shaped like
//! the Airtable API (`common/airtable.rs`): field mapping, the auth header,
//! idempotent upsert, retryable (429/5xx, no connection) vs terminal (other
//! 4xx) errors, and that only an approved or deflated record is sent. No
//! database, so it runs on all 3 OSes.
//!
//! The field names are Hack Club's published `airbridge` names and are NOT
//! verified against the live base (spec Open question 4); the fake only
//! proves the exporter writes whatever names the config maps.

mod common;

use common::airtable::{self, *};
use serde_json::{Value, json};
use traction_server::config::{Config, UnifiedProjectsDb};
use traction_server::export::{
    ExportError, ExportRecord, ProjectDbExporter, TriageSummary, UnifiedProjectsDbExporter,
    VerdictSummary, VerificationResult,
};
use traction_server::verdict::{ReasonCode, VerdictKind};

const DECIDED_AT_MS: i64 = 1_796_207_405_123; // 2026-12-02T10:30:05.123Z

fn settings(fake: &FakeAirtable) -> UnifiedProjectsDb {
    UnifiedProjectsDb {
        enabled: true,
        base_url: fake.base.clone(),
        base_id: BASE_ID.into(),
        program: "Traction".into(),
        ..UnifiedProjectsDb::default()
    }
}

fn exporter(config: &UnifiedProjectsDb) -> UnifiedProjectsDbExporter {
    UnifiedProjectsDbExporter::from_config(config, |_| Some(TOKEN.into())).unwrap()
}

fn record(bundle: &str, kind: VerdictKind, approved_hours: f64) -> ExportRecord {
    ExportRecord {
        bundle_id: bundle.into(),
        logged_sec: 7_200,
        logged_hours: 2.0,
        approved_sec: Some((approved_hours * 3600.0) as u64),
        approved_hours: Some(approved_hours),
        verdict: Some(VerdictSummary {
            kind,
            reasons: vec![ReasonCode::ALL[0]],
            decided_at_ms: DECIDED_AT_MS,
        }),
        triage: TriageSummary {
            colour: "green".into(),
            reasons: vec![],
        },
        repo_url: Some("https://github.com/octo/public-repo".into()),
        verification: VerificationResult {
            verified: true,
            failure_code: None,
        },
        engine_id: "heuristic".into(),
        rubric_version: "r2".into(),
    }
}

#[tokio::test]
async fn an_approval_is_upserted_with_the_mapped_fields_and_the_bearer_token() {
    let fake = airtable::start(&[]).await;
    let exporter = exporter(&settings(&fake));
    exporter
        .export(&record("b1", VerdictKind::Approve, 2.0))
        .await
        .unwrap();

    let requests = fake.state.requests.lock().unwrap();
    let request = &requests[0];
    assert_eq!(request.authorization, format!("Bearer {TOKEN}"));
    assert_eq!(request.content_type, "application/json");
    // The table name is percent-encoded in the path.
    assert_eq!(request.target, format!("/v0/{BASE_ID}/Approved%20Projects"));
    assert_eq!(
        request.body["performUpsert"]["fieldsToMergeOn"],
        json!(["Code URL"])
    );
    let fields = &request.body["records"][0]["fields"];
    assert_eq!(
        *fields,
        json!({
            "Hours Spent": 2.0,
            "Code URL": "https://github.com/octo/public-repo",
            "Approved At": "2026-12-02T10:30:05.123Z",
            "YSWS-Name": "Traction",
        })
    );
    // The human-ticked checkbox is never sent.
    assert!(!request.body.to_string().contains("Automation"));
}

#[tokio::test]
async fn exporting_again_updates_the_one_record_and_a_deflation_corrects_the_hours() {
    let fake = airtable::start(&[]).await;
    let exporter = exporter(&settings(&fake));
    let approve = record("b1", VerdictKind::Approve, 2.0);
    exporter.export(&approve).await.unwrap();
    exporter.export(&approve).await.unwrap();
    assert_eq!(fake.records().len(), 1);
    assert_eq!(fake.records()[0]["Hours Spent"], 2.0);

    // The same submission, later deflated: the same record, new hours.
    exporter
        .export(&record("b1", VerdictKind::Deflate, 0.5))
        .await
        .unwrap();
    assert_eq!(fake.records().len(), 1);
    assert_eq!(fake.records()[0]["Hours Spent"], 0.5);
    assert_eq!(fake.request_count(), 3);
}

#[tokio::test]
async fn a_configured_submission_key_keeps_one_record_per_submission() {
    let fake = airtable::start(&["Traction Submission"]).await;
    let mut config = settings(&fake);
    config.fields.submission_key = Some("Traction Submission".into());
    let exporter = exporter(&config);
    exporter
        .export(&record("b1", VerdictKind::Approve, 1.0))
        .await
        .unwrap();
    exporter
        .export(&record("b2", VerdictKind::Approve, 1.5))
        .await
        .unwrap();
    exporter
        .export(&record("b1", VerdictKind::Approve, 1.0))
        .await
        .unwrap();
    // Two submissions of one repo are two records; a repeat is not a third.
    assert_eq!(fake.records().len(), 2);
    let requests = fake.state.requests.lock().unwrap();
    assert_eq!(
        requests[0].body["performUpsert"]["fieldsToMergeOn"],
        json!(["Traction Submission"])
    );
    assert_eq!(
        requests[0].body["records"][0]["fields"]["Traction Submission"],
        "b1"
    );
}

#[tokio::test]
async fn field_names_come_from_the_config_so_a_wrong_default_is_fixable_without_code() {
    let fake = airtable::start(&[]).await;
    fake.state.known_fields.lock().unwrap().clear();
    fake.state.known_fields.lock().unwrap().extend(
        ["fldHours", "fldCode", "fldApproved", "fldProgram"]
            .iter()
            .map(|s| (*s).to_owned()),
    );
    let mut config = settings(&fake);
    config.fields.hours_spent = "fldHours".into();
    config.fields.code_url = "fldCode".into();
    config.fields.approved_at = "fldApproved".into();
    config.fields.ysws_name = "fldProgram".into();
    exporter(&config)
        .export(&record("b1", VerdictKind::Approve, 1.0))
        .await
        .unwrap();
    let keys: Vec<String> = fake.records()[0].keys().cloned().collect();
    assert_eq!(keys.len(), 4);
    assert!(keys.iter().all(|k| k.starts_with("fld")));

    // With the defaults against this table the fake refuses: terminal.
    let error = exporter(&settings(&fake))
        .export(&record("b1", VerdictKind::Approve, 1.0))
        .await
        .unwrap_err();
    assert!(matches!(error, ExportError::Terminal(_)), "{error}");
}

#[tokio::test]
async fn rate_limits_and_server_errors_are_retryable_and_succeed_when_tried_again() {
    let fake = airtable::start(&[]).await;
    let exporter = exporter(&settings(&fake));
    *fake.state.fail_with.lock().unwrap() = vec![429, 503, 500, 502];
    let approve = record("b1", VerdictKind::Approve, 1.0);
    for _ in 0..4 {
        let error = exporter.export(&approve).await.unwrap_err();
        assert!(matches!(error, ExportError::Retryable(_)), "{error}");
    }
    assert!(fake.records().is_empty());
    exporter.export(&approve).await.unwrap();
    assert_eq!(fake.records().len(), 1);
}

#[tokio::test]
async fn other_client_errors_are_terminal_and_never_echo_the_token() {
    let fake = airtable::start(&[]).await;
    let exporter = exporter(&settings(&fake));
    let approve = record("b1", VerdictKind::Approve, 1.0);
    for status in [400, 403, 404, 422] {
        *fake.state.fail_with.lock().unwrap() = vec![status];
        let error = exporter.export(&approve).await.unwrap_err();
        assert!(
            matches!(error, ExportError::Terminal(_)),
            "{status}: {error}"
        );
        assert!(!error.to_string().contains(TOKEN));
    }
    // A bad token is a 401 from the server itself.
    let wrong =
        UnifiedProjectsDbExporter::from_config(&settings(&fake), |_| Some("nope".into())).unwrap();
    let error = wrong.export(&approve).await.unwrap_err();
    assert!(matches!(error, ExportError::Terminal(_)), "{error}");
    assert!(!error.to_string().contains("nope"));
}

#[tokio::test]
async fn an_unreachable_server_is_retryable() {
    let fake = airtable::start(&[]).await;
    let config = settings(&fake);
    drop(fake);
    let error = exporter(&config)
        .export(&record("b1", VerdictKind::Approve, 1.0))
        .await
        .unwrap_err();
    assert!(matches!(error, ExportError::Retryable(_)), "{error}");
}

#[tokio::test]
async fn only_an_approve_or_deflate_with_a_public_repo_is_sent() {
    let fake = airtable::start(&[]).await;
    let exporter = exporter(&settings(&fake));

    let flag = record("b1", VerdictKind::Flag, 1.0);
    let mut no_verdict = record("b1", VerdictKind::Approve, 1.0);
    no_verdict.verdict = None;
    let mut no_hours = record("b1", VerdictKind::Approve, 1.0);
    no_hours.approved_hours = None;
    let mut no_repo = record("b1", VerdictKind::Approve, 1.0);
    no_repo.repo_url = None;
    for refused in [flag, no_verdict, no_hours, no_repo] {
        let error = exporter.export(&refused).await.unwrap_err();
        assert!(matches!(error, ExportError::Terminal(_)), "{error}");
    }
    assert_eq!(fake.request_count(), 0);
}

#[test]
fn the_exporter_is_off_by_default_and_its_token_comes_only_from_env_or_a_file() {
    let config = Config::default();
    assert!(!config.export.unified_projects_db.enabled);
    let db = &config.export.unified_projects_db;
    assert_eq!(db.fields.hours_spent, "Hours Spent");
    assert_eq!(db.fields.code_url, "Code URL");
    assert_eq!(db.fields.approved_at, "Approved At");
    assert_eq!(db.fields.ysws_name, "YSWS-Name");

    // An inline token is refused at load.
    let inline = "[export.unified_projects_db]\nenabled = true\ntoken = \"pat.x\"\n";
    assert!(Config::parse(inline).is_err());
    let referenced = "[export.unified_projects_db]\nenabled = true\ntoken_env = \"MY_AT\"\n\
                      [export.unified_projects_db.fields]\nhours_spent = \"fldHours\"\n";
    let parsed = Config::parse(referenced).unwrap();
    let db = parsed.export.unified_projects_db;
    assert_eq!(db.fields.hours_spent, "fldHours");
    assert_eq!(db.fields.code_url, "Code URL");
    assert_eq!(
        db.token(|n| (n == "MY_AT").then(|| "t1".into())).unwrap(),
        "t1"
    );
    assert!(db.token(|_| None).is_err());

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tok");
    std::fs::write(&file, "  from-file\n").unwrap();
    let mut with_file = db.clone();
    with_file.token_file = Some(file.to_string_lossy().into_owned());
    assert_eq!(with_file.token(|_| None).unwrap(), "from-file");
    with_file.token_file = Some(dir.path().join("missing").to_string_lossy().into_owned());
    assert!(with_file.token(|_| Some("env".into())).is_err());
}

#[test]
fn an_enabled_exporter_needs_a_token_a_base_id_a_program_and_a_secure_url() {
    let build = |edit: &dyn Fn(&mut UnifiedProjectsDb), token: Option<&str>| {
        let mut config = UnifiedProjectsDb {
            enabled: true,
            base_id: BASE_ID.into(),
            program: "Traction".into(),
            ..UnifiedProjectsDb::default()
        };
        edit(&mut config);
        UnifiedProjectsDbExporter::from_config(&config, |_| token.map(str::to_owned)).map(|_| ())
    };
    assert!(build(&|_| {}, Some("t")).is_ok());
    assert!(build(&|_| {}, None).is_err());
    assert!(build(&|c| c.base_id.clear(), Some("t")).is_err());
    assert!(build(&|c| c.base_id = "../x".into(), Some("t")).is_err());
    assert!(build(&|c| c.program.clear(), Some("t")).is_err());
    assert!(
        build(
            &|c| c.base_url = "http://api.airtable.com".into(),
            Some("t")
        )
        .is_err()
    );
    assert!(build(&|c| c.base_url = "http://127.0.0.1:1".into(), Some("t")).is_ok());
}

#[tokio::test]
async fn the_request_body_holds_only_the_mapped_fields() {
    let fake = airtable::start(&[]).await;
    exporter(&settings(&fake))
        .export(&record("b1", VerdictKind::Approve, 2.0))
        .await
        .unwrap();
    let requests = fake.state.requests.lock().unwrap();
    let body: &Value = &requests[0].body;
    let mut top: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
    top.sort();
    assert_eq!(top, ["performUpsert", "records", "typecast"]);
    assert_eq!(body["typecast"], false);
    // Nothing else of the record leaks: no bundle id, colour or reasons.
    let text = body.to_string();
    for absent in ["b1", "green", "heuristic", "r2", "verified"] {
        assert!(!text.contains(absent), "{absent} in {text}");
    }
}

#[test]
fn no_logical_field_may_map_to_the_human_ticked_submit_checkbox() {
    let spellings = [
        "Automation - Submit to Unified YSWS",
        "  automation - submit to unified ysws ",
        "AUTOMATION-SUBMIT TO UNIFIED YSWS",
        "Automation \u{2013} Submit  to\tUnified YSWS",
        "Automation \u{2014} Submit to Unified YSWS",
    ];
    type Setter = fn(&mut UnifiedProjectsDb, String);
    let setters: [Setter; 5] = [
        |c, v| c.fields.hours_spent = v,
        |c, v| c.fields.code_url = v,
        |c, v| c.fields.approved_at = v,
        |c, v| c.fields.ysws_name = v,
        |c, v| c.fields.submission_key = Some(v),
    ];
    for spelling in spellings {
        for set in setters {
            let mut config = UnifiedProjectsDb {
                enabled: true,
                base_id: BASE_ID.into(),
                program: "Traction".into(),
                ..UnifiedProjectsDb::default()
            };
            set(&mut config, spelling.to_owned());
            let result = UnifiedProjectsDbExporter::from_config(&config, |_| Some("t".into()));
            assert!(result.is_err(), "{spelling:?} must be refused");
        }
    }
}
