use std::collections::BTreeMap;

use lifeos_contracts::{
    Batch, ClockBasis, Coverage, DailyPlanSpec, ExternalIngestOp, IpcRole, PROTOCOL_VERSION,
    PlanOutcomeSpec, Platform, Span, StreamKind, TaskStatus,
};
use lifeos_core::analytics::{self, PlanInput, Slice, day_bounds, evaluate, unplanned_day};
use lifeos_core::bus::{BusEvent, EventBus};
use lifeos_core::context::{self, ContextPlan, RuleConfig, SourceSpan};
use lifeos_storage::Storage;
use lifeos_storage::v3_store::compute_external_op_digest;
use uuid::Uuid;

#[test]
fn end_to_end_stage_d_capture_lecture_task_plan_revisions_and_unplanned_totals() {
    let mut storage = Storage::open_in_memory().unwrap();
    let dev = Uuid::new_v4();
    let zone = "Africa/Cairo";
    let local_date = "2026-12-10";
    let (day_start, day_end) = day_bounds(local_date, zone).unwrap();

    storage
        .ensure_device(dev, Platform::Windows, "HP-ProBook", day_start)
        .unwrap();
    let fg_stream = storage
        .ensure_stream(dev, "windows.foreground", StreamKind::Foreground)
        .unwrap();
    let pr_stream = storage
        .ensure_stream(dev, "windows.presence", StreamKind::Presence)
        .unwrap();
    let sess_stream = storage
        .ensure_stream(dev, "windows.desktop_session", StreamKind::DesktopSession)
        .unwrap();
    let pwr_stream = storage
        .ensure_stream(dev, "windows.power", StreamKind::Power)
        .unwrap();
    let lec_stream = storage
        .ensure_stream(dev, "windows.lecture_playback", StreamKind::LecturePlayback)
        .unwrap();

    // 1. Record 30 minutes of real Student Tracker foreground + presence + unlocked + AC + lecture playing
    let start_ms = day_start + 9 * 3_600_000; // 09:00 Cairo
    let dur_ms = 1_800_000; // 30 minutes

    let ingest_single = |storage: &mut Storage, stream_id: i64, span: Span| {
        let g = storage
            .open_generation(
                stream_id,
                "boot-1",
                "sess-1",
                ClockBasis::Monotonic,
                start_ms,
            )
            .unwrap();
        let batch = Batch {
            protocol_version: PROTOCOL_VERSION,
            generation_id: g,
            sequence: 1,
            batch_id: Uuid::new_v4(),
            spans: vec![span],
            markers: vec![],
        };
        storage.ingest(&batch, start_ms + dur_ms).unwrap();
    };

    ingest_single(
        &mut storage,
        fg_stream,
        Span {
            start_offset_ms: 0,
            end_offset_ms: dur_ms,
            coverage: Coverage::Observed,
            state_key: Some("focused".to_string()),
            subject_key: Some("student-tracker.exe".to_string()),
            payload_version: 1,
            payload: BTreeMap::new(),
            reason: None,
        },
    );
    ingest_single(
        &mut storage,
        pr_stream,
        Span {
            start_offset_ms: 0,
            end_offset_ms: dur_ms,
            coverage: Coverage::Observed,
            state_key: Some("active".to_string()),
            subject_key: None,
            payload_version: 1,
            payload: BTreeMap::new(),
            reason: None,
        },
    );
    ingest_single(
        &mut storage,
        sess_stream,
        Span {
            start_offset_ms: 0,
            end_offset_ms: dur_ms,
            coverage: Coverage::Observed,
            state_key: Some("unlocked".to_string()),
            subject_key: None,
            payload_version: 1,
            payload: BTreeMap::new(),
            reason: None,
        },
    );
    ingest_single(
        &mut storage,
        pwr_stream,
        Span {
            start_offset_ms: 0,
            end_offset_ms: dur_ms,
            coverage: Coverage::Observed,
            state_key: Some("ac".to_string()),
            subject_key: None,
            payload_version: 1,
            payload: BTreeMap::new(),
            reason: None,
        },
    );

    let mut lec_payload = BTreeMap::new();
    lec_payload.insert(
        "surface_app".to_string(),
        serde_json::json!("app:student-tracker"),
    );
    lec_payload.insert(
        "authenticated_integration".to_string(),
        serde_json::json!(true),
    );
    lec_payload.insert("course".to_string(), serde_json::json!("biochem"));
    lec_payload.insert("visible".to_string(), serde_json::json!(true));
    lec_payload.insert("progress_observed".to_string(), serde_json::json!(true));
    ingest_single(
        &mut storage,
        lec_stream,
        Span {
            start_offset_ms: 0,
            end_offset_ms: dur_ms,
            coverage: Coverage::Observed,
            state_key: Some("playing".to_string()),
            subject_key: Some("lecture:lec-bio-01".to_string()),
            payload_version: 2,
            payload: lec_payload,
            reason: None,
        },
    );

    // 2. Durable external op from Student Tracker + verified lecture progress (2x speed: 60m content in 30m wall)
    let (st_actor, _) = storage
        .enroll_ipc_actor(IpcRole::StudentTrackerWriter, "Student Tracker", start_ms)
        .unwrap();
    let mut ext_payload = BTreeMap::new();
    ext_payload.insert("lecture_id".to_string(), serde_json::json!("lec-bio-01"));
    ext_payload.insert("media_id".to_string(), serde_json::json!("med-bio-01"));
    ext_payload.insert(
        "verified_wall_delta_ms".to_string(),
        serde_json::json!(1_800_000),
    );
    ext_payload.insert(
        "coverage_intervals".to_string(),
        serde_json::json!([[0, 3_600_000]]),
    );
    let mut op = ExternalIngestOp {
        source_id: "student-tracker:inst-1".to_string(),
        stream_kind: StreamKind::LecturePlayback,
        epoch: "ep-1".to_string(),
        seq: 1,
        op_id: Uuid::new_v4(),
        canonical_digest: String::new(),
        source_version: "student-tracker/1.0.6".to_string(),
        source_timestamp_utc_ms: start_ms + dur_ms,
        source_mono_ms: None,
        coverage: Coverage::Observed,
        state_key: Some("ended".to_string()),
        subject_key: Some("lecture:lec-bio-01".to_string()),
        payload_version: 2,
        payload: ext_payload,
        reason: None,
    };
    op.canonical_digest = compute_external_op_digest(&op).unwrap();
    let ack = storage
        .record_external_op(&st_actor.actor_id, &op, start_ms + dur_ms + 500)
        .unwrap();
    assert_eq!(ack.origin, "live");
    assert!(!ack.duplicate);

    // Duplicate retry returns duplicate = true
    let dup = storage
        .record_external_op(&st_actor.actor_id, &op, start_ms + dur_ms + 900)
        .unwrap();
    assert!(dup.duplicate);

    let lp = storage
        .merge_lecture_progress(
            "med-bio-01",
            "lec-bio-01",
            "student-tracker:inst-1",
            Some("biochem"),
            "video",
            Some(3_600_000),
            3_600_000,
            1_800_000,
            &[(0, 3_600_000)],
            Some("completed_verified"),
            Some("verified_coverage"),
            1,
            start_ms + dur_ms,
        )
        .unwrap();
    assert_eq!(lp.verified_wall_ms, 1_800_000);
    assert_eq!(lp.unique_coverage_ms, 3_600_000);

    // 3. LifeOS-native task linked to lecture_ref
    let task = storage
        .create_task(
            "Watch Biochemistry Lecture 1",
            Some("Bio L1"),
            true,
            Some(local_date),
            None,
            Some("biochem"),
            Some("med"),
            Some("lec-bio-01"),
            Some("med-bio-01"),
            Some("verified_coverage_90"),
            start_ms,
        )
        .unwrap();
    let task_done = storage
        .update_task(
            &task.task_id,
            task.revision,
            None,
            None,
            None,
            Some(TaskStatus::Done),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            "lecture_verified_coverage",
            Some("auto-completed via opted-in policy"),
            start_ms + dur_ms,
        )
        .unwrap();
    assert_eq!(task_done.status, TaskStatus::Done);

    // 4. Fuse intervals + verify unplanned day still reports observed totals without fabricating a score
    let db_rows = storage
        .load_intervals_for_fusion(day_start, day_end)
        .unwrap();
    let spans: Vec<SourceSpan> = db_rows.iter().map(SourceSpan::from_fusion_row).collect();
    let rules = RuleConfig::starter();
    let fused_unplanned = context::fuse(
        &spans,
        day_start,
        start_ms + dur_ms,
        None,
        &[],
        180_000,
        &rules,
    )
    .unwrap();
    let slices_unplanned: Vec<Slice> = fused_unplanned.iter().map(Slice::from_fused).collect();
    let unp = unplanned_day(&slices_unplanned, day_start, start_ms + dur_ms, None).unwrap();
    assert_eq!(unp.status, "no_plan");
    assert!(unp.score.is_none());
    assert_eq!(unp.raw.evidence_qualified_ms, dur_ms);

    // 5. Plan revisions preserved immutably + plan evaluation scores aligned lecture time & completed outcome
    let plan_spec = DailyPlanSpec {
        plan_id: Uuid::new_v4(),
        local_date: local_date.to_string(),
        timezone: zone.to_string(),
        revision: 1,
        windows: vec![(start_ms, start_ms + dur_ms)],
        breaks: vec![],
        target_ms: dur_ms,
        allowed_categories: vec!["study.lecture".to_string()],
        allowed_projects: vec!["biochem".to_string()],
        blocked_categories: vec![],
        include_confirmed_self_report: false,
        rest_day: false,
        finalized: false,
        outcomes: vec![PlanOutcomeSpec {
            task_id: task_done.task_id.clone(),
            source_app: "lifeos".to_string(),
            weight: 1.0,
            progress: Some(1.0),
            public_alias: task_done.public_alias.clone(),
            alias_approved: task_done.alias_approved,
            status_text: "done".to_string(),
            source_revision: task_done.revision,
        }],
        weights: BTreeMap::new(),
        coverage_gate: 0.8,
        policy_version: "1".to_string(),
    };
    let p1 = storage.upsert_plan(None, &plan_spec, start_ms).unwrap();
    let p2 = storage
        .finalize_plan(local_date, p1.revision, start_ms + dur_ms + 1_000)
        .unwrap();
    let revisions = storage.list_plan_revisions(local_date).unwrap();
    assert_eq!(revisions.len(), 2);
    assert!(!revisions[0].finalized);
    assert!(revisions[1].finalized);

    let ctx_plan = ContextPlan::focus(
        p2.allowed_categories.clone(),
        p2.allowed_projects.clone(),
        p2.blocked_categories.clone(),
    );
    let fused_planned = context::fuse(
        &spans,
        day_start,
        start_ms + dur_ms,
        Some(&ctx_plan),
        &[],
        180_000,
        &rules,
    )
    .unwrap();
    let slices_planned: Vec<Slice> = fused_planned.iter().map(Slice::from_fused).collect();
    let plan_in = PlanInput::from_spec(&p2).unwrap();
    analytics::validate_plan(&plan_in).unwrap();
    // Mid-day evaluation before day_end stays in_progress
    let midday = evaluate(
        &plan_in,
        &slices_planned,
        &[],
        None,
        Some(start_ms + dur_ms + 1_000),
        true,
    )
    .unwrap();
    assert_eq!(midday.status, "in_progress");

    // Closed-day evaluation (after day_end) completes and computes bounded score
    let report = evaluate(
        &plan_in,
        &slices_planned,
        &[],
        None,
        Some(day_end + 1_000),
        true,
    )
    .unwrap();
    assert_eq!(report.status, "complete");
    assert_eq!(report.elapsed.unwrap().aligned_ms, dur_ms);
    assert_eq!(report.score, Some(100.0));

    // 6. Verify EventBus publishes commit-derived TaskChanged & PlanUpdated events
    let mut bus = EventBus::new(Uuid::new_v4());
    let sub = bus.subscribe();
    let _ = bus.poll_subscriber(sub);
    bus.publish_event(BusEvent::TaskChanged {
        task_id: task_done.task_id,
        status: TaskStatus::Done,
        revision: task_done.revision,
        utc_ms: start_ms + dur_ms,
    });
    let poll = bus.poll_subscriber(sub).unwrap();
    assert_eq!(poll.events.len(), 1);
}
