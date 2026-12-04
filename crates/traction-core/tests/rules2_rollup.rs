//! Seam: the pure rollup under `traction-rules/2` populates the signed
//! change evidence (`file_mutations`, `agent_cloud_sec`) from events;
//! `traction-rules/1` output is unchanged (fields absent).

use traction_core::{
    AttributionSource, EndReason, EventType, HarnessId, MetricsOnly, NetworkClass, PresenceMinute,
    RollupInput, SCHEMA_VERSION, TRACTION_RULES_1, TRACTION_RULES_2, TractionEvent, WorkBucket,
    work_buckets,
};

const MIN: u64 = 60_000;
const T0: u64 = 1_800_000_000_000 - 1_800_000_000_000 % (2 * MIN);
const P: &str = "git:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn ev(
    n: u32,
    ts: u64,
    kind: EventType,
    session: Option<&str>,
    harness: HarnessId,
    net: NetworkClass,
) -> TractionEvent {
    TractionEvent {
        schema_version: SCHEMA_VERSION,
        event_id: format!("ev-{n:06}"),
        timestamp_ms: ts,
        harness_id: session.map(|_| harness),
        session_id: session.map(str::to_owned),
        parent_orchestrator_id: None,
        event_type: kind,
        end_reason: (kind == EventType::TurnEnd).then_some(EndReason::Completed),
        cwd: None,
        project_id: Some(P.to_owned()),
        model_id: None,
        network_class: net,
        attribution_source: AttributionSource::HarnessHook,
        metrics_only: MetricsOnly::default(),
    }
}

fn run(rules: &traction_core::Ruleset, events: &[TractionEvent]) -> Vec<WorkBucket> {
    let presence: Vec<PresenceMinute> = Vec::new();
    work_buckets(
        rules,
        &RollupInput {
            events,
            presence: &presence,
            commits: &[],
            baseline: &[],
            from_ms: T0,
            to_ms: T0 + 10 * MIN,
        },
    )
}

fn at(b: &[WorkBucket], minute: u64) -> &WorkBucket {
    b.iter()
        .find(|b| b.minute_start_ms == T0 + minute * MIN)
        .expect("bucket")
}

fn turn(
    n: u32,
    start: u64,
    end: u64,
    s: &str,
    h: HarnessId,
    c: NetworkClass,
) -> Vec<TractionEvent> {
    vec![
        ev(n, start, EventType::PromptSubmit, Some(s), h, c),
        ev(n + 1, end, EventType::TurnEnd, Some(s), h, c),
    ]
}

fn manual_mutation(n: u32, ts: u64) -> TractionEvent {
    ev(
        n,
        ts,
        EventType::FileMutation,
        None,
        HarnessId::ClaudeCode,
        NetworkClass::Manual,
    )
}

#[test]
fn rules2_counts_every_mutation_whatever_its_attribution() {
    let events = vec![
        ev(
            1,
            T0 + 1_000,
            EventType::FileMutation,
            Some("s"),
            HarnessId::ClaudeCode,
            NetworkClass::CloudApi,
        ),
        manual_mutation(2, T0 + 2_000),
        manual_mutation(3, T0 + 3_000),
        manual_mutation(4, T0 + MIN + 1),
    ];
    let b = run(&TRACTION_RULES_2, &events);
    assert_eq!(at(&b, 0).file_mutations, Some(3));
    assert_eq!(at(&b, 1).file_mutations, Some(1));
    assert_eq!(at(&b, 0).agent_cloud_sec, Some(0));
    assert_eq!(at(&b, 0).ruleset_id, "traction-rules/2");
}

#[test]
fn rules2_saturates_file_mutations_at_the_per_minute_max() {
    let max = TRACTION_RULES_2.file_mutations_per_minute_max;
    let events: Vec<_> = (0..max + 50)
        .map(|i| manual_mutation(i, T0 + 1_000 + u64::from(i % 50_000)))
        .collect();
    let b = run(&TRACTION_RULES_2, &events);
    assert_eq!(at(&b, 0).file_mutations, Some(max));
}

#[test]
fn rules2_a_local_model_session_contributes_zero_cloud_seconds() {
    let events = turn(
        1,
        T0,
        T0 + 40_000,
        "local",
        HarnessId::OpenCode,
        NetworkClass::LocalModel,
    );
    let b = run(&TRACTION_RULES_2, &events);
    assert_eq!(at(&b, 0).agent_compute_sec, 40);
    assert_eq!(at(&b, 0).agent_cloud_sec, Some(0));
}

#[test]
fn rules2_counts_the_cloud_session_but_not_the_local_one_in_one_minute() {
    // Different Projects, so each keeps its own half of every shared second.
    let mut events = turn(
        1,
        T0,
        T0 + 40_000,
        "cloud",
        HarnessId::ClaudeCode,
        NetworkClass::CloudApi,
    );
    let mut local = turn(
        10,
        T0,
        T0 + 40_000,
        "local",
        HarnessId::OpenCode,
        NetworkClass::LocalModel,
    );
    for e in &mut local {
        e.project_id =
            Some("git:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into());
    }
    events.extend(local);
    let b = run(&TRACTION_RULES_2, &events);
    let cloud = b.iter().find(|b| b.project_id == P).unwrap();
    let local = b
        .iter()
        .find(|b| {
            b.project_id == "git:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        })
        .unwrap();
    assert_eq!(cloud.agent_compute_sec, 20);
    assert_eq!(cloud.agent_cloud_sec, Some(20));
    assert_eq!(local.agent_compute_sec, 20);
    assert_eq!(local.agent_cloud_sec, Some(0));
}

#[test]
fn rules2_a_same_project_cloud_and_local_overlap_counts_as_cloud() {
    let mut events = turn(
        1,
        T0,
        T0 + 40_000,
        "cloud",
        HarnessId::ClaudeCode,
        NetworkClass::CloudApi,
    );
    events.extend(turn(
        10,
        T0,
        T0 + 40_000,
        "local",
        HarnessId::OpenCode,
        NetworkClass::LocalModel,
    ));
    let b = run(&TRACTION_RULES_2, &events);
    assert_eq!(at(&b, 0).agent_compute_sec, 40);
    assert_eq!(at(&b, 0).agent_cloud_sec, Some(40));
}

#[test]
fn rules2_a_mutation_only_bucket_has_no_human_agent_or_credit_seconds() {
    let b = run(&TRACTION_RULES_2, &[manual_mutation(1, T0 + 1_000)]);
    let bucket = at(&b, 0);
    assert_eq!(bucket.file_mutations, Some(1));
    assert_eq!(bucket.human_active_sec, 0);
    assert_eq!(bucket.agent_compute_sec, 0);
    assert_eq!(bucket.agent_cloud_sec, Some(0));
    assert_eq!(bucket.struggle_credit_sec, 0);
}

#[test]
fn rules2_cloud_seconds_never_exceed_agent_seconds() {
    let mut events = turn(
        1,
        T0,
        T0 + 60_000,
        "a",
        HarnessId::ClaudeCode,
        NetworkClass::CloudApi,
    );
    events.extend(turn(
        3,
        T0 + 10_000,
        T0 + 50_000,
        "b",
        HarnessId::CodexCli,
        NetworkClass::CloudApi,
    ));
    for b in run(&TRACTION_RULES_2, &events) {
        let cloud = b.agent_cloud_sec.expect("rules/2 carries it");
        assert!(cloud <= b.agent_compute_sec, "{b:?}");
        assert_eq!(cloud, b.agent_compute_sec, "all cloud: {b:?}");
    }
}

#[test]
fn rules1_output_is_unchanged_and_carries_no_evidence() {
    let mut events = turn(
        1,
        T0,
        T0 + 30_000,
        "s",
        HarnessId::ClaudeCode,
        NetworkClass::CloudApi,
    );
    events.push(manual_mutation(90, T0 + 5_000));
    let b = run(&TRACTION_RULES_1, &events);
    assert!(!b.is_empty());
    assert!(
        b.iter()
            .all(|b| b.file_mutations.is_none() && b.agent_cloud_sec.is_none())
    );
    assert!(b.iter().all(|b| b.ruleset_id == "traction-rules/1"));
}

#[test]
fn rules2_emitted_buckets_pass_validation() {
    let mut events = turn(
        1,
        T0,
        T0 + 30_000,
        "s",
        HarnessId::ClaudeCode,
        NetworkClass::CloudApi,
    );
    events.push(manual_mutation(90, T0 + 5_000));
    events.push(manual_mutation(91, T0 + 3 * MIN));
    for b in run(&TRACTION_RULES_2, &events) {
        traction_core::sync::validate_work_bucket(&b).expect("valid");
    }
}
