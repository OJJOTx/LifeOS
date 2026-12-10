use std::collections::BTreeSet;

use lifeos_contracts::{ClockBasis, Coverage, Platform, StreamKind};
use lifeos_core::context::{
    ContextOverride, ContextPlan, Decision, FusedCell, Rule, RuleConfig, SourceSpan,
    classify_device, fuse, match_rule, sanitize_browser,
};
use lifeos_storage::Storage;
use rusqlite::params;
use serde_json::{Map, Value, json};
use uuid::Uuid;

const M: i64 = 60_000;
const PC: &str = "fixture-pc";
const PHONE: &str = "fixture-phone";

fn cfg() -> RuleConfig {
    RuleConfig::starter()
}

#[allow(clippy::too_many_arguments)]
fn row(
    kind: StreamKind,
    a: i64,
    b: i64,
    state: Option<&str>,
    subject: Option<&str>,
    coverage: Coverage,
    payload: Map<String, Value>,
    device: &str,
    stream: &str,
    generation: &str,
) -> SourceSpan {
    SourceSpan {
        device: device.to_string(),
        kind,
        start: a,
        end: b,
        state: state.map(str::to_string),
        subject: subject.map(str::to_string),
        coverage,
        payload,
        stream: stream.to_string(),
        generation: generation.to_string(),
    }
}

fn avail(a: i64, b: i64, device: &str) -> Vec<SourceSpan> {
    vec![
        row(
            StreamKind::Power,
            a,
            b,
            Some("awake"),
            None,
            Coverage::Observed,
            Map::new(),
            device,
            "default",
            "default",
        ),
        row(
            StreamKind::DesktopSession,
            a,
            b,
            Some("unlocked"),
            None,
            Coverage::Observed,
            Map::new(),
            device,
            "default",
            "default",
        ),
    ]
}

fn input_seen(a: i64, b: i64, device: &str) -> SourceSpan {
    row(
        StreamKind::Presence,
        a,
        b,
        Some("input_seen"),
        None,
        Coverage::Estimated,
        Map::new(),
        device,
        "default",
        "default",
    )
}

fn no_input(a: i64, b: i64, known: bool, device: &str) -> SourceSpan {
    let mut m = Map::new();
    m.insert("input_anchor_known".to_string(), json!(known));
    row(
        StreamKind::Presence,
        a,
        b,
        Some("no_input"),
        None,
        Coverage::Observed,
        m,
        device,
        "default",
        "default",
    )
}

fn fg_with(
    a: i64,
    b: i64,
    app: &str,
    device: &str,
    coverage: Coverage,
    generation: &str,
) -> SourceSpan {
    let kind = if device == PC {
        StreamKind::Foreground
    } else {
        StreamKind::AndroidApp
    };
    let state = if device == PC {
        "focused"
    } else {
        "foreground"
    };
    row(
        kind,
        a,
        b,
        Some(state),
        Some(app),
        coverage,
        Map::new(),
        device,
        "default",
        generation,
    )
}

fn fg(a: i64, b: i64, app: &str, device: &str) -> SourceSpan {
    fg_with(a, b, app, device, Coverage::Observed, "default")
}

#[allow(clippy::too_many_arguments)]
fn tab_full(
    a: i64,
    b: i64,
    url_str: &str,
    app: &str,
    private: bool,
    approved_context: Option<&str>,
    extra: Vec<(&str, Value)>,
    stream: &str,
    generation: &str,
) -> SourceSpan {
    let s = sanitize_browser(url_str, private, approved_context, &cfg());
    if matches!(
        s.coverage,
        Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable
    ) {
        return row(
            StreamKind::Browser,
            a,
            b,
            None,
            None,
            s.coverage,
            Map::new(),
            PC,
            app,
            generation,
        );
    }
    let mut m = Map::new();
    if let Some(d) = s.domain {
        m.insert("domain".to_string(), json!(d));
    }
    if let Some(rk) = s.route_key {
        m.insert("route_key".to_string(), json!(rk));
    }
    if let Some(rv) = s.rule_version {
        m.insert("rule_version".to_string(), json!(rv));
    }
    m.insert("browser_app".to_string(), json!(app));
    m.insert("window_focused".to_string(), json!(true));
    m.insert("match_status".to_string(), json!("matched"));
    for (k, v) in extra {
        m.insert(k.to_string(), v);
    }
    row(
        StreamKind::Browser,
        a,
        b,
        Some("focused_tab"),
        None,
        s.coverage,
        m,
        PC,
        stream,
        generation,
    )
}

fn tab(a: i64, b: i64, url_str: &str) -> SourceSpan {
    tab_full(
        a,
        b,
        url_str,
        "app:chrome",
        false,
        None,
        vec![],
        "app:chrome",
        "default",
    )
}

fn lecture(a: i64, b: i64, state: &str, surface: &str) -> SourceSpan {
    let mut m = Map::new();
    m.insert("surface_app".to_string(), json!(surface));
    m.insert("authenticated_integration".to_string(), json!(true));
    m.insert("course".to_string(), json!("biochemistry"));
    m.insert("visible".to_string(), json!(true));
    m.insert("progress_observed".to_string(), json!(true));
    row(
        StreamKind::LecturePlayback,
        a,
        b,
        Some(state),
        Some("lecture:bio1"),
        Coverage::Observed,
        m,
        PC,
        "default",
        "default",
    )
}

fn cd(rows: &[SourceSpan]) -> Decision {
    let refs: Vec<&SourceSpan> = rows.iter().collect();
    classify_device(&refs, PC, 180_000, &cfg())
}

fn one(
    url_str: &str,
    private: bool,
    approved_ctx: Option<&str>,
    extra: Vec<(&str, Value)>,
) -> Decision {
    let mut rows = avail(0, M, PC);
    rows.push(fg(0, M, "app:chrome", PC));
    rows.push(input_seen(0, M, PC));
    rows.push(tab_full(
        0,
        M,
        url_str,
        "app:chrome",
        private,
        approved_ctx,
        extra,
        "app:chrome",
        "default",
    ));
    cd(&rows)
}

fn classify(
    rows: &[SourceSpan],
    start: i64,
    end: i64,
    plan: Option<&ContextPlan>,
    overrides: &[ContextOverride],
) -> Vec<FusedCell> {
    let out = fuse(rows, start, end, plan, overrides, 180_000, &cfg()).unwrap();
    let total: i64 = out.iter().map(|c| c.end - c.start).sum();
    assert_eq!(total, end - start);
    for w in out.windows(2) {
        assert_eq!(w[0].end, w[1].start);
    }
    out
}

fn focus_plan() -> ContextPlan {
    ContextPlan::focus(
        vec!["study".to_string()],
        vec!["biochemistry".to_string()],
        vec!["entertainment.short_form".to_string()],
    )
}

#[test]
fn checks_01_to_15_browser_and_sanitizer() {
    // 01
    assert_eq!(
        one(
            "https://www.youtube.com/watch?v=BIO_TEST_01",
            false,
            None,
            vec![]
        )
        .category,
        "study.lecture"
    );
    // 02
    assert_eq!(
        one("https://youtube.com/watch?v=other", false, None, vec![]).category,
        "media.video"
    );
    // 03
    assert_eq!(
        one("https://www.youtube.com/shorts/abc", false, None, vec![]).category,
        "entertainment.short_form"
    );
    // 04
    assert_eq!(
        one(
            "https://github.com/demo/urt-practice-tool/issues?secret=foo",
            false,
            None,
            vec![]
        )
        .project
        .as_deref(),
        Some("urt-tool")
    );
    // 05
    assert_eq!(
        one("https://github.com/other/repo", false, None, vec![]).project,
        None
    );
    // 06
    assert_eq!(
        one(
            "https://chatgpt.com/c/opaque-conversation",
            false,
            None,
            vec![]
        )
        .category,
        "digital.ai_assistant"
    );
    // 07
    assert_eq!(
        one(
            "https://chatgpt.com/c/opaque",
            false,
            Some("chatgpt.project.lifeos"),
            vec![]
        )
        .project
        .as_deref(),
        Some("lifeos")
    );
    // 08
    assert_eq!(
        one("https://classroom.google.com/u/0/h", false, None, vec![]).category,
        "study.course_materials"
    );
    // 09
    let s = sanitize_browser(
        "https://secret-user:secret-pass@github.com/demo/urt-practice-tool/issues?token=secret-token#secret-fragment",
        false,
        None,
        &cfg(),
    );
    assert_eq!(s.coverage, Coverage::Observed);
    assert_eq!(s.domain.as_deref(), Some("github.com"));
    assert_eq!(s.route_key.as_deref(), Some("github.project.urt"));
    assert_eq!(s.rule_version, Some(1));
    assert!(!serde_json::to_string(&s).unwrap().contains("secret"));
    let file_s = sanitize_browser("file:///C:/Users/person/secret.pdf", false, None, &cfg());
    assert_eq!(file_s.coverage, Coverage::Unknown);
    assert_eq!(file_s.reason.as_deref(), Some("unsupported_scheme"));
    // 10
    assert_eq!(
        one(
            "https://youtube.com.evil.example/watch?v=BIO_TEST_01",
            false,
            None,
            vec![]
        )
        .category,
        "digital.browser"
    );
    assert_eq!(
        one(
            "https://youtube.com@evil.example/watch?v=BIO_TEST_01",
            false,
            None,
            vec![]
        )
        .category,
        "digital.browser"
    );
    // 11
    let p1 = sanitize_browser("https://secret.example/x", true, None, &cfg());
    assert_eq!(p1.coverage, Coverage::Redacted);
    assert_eq!(p1.reason.as_deref(), Some("privacy"));
    let p2 = sanitize_browser(
        "https://a.private.example/very-private",
        false,
        None,
        &cfg(),
    );
    assert_eq!(p2.coverage, Coverage::Redacted);
    let d_priv = one("https://secret.example/x", true, None, vec![]);
    assert_eq!(d_priv.category, "private");
    assert_eq!(d_priv.project, None);
    assert!(!format!("{d_priv:?}").contains("secret"));
    // 12
    let mut r12 = avail(0, M, PC);
    r12.extend([
        fg(0, M, "app:vscode", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://youtube.com/shorts/a"),
    ]);
    assert_eq!(cd(&r12).category, "development.coding");
    // 13
    assert_eq!(
        one(
            "https://youtube.com/watch?v=BIO_TEST_01",
            false,
            None,
            vec![("window_focused", json!(false))]
        )
        .category,
        "digital.browser"
    );
    // 14
    let mut r14 = avail(0, M, PC);
    r14.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab_full(
            0,
            M,
            "https://youtube.com/watch?v=BIO_TEST_01",
            "app:chrome",
            false,
            None,
            vec![],
            "profile-a",
            "default",
        ),
        tab_full(
            0,
            M,
            "https://youtube.com/shorts/a",
            "app:chrome",
            false,
            None,
            vec![],
            "profile-b",
            "default",
        ),
    ]);
    let d14 = cd(&r14);
    assert_eq!(d14.category, "digital.browser");
    assert!(
        d14.reasons
            .contains(&"browser_context_ambiguous".to_string())
    );
    // 15
    assert_eq!(
        one(
            "https://youtube.com/watch?v=BIO_TEST_01",
            false,
            None,
            vec![("rule_version", json!(0))]
        )
        .category,
        "media.video"
    );
}

#[test]
fn checks_16_to_30_media_lecture_overrides_and_rules() {
    // 16
    let mut r16 = avail(0, 5 * M, PC);
    r16.extend([
        fg(0, 5 * M, "app:chrome", PC),
        no_input(0, 5 * M, true, PC),
        tab_full(
            0,
            5 * M,
            "https://youtube.com/watch?v=BIO_TEST_01",
            "app:chrome",
            false,
            None,
            vec![("audible", json!(true))],
            "app:chrome",
            "default",
        ),
    ]);
    assert_eq!(cd(&r16).engagement, "idle_unverified");

    // 17
    let mut r17 = avail(0, 5 * M, PC);
    r17.extend([
        fg(0, 5 * M, "app:chrome", PC),
        no_input(0, 5 * M, true, PC),
        tab_full(
            0,
            5 * M,
            "https://youtube.com/watch?v=BIO_TEST_01",
            "app:chrome",
            false,
            None,
            vec![
                ("media_playing", json!(true)),
                ("progress_observed", json!(true)),
                ("page_visible", json!(true)),
            ],
            "app:chrome",
            "default",
        ),
    ]);
    let d17 = cd(&r17);
    assert_eq!(
        (d17.category.as_str(), d17.engagement.as_str()),
        ("study.lecture", "passive_supported")
    );

    // 18
    let mut r18 = avail(0, 5 * M, PC);
    r18.extend([
        fg(0, 5 * M, "app:student-tracker", PC),
        no_input(0, 5 * M, true, PC),
        lecture(0, 5 * M, "playing", "app:student-tracker"),
    ]);
    let d18 = cd(&r18);
    assert_eq!(
        (d18.category.as_str(), d18.engagement.as_str()),
        ("study.lecture", "passive_supported")
    );

    // 19
    let mut r19 = avail(0, 5 * M, PC);
    r19.extend([
        fg(0, 5 * M, "app:student-tracker", PC),
        no_input(0, 5 * M, true, PC),
        lecture(0, 5 * M, "paused", "app:student-tracker"),
    ]);
    assert_eq!(cd(&r19).engagement, "idle_unverified");

    // 20
    let mut r20 = avail(0, 5 * M, PC);
    r20.extend([
        fg(0, 5 * M, "app:student-tracker", PC),
        no_input(0, 5 * M, true, PC),
        lecture(0, 5 * M, "buffering", "app:student-tracker"),
    ]);
    assert_eq!(cd(&r20).engagement, "idle_unverified");

    // 21
    let r21 = vec![
        row(
            StreamKind::Power,
            0,
            5 * M,
            Some("awake"),
            None,
            Coverage::Observed,
            Map::new(),
            PC,
            "default",
            "default",
        ),
        row(
            StreamKind::DesktopSession,
            0,
            5 * M,
            Some("locked"),
            None,
            Coverage::Observed,
            Map::new(),
            PC,
            "default",
            "default",
        ),
        fg(0, 5 * M, "app:student-tracker", PC),
        lecture(0, 5 * M, "playing", "app:student-tracker"),
    ];
    assert_eq!(cd(&r21).category, "unavailable");

    // 22
    let r22 = vec![
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://classroom.google.com"),
    ];
    assert_eq!(cd(&r22).engagement, "unknown");

    // 23
    let mut r23a = avail(0, M, PC);
    r23a.extend([
        fg(0, M, "app:vscode", PC),
        input_seen(0, M, PC),
        lecture(0, M, "playing", "app:student-tracker"),
    ]);
    assert_eq!(cd(&r23a).category, "development.coding");
    let mut r23b = avail(0, M, PC);
    r23b.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://github.com/demo/lifeos"),
        lecture(0, M, "playing", "app:chrome"),
    ]);
    assert_eq!(cd(&r23b).category, "development.resources");

    // 24
    let mut r24 = avail(0, 5 * M, PC);
    r24.extend([
        fg(0, 5 * M, "app:chrome", PC),
        no_input(0, 5 * M, true, PC),
        tab_full(
            0,
            5 * M,
            "https://youtube.com/watch?v=other",
            "app:chrome",
            false,
            None,
            vec![("resource_key", json!("lecture:bio1"))],
            "app:chrome",
            "default",
        ),
        lecture(0, 5 * M, "playing", "app:chrome"),
    ]);
    let d24 = cd(&r24);
    assert_eq!(
        (d24.category.as_str(), d24.engagement.as_str()),
        ("study.lecture", "passive_supported")
    );

    // 25
    let mut r25 = avail(0, 5 * M, PC);
    r25.extend([fg(0, 5 * M, "app:pdf", PC), no_input(0, 5 * M, true, PC)]);
    let d25 = cd(&r25);
    assert_eq!(
        (d25.category.as_str(), d25.engagement.as_str()),
        ("digital.document", "idle_unverified")
    );
    let ov25 = vec![ContextOverride {
        start: 0,
        end: 5 * M,
        device: Some(PC.to_string()),
        category: "study.reading".to_string(),
        project: Some("biochemistry".to_string()),
        revision: 1,
    }];
    let out25 = classify(&r25, 0, 5 * M, None, &ov25);
    assert_eq!(out25[0].per_device[PC].category, "study.reading");
    assert_eq!(out25[0].person.category, "unknown");

    // 26
    let mut r26 = avail(0, M, PC);
    r26.extend([fg(0, M, "app:vscode", PC), no_input(0, M, false, PC)]);
    assert_eq!(cd(&r26).engagement, "unknown");

    // 27
    let mut c27 = cfg();
    c27.rules.push(Rule {
        id: "conflict".to_string(),
        priority: 100,
        app: None,
        domain: Some("github.com".to_string()),
        subdomains: false,
        route: Some("github.project.urt".to_string()),
        category: "study.reading".to_string(),
        project: None,
        confidence: "high".to_string(),
    });
    let m27 = match_rule(
        None,
        Some("github.com"),
        Some("github.project.urt"),
        Some(1),
        &c27,
    );
    assert_eq!(m27.0, "unknown");
    assert_eq!(m27.3, vec!["conflicting_rules"]);

    // 28
    let plan = focus_plan();
    let mut r28 = avail(0, M, PC);
    r28.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://youtube.com/shorts/a"),
    ]);
    assert_eq!(
        classify(&r28, 0, M, Some(&plan), &[])[0].person.alignment,
        "off_plan_candidate"
    );
    assert_eq!(
        classify(&r28, 0, M, None, &[])[0].person.alignment,
        "not_evaluated"
    );
    let brk = ContextPlan {
        mode: "break".to_string(),
        ..Default::default()
    };
    assert_eq!(
        classify(&r28, 0, M, Some(&brk), &[])[0].person.alignment,
        "break"
    );

    // 29
    let mut r29 = avail(0, M, PC);
    r29.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab(0, 20_000, "https://youtube.com/shorts/a"),
        tab(20_000, M, "https://classroom.google.com"),
    ]);
    let x29 = classify(&r29, 0, M, Some(&plan), &[]);
    assert_eq!(
        x29.iter()
            .map(|c| c.person.alignment.as_str())
            .collect::<Vec<_>>(),
        vec!["unplanned", "aligned"]
    );

    // 30
    let mut r30 = avail(0, M, PC);
    r30.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://chatgpt.com/c/x"),
    ]);
    assert_eq!(
        classify(&r30, 0, M, Some(&plan), &[])[0].person.alignment,
        "unknown"
    );
}

#[test]
fn checks_31_to_42_fusion_sqlite_and_randomized() {
    let plan = focus_plan();

    // 31
    let mut r31 = avail(0, M, PC);
    r31.extend(avail(0, M, PHONE));
    r31.extend([
        fg(0, M, "app:vscode", PC),
        input_seen(0, M, PC),
        fg(0, M, "android:sample.game", PHONE),
        input_seen(0, M, PHONE),
    ]);
    let x31 = classify(&r31, 0, M, Some(&plan), &[]);
    assert_eq!(
        (
            x31[0].person.category.as_str(),
            x31[0].person.alignment.as_str()
        ),
        ("mixed", "conflict")
    );
    assert_eq!(
        x31[0]
            .person
            .devices
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([PC.to_string(), PHONE.to_string()])
    );

    // 32
    let mut r32 = avail(0, 5 * M, PC);
    r32.extend(avail(0, 5 * M, PHONE));
    r32.extend([
        fg(0, 5 * M, "app:student-tracker", PC),
        no_input(0, 5 * M, true, PC),
        lecture(0, 5 * M, "playing", "app:student-tracker"),
        fg(0, 5 * M, "android:sample.notes", PHONE),
        input_seen(0, 5 * M, PHONE),
    ]);
    let d32 = &classify(&r32, 0, 5 * M, None, &[])[0].person;
    assert_eq!(d32.category, "digital.document");
    assert!(d32.reasons.contains(&"parallel_activity".to_string()));

    // 33
    let mut r33 = avail(0, M, PC);
    r33.extend(avail(0, M, PHONE));
    r33.extend([
        fg(0, M, "app:pdf", PC),
        input_seen(0, M, PC),
        fg(0, M, "android:sample.notes", PHONE),
        input_seen(0, M, PHONE),
    ]);
    let d33 = &classify(&r33, 0, M, None, &[])[0].person;
    assert_eq!(d33.category, "digital.document");
    assert!(d33.reasons.contains(&"parallel_activity".to_string()));
    assert_eq!(d33.devices.len(), 2);

    // 34
    let mut r34 = avail(0, M, PC);
    r34.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab_full(
            0,
            M,
            "https://secret.example/x",
            "app:chrome",
            true,
            None,
            vec![],
            "app:chrome",
            "default",
        ),
    ]);
    let ov34 = vec![
        ContextOverride {
            start: 0,
            end: M,
            device: Some(PC.to_string()),
            category: "study.lecture".to_string(),
            project: None,
            revision: 1,
        },
        ContextOverride {
            start: 0,
            end: M,
            device: None,
            category: "study.lecture".to_string(),
            project: None,
            revision: 1,
        },
    ];
    let x34 = classify(&r34, 0, M, None, &ov34);
    assert_eq!(x34[0].per_device[PC].category, "private");
    assert_eq!(x34[0].person.category, "private");

    // 35
    let mut r35 = avail(0, M, PC);
    r35.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab_full(
            0,
            15_000,
            "https://youtube.com/shorts/a",
            "app:chrome",
            false,
            None,
            vec![],
            "app:chrome",
            "A",
        ),
        tab_full(
            15_000,
            30_000,
            "https://youtube.com/shorts/a",
            "app:chrome",
            false,
            None,
            vec![],
            "app:chrome",
            "B",
        ),
        tab_full(
            30_000,
            M,
            "https://classroom.google.com",
            "app:chrome",
            false,
            None,
            vec![],
            "app:chrome",
            "B",
        ),
    ]);
    let x35 = classify(&r35, 0, M, Some(&plan), &[]);
    assert_eq!(
        x35.iter()
            .map(|c| c.person.alignment.as_str())
            .collect::<Vec<_>>(),
        vec!["unplanned", "unplanned", "aligned"]
    );

    // 36
    let mut r36 = avail(0, 5 * M, PC);
    r36.extend([fg(0, 5 * M, "app:pdf", PC), no_input(0, 5 * M, true, PC)]);
    let x36 = classify(&r36, 4 * M, 5 * M, None, &[]);
    assert_eq!(x36[0].per_device[PC].engagement, "idle_unverified");

    // 37
    let mut r37 = avail(0, M, PC);
    r37.extend([
        fg_with(0, M, "app:chrome", PC, Coverage::Estimated, "default"),
        input_seen(0, M, PC),
        tab(0, M, "https://youtube.com/watch?v=BIO_TEST_01"),
    ]);
    assert_eq!(cd(&r37).confidence, "medium");

    // 38
    let mut r38 = avail(0, M, PC);
    r38.extend([
        fg(0, M, "app:chrome", PC),
        fg_with(0, M, "app:vscode", PC, Coverage::Observed, "B"),
        input_seen(0, M, PC),
        tab(0, M, "https://classroom.google.com"),
    ]);
    assert_eq!(cd(&r38).engagement, "unknown");

    // 39
    let mut r39 = avail(0, 5 * M, PC);
    r39.extend([
        fg(0, 5 * M, "app:chrome", PC),
        no_input(0, 5 * M, true, PC),
        tab_full(
            0,
            5 * M,
            "https://youtube.com/watch?v=unknown",
            "app:chrome",
            false,
            None,
            vec![
                ("media_playing", json!(true)),
                ("progress_observed", json!(true)),
                ("page_visible", json!(true)),
            ],
            "app:chrome",
            "default",
        ),
    ]);
    let p39 = &classify(&r39, 0, 5 * M, Some(&plan), &[])[0].person;
    assert_eq!(
        (
            p39.category.as_str(),
            p39.engagement.as_str(),
            p39.alignment.as_str()
        ),
        ("media.video", "passive_supported", "unknown")
    );

    // 40
    let mut r40 = avail(0, M, PC);
    r40.extend([
        fg(0, M, "app:edge", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://classroom.google.com"),
    ]);
    assert_eq!(cd(&r40).category, "digital.browser");

    // 41 SQLite schema read compatibility via Storage::load_intervals_for_fusion
    let mut storage = Storage::open_in_memory().unwrap();
    let did = Uuid::new_v4();
    let anchor: i64 = 1_700_000_000_000;
    storage
        .ensure_device(did, Platform::Windows, "fixture", anchor)
        .unwrap();
    let mut base = avail(0, M, PC);
    base.extend([
        fg(0, M, "app:chrome", PC),
        input_seen(0, M, PC),
        tab(0, M, "https://www.youtube.com/watch?v=BIO_TEST_01"),
    ]);
    for (n, x) in base.iter().enumerate() {
        let sid = storage
            .ensure_stream(did, &format!("stream-{n}"), x.kind)
            .unwrap();
        let gid = Uuid::new_v4();
        storage
            .open_generation_with_id(gid, sid, "boot", "session", ClockBasis::Monotonic, anchor)
            .unwrap();
        let reason = if x.coverage == Coverage::Estimated {
            Some("sample_window")
        } else {
            None
        };
        storage
            .connection()
            .execute(
                "INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,coverage,state_key,subject_key,payload_version,payload_json,reason)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    sid,
                    gid.to_string(),
                    x.start,
                    x.end,
                    anchor + x.start,
                    anchor + x.end,
                    x.coverage.as_str(),
                    x.state,
                    x.subject,
                    if x.kind == StreamKind::Browser { 2 } else { 1 },
                    serde_json::to_string(&x.payload).unwrap(),
                    reason
                ],
            )
            .unwrap();
    }
    let loaded = storage
        .load_intervals_for_fusion(anchor, anchor + M)
        .unwrap();
    let spans: Vec<SourceSpan> = loaded.iter().map(SourceSpan::from_fusion_row).collect();
    let fused = classify(&spans, anchor, anchor + M, Some(&plan), &[]);
    assert_eq!(
        (
            fused[0].person.category.as_str(),
            fused[0].person.alignment.as_str()
        ),
        ("study.lecture", "aligned")
    );

    // 42 randomized 100 traces conserve person-level elapsed-time union (deterministic LCG)
    let mut seed: u64 = 41;
    let mut next_bool = || -> bool {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 32) & 1 == 1
    };
    let horizon = 120_000;
    for _ in 0..100 {
        let mut trace = Vec::new();
        let mut expected = BTreeSet::new();
        for (dev, app) in [(PC, "app:vscode"), (PHONE, "android:sample.game")] {
            trace.extend(avail(0, horizon, dev));
            for i in 0..12 {
                if next_bool() {
                    trace.push(fg(i * 10_000, (i + 1) * 10_000, app, dev));
                    trace.push(input_seen(i * 10_000, (i + 1) * 10_000, dev));
                    expected.insert(i);
                }
            }
        }
        let x = classify(&trace, 0, horizon, None, &[]);
        let qualified_ms: i64 = x
            .iter()
            .filter(|c| {
                matches!(
                    c.person.engagement.as_str(),
                    "interactive_evidence" | "recent_input" | "passive_supported"
                )
            })
            .map(|c| c.end - c.start)
            .sum();
        assert_eq!(qualified_ms, expected.len() as i64 * 10_000);
    }
}
