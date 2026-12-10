use std::collections::BTreeMap;

use lifeos_contracts::{Coverage, StreamKind};
use lifeos_core::analytics::{
    MINUTE_MS as M, ManualEntry, OutcomeInput, PlanInput, PlaybackSegment, Slice, day_bounds,
    evaluate, lecture_progress, outcomes_summary, unplanned_day, weekly,
};
use lifeos_core::context::{ContextPlan, RuleConfig, SourceSpan, fuse, sanitize_browser};
use serde_json::{Map, json};

const D: i64 = 24 * 60 * M;

#[allow(clippy::too_many_arguments)]
fn sl(
    a: i64,
    b: i64,
    alignment: &str,
    category: &str,
    project: Option<&str>,
    engagement: &str,
    confidence: &str,
    hard_boundary: bool,
) -> Slice {
    Slice {
        start: a * M,
        end: b * M,
        category: category.to_string(),
        project: project.map(str::to_string),
        engagement: engagement.to_string(),
        alignment: alignment.to_string(),
        confidence: confidence.to_string(),
        hard_boundary,
    }
}

fn sl_def(a: i64, b: i64) -> Slice {
    sl(
        a,
        b,
        "aligned",
        "study.lecture",
        Some("bio"),
        "interactive_evidence",
        "high",
        false,
    )
}

fn pl(
    target_min: i64,
    windows: Vec<(i64, i64)>,
    breaks: Vec<(i64, i64)>,
    outcomes: Vec<OutcomeInput>,
) -> PlanInput {
    PlanInput {
        day_start: 0,
        day_end: D,
        windows: windows.into_iter().map(|(a, b)| (a * M, b * M)).collect(),
        breaks: breaks.into_iter().map(|(a, b)| (a * M, b * M)).collect(),
        target_ms: target_min * M,
        outcomes,
        weights: PlanInput::default_weights(),
        include_confirmed_self_report: false,
        coverage_gate: 0.8,
        rest_day: false,
        policy_version: "1".to_string(),
        plan_version: "1".to_string(),
    }
}

fn default_outcomes() -> Vec<OutcomeInput> {
    vec![
        OutcomeInput {
            task_id: "major".to_string(),
            weight: 4.0,
            progress: Some(1.0),
        },
        OutcomeInput {
            task_id: "small".to_string(),
            weight: 1.0,
            progress: Some(0.0),
        },
    ]
}

fn standard_rows() -> Vec<Slice> {
    vec![
        sl_def(0, 90),
        sl(
            90,
            110,
            "unplanned",
            "development.coding",
            Some("lifeos"),
            "interactive_evidence",
            "high",
            false,
        ),
        sl(
            110,
            120,
            "off_plan_candidate",
            "entertainment.short_form",
            None,
            "interactive_evidence",
            "high",
            false,
        ),
    ]
}

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-8, "{a} != {b}");
}

#[test]
fn checks_01_to_20_scoring_plans_and_outcomes() {
    let p = pl(120, vec![(0, 120)], vec![], default_outcomes());
    let standard = standard_rows();

    // 01
    let r1 = evaluate(&p, &standard, &[], None, None, true).unwrap();
    assert_eq!(r1.status, "complete");
    approx(r1.score.unwrap(), 77.5);
    approx(r1.elapsed.as_ref().unwrap().known_alignment.unwrap(), 0.75);
    assert_eq!(r1.elapsed.as_ref().unwrap().aligned_ms, 90 * M);
    approx(r1.outcomes.as_ref().unwrap().lower.unwrap(), 0.8);

    // 02
    let missing = vec![
        sl_def(0, 90),
        sl(
            90,
            100,
            "unplanned",
            "development.coding",
            Some("lifeos"),
            "interactive_evidence",
            "high",
            false,
        ),
    ];
    let r2 = evaluate(&p, &missing, &[], None, None, true).unwrap();
    assert_eq!(r2.status, "range");
    assert!(r2.score.is_none());
    approx(
        r2.elapsed.as_ref().unwrap().coverage.unwrap(),
        100.0 / 120.0,
    );
    approx(r2.score_range.unwrap().0, 77.5);
    approx(r2.score_range.unwrap().1, 85.0 + 5.0 / 6.0);

    // 03
    let r3 = evaluate(&p, &[sl_def(0, 60)], &[], None, None, true).unwrap();
    assert_eq!(r3.status, "insufficient_evidence");
    assert!(r3.score.is_none());

    // 04
    let r4 = evaluate(&p, &[], &[], None, None, true).unwrap();
    assert_eq!(r4.status, "insufficient_evidence");
    assert_eq!(r4.elapsed.as_ref().unwrap().unknown_ms, 120 * M);
    approx(r4.elapsed.as_ref().unwrap().coverage.unwrap(), 0.0);
    assert!(r4.score.is_none());

    // 05
    let r5 = evaluate(&p, &standard, &[], None, Some(60 * M), false).unwrap();
    assert_eq!(r5.status, "in_progress");
    assert!(r5.score.is_none());
    assert_eq!(r5.elapsed.as_ref().unwrap().scope_ms, 60 * M);
    approx(r5.elapsed.as_ref().unwrap().coverage.unwrap(), 1.0);
    approx(r5.aligned_target_progress.unwrap(), 0.5);

    // 06
    assert_eq!(
        unplanned_day(&standard, 0, D, None).unwrap().status,
        "no_plan"
    );

    // 07
    let mut p_rest = p.clone();
    p_rest.rest_day = true;
    let r7 = evaluate(&p_rest, &[], &[], None, None, true).unwrap();
    assert_eq!(r7.status, "rest_day");
    assert!(r7.score.is_none());

    // 08
    let pp8 = pl(90, vec![(0, 120)], vec![(30, 60)], default_outcomes());
    let rows8 = vec![
        sl_def(0, 30),
        sl(
            30,
            60,
            "break",
            "rest.break",
            None,
            "interactive_evidence",
            "high",
            false,
        ),
        sl_def(60, 120),
    ];
    let r8 = evaluate(&pp8, &rows8, &[], None, None, true).unwrap();
    assert_eq!(r8.elapsed.as_ref().unwrap().scope_ms, 90 * M);
    assert_eq!(r8.elapsed.as_ref().unwrap().aligned_ms, 90 * M);
    approx(r8.elapsed.as_ref().unwrap().coverage.unwrap(), 1.0);
    assert_eq!(r8.focus.as_ref().unwrap().longest_bout_ms, 60 * M);
    assert_eq!(r8.focus.as_ref().unwrap().aligned_bouts, 2);

    // 09
    let pp9 = pl(
        60,
        vec![(0, 120)],
        vec![],
        vec![OutcomeInput {
            task_id: "x".to_string(),
            weight: 1.0,
            progress: Some(1.0),
        }],
    );
    let r9a = evaluate(&pp9, &[sl_def(0, 120)], &[], None, None, true).unwrap();
    approx(r9a.score.unwrap(), 100.0);
    approx(r9a.components["attainment"].high, 1.0);
    let r9b = evaluate(&pp9, &[sl_def(0, 180)], &[], None, None, true).unwrap();
    approx(r9b.score.unwrap(), 100.0);
    assert_eq!(r9b.raw.evidence_qualified_ms, 180 * M);

    // 10
    let o10 = outcomes_summary(&[
        OutcomeInput {
            task_id: "a".to_string(),
            weight: 3.0,
            progress: Some(1.0),
        },
        OutcomeInput {
            task_id: "b".to_string(),
            weight: 2.0,
            progress: Some(0.5),
        },
        OutcomeInput {
            task_id: "c".to_string(),
            weight: 1.0,
            progress: Some(0.0),
        },
    ])
    .unwrap();
    approx(o10.lower.unwrap(), 4.0 / 6.0);
    assert_eq!(o10.completed_tasks, 1);

    // 11
    let mut pp11 = p.clone();
    pp11.outcomes = vec![
        OutcomeInput {
            task_id: "a".to_string(),
            weight: 4.0,
            progress: Some(1.0),
        },
        OutcomeInput {
            task_id: "b".to_string(),
            weight: 1.0,
            progress: None,
        },
    ];
    let r11 = evaluate(&pp11, &standard, &[], None, None, true).unwrap();
    assert_eq!(r11.status, "range");
    approx(r11.outcomes.as_ref().unwrap().coverage.unwrap(), 0.8);
    approx(r11.outcomes.as_ref().unwrap().lower.unwrap(), 0.8);
    approx(r11.outcomes.as_ref().unwrap().upper.unwrap(), 1.0);
    assert!(r11.score.is_none());

    // 12
    let mut pp12 = p.clone();
    pp12.outcomes = vec![
        OutcomeInput {
            task_id: "a".to_string(),
            weight: 1.0,
            progress: Some(1.0),
        },
        OutcomeInput {
            task_id: "b".to_string(),
            weight: 4.0,
            progress: None,
        },
    ];
    assert_eq!(
        evaluate(&pp12, &standard, &[], None, None, true)
            .unwrap()
            .status,
        "insufficient_evidence"
    );

    // 13
    let mut pp13 = p.clone();
    pp13.outcomes = vec![];
    let r13 = evaluate(&pp13, &standard, &[], None, None, true).unwrap();
    assert_eq!(r13.status, "not_scored");
    assert_eq!(r13.reason.as_deref(), Some("no_planned_outcomes"));

    // 14
    let mut pp14 = pl(0, vec![], vec![], default_outcomes());
    pp14.weights = BTreeMap::from([("outcomes".to_string(), 100.0)]);
    let r14 = evaluate(&pp14, &[], &[], None, None, true).unwrap();
    approx(r14.score.unwrap(), 80.0);

    // 15
    let pp15 = pl(120, vec![], vec![], default_outcomes());
    let r15 = evaluate(&pp15, &standard, &[], None, None, true).unwrap();
    assert_eq!(r15.status, "not_scored");
    assert_eq!(r15.reason.as_deref(), Some("no_evaluation_scope"));

    // 16
    let pp16 = pl(200, vec![(0, 120)], vec![], default_outcomes());
    assert_eq!(
        evaluate(&pp16, &standard, &[], None, None, true)
            .unwrap()
            .reason
            .as_deref(),
        Some("missing_or_inconsistent_time_target")
    );

    // 17
    assert!(
        outcomes_summary(&[
            OutcomeInput {
                task_id: "x".to_string(),
                weight: 1.0,
                progress: Some(1.0)
            },
            OutcomeInput {
                task_id: "x".to_string(),
                weight: 1.0,
                progress: Some(1.0)
            },
        ])
        .is_err()
    );

    // 18
    let mut pp18 = p.clone();
    pp18.weights = BTreeMap::from([("outcomes".to_string(), 90.0)]);
    assert!(evaluate(&pp18, &standard, &[], None, None, true).is_err());

    // 19
    assert!(evaluate(&p, &[sl_def(0, 80), sl_def(70, 120)], &[], None, None, true).is_err());

    // 20
    let pp20 = pl(60, vec![(0, 60)], vec![], default_outcomes());
    let r20 = evaluate(
        &pp20,
        &[
            sl(
                0,
                20,
                "aligned",
                "study.lecture",
                Some("bio"),
                "passive_supported",
                "high",
                false,
            ),
            sl_def(20, 40),
            sl(
                40,
                60,
                "aligned",
                "study.lecture",
                Some("bio"),
                "idle_unverified",
                "high",
                false,
            ),
        ],
        &[],
        None,
        None,
        true,
    )
    .unwrap();
    let e20 = r20.elapsed.unwrap();
    assert_eq!(e20.aligned_passive_ms, 20 * M);
    assert_eq!(e20.aligned_interactive_ms, 20 * M);
    assert_eq!(e20.unknown_ms, 20 * M);
}

#[test]
fn checks_21_to_41_manual_bouts_lecture_dst_and_phase5_bridge() {
    let p = pl(120, vec![(0, 120)], vec![], default_outcomes());
    let standard = standard_rows();

    // 21
    let pp21 = pl(60, vec![(0, 60)], vec![], default_outcomes());
    let r21 = evaluate(
        &pp21,
        &[sl(
            0,
            60,
            "off_plan_candidate",
            "digital.browser",
            None,
            "interactive_evidence",
            "low",
            false,
        )],
        &[],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(r21.elapsed.as_ref().unwrap().off_plan_ms, 0);
    assert_eq!(r21.elapsed.as_ref().unwrap().unknown_ms, 60 * M);

    // 22
    let r22 = evaluate(
        &pp21,
        &[sl(
            0,
            60,
            "conflict",
            "mixed",
            None,
            "interactive_evidence",
            "unknown",
            false,
        )],
        &[],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(r22.elapsed.unwrap().unknown_reasons_ms["conflict"], 60 * M);

    // 23
    let ms23 = vec![
        ManualEntry {
            start: 60 * M,
            end: 120 * M,
            category: "study.reading".to_string(),
            project: Some("bio".to_string()),
            alignment: "aligned".to_string(),
            confirmed: true,
        },
        ManualEntry {
            start: 30 * M,
            end: 80 * M,
            category: "study.reading".to_string(),
            project: Some("bio".to_string()),
            alignment: "aligned".to_string(),
            confirmed: true,
        },
    ];
    let mut pp23 = p.clone();
    pp23.include_confirmed_self_report = true;
    let r23 = evaluate(&pp23, &[sl_def(0, 60)], &ms23, None, None, true).unwrap();
    let e23 = r23.elapsed.unwrap();
    assert_eq!(e23.aligned_ms, 120 * M);
    assert_eq!(e23.aligned_self_reported_ms, 60 * M);
    assert_eq!(e23.aligned_interactive_ms, 60 * M);

    // 24
    let r24 = evaluate(
        &p,
        &[sl_def(0, 60)],
        &[ManualEntry {
            start: 60 * M,
            end: 120 * M,
            category: "study.reading".to_string(),
            project: Some("bio".to_string()),
            alignment: "aligned".to_string(),
            confirmed: true,
        }],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(r24.elapsed.as_ref().unwrap().aligned_self_reported_ms, 0);
    assert_eq!(r24.elapsed.as_ref().unwrap().unknown_ms, 60 * M);

    // 25
    let r25 = evaluate(
        &pp23,
        &[sl(
            0,
            60,
            "off_plan_candidate",
            "entertainment.short_form",
            None,
            "interactive_evidence",
            "high",
            false,
        )],
        &[ManualEntry {
            start: 0,
            end: 120 * M,
            category: "study.reading".to_string(),
            project: Some("bio".to_string()),
            alignment: "aligned".to_string(),
            confirmed: true,
        }],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(r25.elapsed.as_ref().unwrap().off_plan_ms, 60 * M);
    assert_eq!(
        r25.elapsed.as_ref().unwrap().aligned_self_reported_ms,
        60 * M
    );
    let r25b = evaluate(
        &pp23,
        &[sl(
            0,
            120,
            "conflict",
            "mixed",
            None,
            "interactive_evidence",
            "unknown",
            false,
        )],
        &[ManualEntry {
            start: 0,
            end: 120 * M,
            category: "study.reading".to_string(),
            project: Some("bio".to_string()),
            alignment: "aligned".to_string(),
            confirmed: true,
        }],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(r25b.elapsed.unwrap().unknown_ms, 120 * M);

    // 26
    let r26 = evaluate(
        &pp23,
        &[],
        &[
            ManualEntry {
                start: 0,
                end: 120 * M,
                category: "study.reading".to_string(),
                project: Some("bio".to_string()),
                alignment: "aligned".to_string(),
                confirmed: true,
            },
            ManualEntry {
                start: 0,
                end: 120 * M,
                category: "development.coding".to_string(),
                project: Some("lifeos".to_string()),
                alignment: "unplanned".to_string(),
                confirmed: true,
            },
        ],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(
        r26.elapsed.unwrap().unknown_reasons_ms["manual_conflict"],
        120 * M
    );

    // 27
    let mut du = BTreeMap::new();
    du.insert("PC".to_string(), vec![(0, 45 * M)]);
    du.insert("Phone".to_string(), vec![(40 * M, 55 * M)]);
    let r27 = evaluate(&p, &standard, &[], Some(&du), None, true).unwrap();
    assert_eq!(r27.raw.device_usage_ms.as_ref().unwrap()["PC"], 45 * M);
    assert_eq!(r27.raw.device_usage_ms.as_ref().unwrap()["Phone"], 15 * M);
    assert_eq!(r27.raw.observed_device_union_ms, Some(55 * M));
    assert!(
        evaluate(&p, &standard, &[], None, None, true)
            .unwrap()
            .raw
            .observed_device_union_ms
            .is_none()
    );

    // 28
    let rows28 = vec![
        sl_def(0, 30),
        sl(
            30,
            45,
            "aligned",
            "study.research",
            Some("bio"),
            "interactive_evidence",
            "high",
            false,
        ),
        sl(
            45,
            50,
            "off_plan_candidate",
            "entertainment.short_form",
            None,
            "interactive_evidence",
            "high",
            false,
        ),
        sl(
            50,
            55,
            "unplanned",
            "development.coding",
            Some("lifeos"),
            "interactive_evidence",
            "high",
            false,
        ),
        sl_def(55, 120),
    ];
    let r28 = evaluate(&p, &rows28, &[], None, None, true).unwrap();
    let f28 = r28.focus.unwrap();
    assert_eq!(f28.aligned_bouts, 2);
    assert_eq!(f28.longest_bout_ms, 65 * M);
    assert_eq!(f28.off_plan_episodes, 1);
    assert_eq!(f28.observed_recovery_ms, vec![5 * M]);

    // 29
    let rows29 = vec![
        sl_def(0, 30),
        sl(
            30,
            35,
            "off_plan_candidate",
            "entertainment.short_form",
            None,
            "interactive_evidence",
            "high",
            false,
        ),
        sl_def(40, 120),
    ];
    let f29 = evaluate(&p, &rows29, &[], None, None, true)
        .unwrap()
        .focus
        .unwrap();
    assert_eq!(f29.censored_recoveries, 1);
    assert!(f29.observed_recovery_ms.is_empty());

    // 30
    let rows30 = vec![
        sl_def(0, 60),
        sl(
            60,
            120,
            "aligned",
            "study.lecture",
            Some("bio"),
            "interactive_evidence",
            "high",
            true,
        ),
    ];
    let f30 = evaluate(&p, &rows30, &[], None, None, true)
        .unwrap()
        .focus
        .unwrap();
    assert_eq!(f30.aligned_bouts, 2);
    assert_eq!(f30.longest_bout_ms, 60 * M);

    // 31
    let segs31 = vec![
        PlaybackSegment {
            wall_start: 0,
            wall_end: 20 * M,
            content_start: 0,
            content_end: 40 * M,
            rate: 2.0,
            state: "advance".to_string(),
            verified: true,
        },
        PlaybackSegment {
            wall_start: 20 * M,
            wall_end: 21 * M,
            content_start: 40 * M,
            content_end: 100 * M,
            rate: 1.0,
            state: "seek".to_string(),
            verified: true,
        },
        PlaybackSegment {
            wall_start: 21 * M,
            wall_end: 31 * M,
            content_start: 20 * M,
            content_end: 40 * M,
            rate: 2.0,
            state: "advance".to_string(),
            verified: true,
        },
        PlaybackSegment {
            wall_start: 31 * M,
            wall_end: 41 * M,
            content_start: 40 * M,
            content_end: 60 * M,
            rate: 2.0,
            state: "advance".to_string(),
            verified: true,
        },
    ];
    let lp31 = lecture_progress(60 * M, &segs31, Some("not_confirmed")).unwrap();
    assert_eq!(lp31.unique_content_ms, 60 * M);
    assert_eq!(lp31.verified_playback_wall_ms, 40 * M);
    approx(lp31.content_coverage, 1.0);
    assert_eq!(lp31.completion_status.as_deref(), Some("not_confirmed"));
    assert_eq!(lp31.ignored_segments, 1);

    // 32
    let segs32 = vec![
        PlaybackSegment {
            wall_start: 0,
            wall_end: M,
            content_start: 0,
            content_end: 30 * M,
            rate: 1.0,
            state: "advance".to_string(),
            verified: true,
        },
        PlaybackSegment {
            wall_start: M,
            wall_end: 2 * M,
            content_start: 0,
            content_end: M,
            rate: 1.0,
            state: "advance".to_string(),
            verified: false,
        },
        PlaybackSegment {
            wall_start: 2 * M,
            wall_end: 3 * M,
            content_start: M,
            content_end: 2 * M,
            rate: 1.0,
            state: "buffer".to_string(),
            verified: true,
        },
    ];
    let lp32 = lecture_progress(60 * M, &segs32, None).unwrap();
    assert_eq!(lp32.unique_content_ms, 0);
    assert_eq!(lp32.ignored_segments, 3);
    assert!(lp32.completion_status.is_none());

    // 33
    let (a, b) = day_bounds("2026-12-10", "Africa/Cairo").unwrap();
    assert_eq!(b - a, D);
    let (c1, d1) = day_bounds("2026-03-08", "America/New_York").unwrap();
    assert_eq!(d1 - c1, 23 * 60 * M);
    let (c2, d2) = day_bounds("2026-11-01", "America/New_York").unwrap();
    assert_eq!(d2 - c2, 25 * 60 * M);

    // 34
    let r34 = lifeos_core::analytics::raw_metrics(
        &[Slice {
            start: b - M,
            end: b + M,
            category: "study.lecture".to_string(),
            project: Some("bio".to_string()),
            engagement: "interactive_evidence".to_string(),
            alignment: "aligned".to_string(),
            confidence: "high".to_string(),
            hard_boundary: false,
        }],
        a,
        b,
        None,
    )
    .unwrap();
    assert_eq!(r34.evidence_qualified_ms, M);

    // 35 randomized 150 day partitions
    let mut seed: u64 = 67;
    let mut next_idx = || -> usize {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 32) as usize) % 5
    };
    let choices = [
        "aligned",
        "unplanned",
        "off_plan_candidate",
        "unknown",
        "conflict",
    ];
    for _ in 0..150 {
        let mut rows = Vec::new();
        let mut known = 0i64;
        let mut aligned = 0i64;
        for n in 0..12 {
            let s = choices[next_idx()];
            if matches!(s, "aligned" | "unplanned" | "off_plan_candidate") {
                known += 10;
            }
            if s == "aligned" {
                aligned += 10;
            }
            rows.push(sl(
                n * 10,
                (n + 1) * 10,
                s,
                if s == "conflict" {
                    "mixed"
                } else {
                    "study.lecture"
                },
                Some("bio"),
                "interactive_evidence",
                if s == "conflict" { "unknown" } else { "high" },
                false,
            ));
        }
        let r = evaluate(&p, &rows, &[], None, None, true).unwrap();
        let em = r.elapsed.unwrap();
        assert_eq!(em.aligned_ms, aligned * M);
        assert_eq!(em.scope_ms - em.unknown_ms, known * M);
        assert_eq!(
            em.aligned_ms + em.unplanned_ms + em.off_plan_ms + em.unknown_ms,
            120 * M
        );
        let (lo, hi) = r.score_range.unwrap();
        assert!(lo >= -1e-9 && lo <= hi + 1e-9 && hi <= 100.0 + 1e-8);
    }

    // 36 weekly aggregate
    let missing = vec![
        sl_def(0, 90),
        sl(
            90,
            100,
            "unplanned",
            "development.coding",
            Some("lifeos"),
            "interactive_evidence",
            "high",
            false,
        ),
    ];
    let w_a = evaluate(&p, &standard, &[], None, None, true).unwrap();
    let w_b = evaluate(&p, &missing, &[], None, None, true).unwrap();
    let mut p_rest = p.clone();
    p_rest.rest_day = true;
    let w_r = evaluate(&p_rest, &[], &[], None, None, true).unwrap();
    let wk = weekly(&[w_a, w_b, w_r]);
    assert_eq!(wk.status_counts["complete"], 1);
    assert_eq!(wk.status_counts["range"], 1);
    assert_eq!(wk.status_counts["rest_day"], 1);
    assert_eq!(wk.totals["scope_ms"], 240 * M);
    approx(wk.coverage.unwrap(), 220.0 / 240.0);
    assert!(!wk.daily_scores_averaged);

    // 37 consumes Phase 5 classifier output
    let cfg = RuleConfig::starter();
    let z = |dev: &str,
             kind: StreamKind,
             a: i64,
             b: i64,
             st: Option<&str>,
             subj: Option<&str>,
             cov: Coverage,
             payload: Map<String, serde_json::Value>| SourceSpan {
        device: dev.to_string(),
        kind,
        start: a * M,
        end: b * M,
        state: st.map(str::to_string),
        subject: subj.map(str::to_string),
        coverage: cov,
        payload,
        stream: "default".to_string(),
        generation: "default".to_string(),
    };
    let br = |a: i64, b: i64, u: &str, ctx: Option<&str>| {
        let s = sanitize_browser(u, false, ctx, &cfg);
        let mut m = Map::new();
        m.insert("domain".to_string(), json!(s.domain.unwrap()));
        if let Some(rk) = s.route_key {
            m.insert("route_key".to_string(), json!(rk));
        }
        m.insert("rule_version".to_string(), json!(s.rule_version.unwrap()));
        m.insert("browser_app".to_string(), json!("app:chrome"));
        m.insert("window_focused".to_string(), json!(true));
        m.insert("match_status".to_string(), json!("matched"));
        z(
            "PC",
            StreamKind::Browser,
            a,
            b,
            Some("focused_tab"),
            None,
            s.coverage,
            m,
        )
    };
    let mut lp = Map::new();
    lp.insert("surface_app".to_string(), json!("app:student-tracker"));
    lp.insert("authenticated_integration".to_string(), json!(true));
    lp.insert("course".to_string(), json!("biochemistry"));
    lp.insert("visible".to_string(), json!(true));
    lp.insert("progress_observed".to_string(), json!(true));
    let src = vec![
        z(
            "PC",
            StreamKind::Power,
            0,
            60,
            Some("awake"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::DesktopSession,
            0,
            50,
            Some("unlocked"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::DesktopSession,
            50,
            55,
            Some("locked"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::DesktopSession,
            55,
            60,
            Some("unlocked"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::Foreground,
            0,
            20,
            Some("focused"),
            Some("app:student-tracker"),
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::LecturePlayback,
            0,
            20,
            Some("playing"),
            Some("lecture:test"),
            Coverage::Observed,
            lp,
        ),
        z(
            "PC",
            StreamKind::Presence,
            0,
            20,
            Some("no_input"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::Foreground,
            20,
            45,
            Some("focused"),
            Some("app:chrome"),
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::Presence,
            20,
            45,
            Some("input_seen"),
            None,
            Coverage::Estimated,
            Map::new(),
        ),
        br(20, 30, "https://www.youtube.com/watch?v=BIO_TEST_01", None),
        br(30, 37, "https://github.com/demo/urt-practice-tool", None),
        br(37, 42, "https://youtube.com/shorts/a", None),
        br(
            42,
            45,
            "https://chatgpt.com/c/example",
            Some("chatgpt.study.biochemistry"),
        ),
        z(
            "PC",
            StreamKind::Foreground,
            45,
            50,
            Some("focused"),
            Some("app:pdf"),
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::Presence,
            45,
            50,
            Some("no_input"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::Foreground,
            55,
            60,
            Some("focused"),
            Some("app:vscode"),
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PC",
            StreamKind::Presence,
            55,
            60,
            Some("input_seen"),
            None,
            Coverage::Estimated,
            Map::new(),
        ),
        z(
            "PHONE",
            StreamKind::Power,
            33,
            38,
            Some("awake"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PHONE",
            StreamKind::DesktopSession,
            33,
            38,
            Some("unlocked"),
            None,
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PHONE",
            StreamKind::AndroidApp,
            33,
            38,
            Some("foreground"),
            Some("android:sample.game"),
            Coverage::Observed,
            Map::new(),
        ),
        z(
            "PHONE",
            StreamKind::Presence,
            33,
            38,
            Some("input_seen"),
            None,
            Coverage::Estimated,
            Map::new(),
        ),
    ];
    let cp = ContextPlan::focus(
        vec!["study".to_string()],
        vec!["biochemistry".to_string()],
        vec!["entertainment.short_form".to_string()],
    );
    let fused = fuse(&src, 0, 60 * M, Some(&cp), &[], 180_000, &cfg).unwrap();
    let canonical: Vec<Slice> = fused.iter().map(Slice::from_fused).collect();
    let r37 = evaluate(
        &pl(60, vec![(0, 60)], vec![], default_outcomes()),
        &canonical,
        &[],
        None,
        None,
        true,
    )
    .unwrap();
    let m37 = r37.elapsed.unwrap();
    assert_eq!(m37.aligned_ms, 33 * M);
    assert_eq!(m37.unplanned_ms, 8 * M);
    assert_eq!(m37.off_plan_ms, 4 * M);
    assert_eq!(m37.unknown_ms, 15 * M);
    assert_eq!(r37.status, "insufficient_evidence");
    approx(m37.coverage.unwrap(), 0.75);

    // 38
    let pp38 = pl(
        90,
        vec![(0, 90), (60, 120)],
        vec![(30, 50), (40, 60)],
        default_outcomes(),
    );
    let r38 = evaluate(&pp38, &[sl_def(0, 120)], &[], None, None, true).unwrap();
    assert_eq!(r38.elapsed.as_ref().unwrap().scope_ms, 90 * M);
    assert_eq!(r38.elapsed.as_ref().unwrap().aligned_ms, 90 * M);

    // 39
    let r39_base = evaluate(&p, &missing, &[], None, None, true).unwrap();
    let (lo39, hi39) = r39_base.score_range.unwrap();
    for actual in [
        sl_def(100, 120),
        sl(
            100,
            120,
            "unplanned",
            "development.coding",
            Some("lifeos"),
            "interactive_evidence",
            "high",
            false,
        ),
    ] {
        let mut rows = missing.clone();
        rows.push(actual);
        let q = evaluate(&p, &rows, &[], None, None, true)
            .unwrap()
            .score
            .unwrap();
        assert!(q >= lo39 - 1e-9 && q <= hi39 + 1e-9);
    }

    // 40
    let lp40 = lecture_progress(
        60 * M,
        &[
            PlaybackSegment {
                wall_start: 0,
                wall_end: 2 * M,
                content_start: -M,
                content_end: M,
                rate: 1.0,
                state: "advance".to_string(),
                verified: true,
            },
            PlaybackSegment {
                wall_start: 2 * M,
                wall_end: 4 * M,
                content_start: 59 * M,
                content_end: 61 * M,
                rate: 1.0,
                state: "advance".to_string(),
                verified: true,
            },
        ],
        None,
    )
    .unwrap();
    assert_eq!(lp40.unique_content_ms, 0);
    assert_eq!(lp40.verified_playback_wall_ms, 0);

    // 41
    let mut pp41 = p.clone();
    pp41.include_confirmed_self_report = true;
    let r41 = evaluate(
        &pp41,
        &[sl(
            0,
            120,
            "not_attributed",
            "private",
            None,
            "private",
            "unknown",
            false,
        )],
        &[ManualEntry {
            start: 0,
            end: 120 * M,
            category: "study.reading".to_string(),
            project: Some("bio".to_string()),
            alignment: "aligned".to_string(),
            confirmed: true,
        }],
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(r41.elapsed.unwrap().aligned_self_reported_ms, 120 * M);
    assert_eq!(r41.raw.evidence_qualified_ms, 0);
}
