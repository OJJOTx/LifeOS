use std::path::PathBuf;

use lifeos_contracts::{
    DailySnapshot, SnapshotFocus, SnapshotHealth, SnapshotOutcomes, SnapshotPrivacy, SnapshotScore,
    SnapshotStudy, SnapshotTask, WallpaperTheme,
};
use lifeos_desktop::model::{
    ApplyOutcome, LayoutKind, MockWallpaperAdapter, Monitor, ProjectedView, RefreshGate,
    RestoreOutcome, SnapshotController, WallpaperAdapter, WallpaperOwnership, dur, project,
};
use lifeos_desktop::render::{atomic_png, render};
use uuid::Uuid;

const NOW: i64 = 1_796_889_600_000;
const EPOCH_DEMO: Uuid = Uuid::from_u128(1);
const EPOCH_OTHER: Uuid = Uuid::from_u128(2);

fn demo_snapshot() -> DailySnapshot {
    DailySnapshot {
        schema_version: 1,
        engine_epoch: EPOCH_DEMO,
        snapshot_seq: 9,
        local_date: "2026-12-10".to_string(),
        zone: "Africa/Cairo".to_string(),
        as_of_ms: NOW,
        plan_status: "in_progress".to_string(),
        plan_revision: 3,
        rule_version: 1,
        study: SnapshotStudy {
            aligned_ms: Some(6_120_000),
            target_ms: Some(10_800_000),
            coverage: Some(0.92),
            observed_total_ms: None,
        },
        outcomes: SnapshotOutcomes {
            completed: Some(2),
            planned: Some(5),
        },
        focus: SnapshotFocus {
            state: "active".to_string(),
            phone_actual: "applied".to_string(),
            phone_confirmed_fresh: false,
        },
        health: SnapshotHealth {
            desktop: "available".to_string(),
            browser: "available".to_string(),
            student_tracker: "available".to_string(),
            android: "unavailable".to_string(),
        },
        wallpaper_tasks: vec![
            SnapshotTask {
                task_id: "t1".to_string(),
                status: "in_progress".to_string(),
                public_alias: Some("Lecture 04".to_string()),
                alias_approved: true,
            },
            SnapshotTask {
                task_id: "t2".to_string(),
                status: "todo".to_string(),
                public_alias: Some("Practice questions".to_string()),
                alias_approved: true,
            },
            SnapshotTask {
                task_id: "t3".to_string(),
                status: "todo".to_string(),
                public_alias: Some("Review notes".to_string()),
                alias_approved: true,
            },
        ],
        score: SnapshotScore {
            status: "in_progress".to_string(),
            value: None,
            lower: None,
            upper: None,
        },
        privacy: SnapshotPrivacy {
            projection: "wallpaper-redacted".to_string(),
            paused: false,
        },
    }
}

#[test]
fn checks_01_to_22_project_checks() {
    // 01
    let s = demo_snapshot();
    let v = project(&s, false, false).unwrap();
    assert_eq!(v.tasks[0].label, "Planned task 1");
    assert_eq!(v.score.as_ref().unwrap().state, "hidden");

    // 02
    assert_eq!(
        project(&s, true, false).unwrap().tasks[0].label,
        "Lecture 04"
    );

    // 03
    let mut s3 = demo_snapshot();
    s3.wallpaper_tasks[0].alias_approved = false;
    assert_eq!(
        project(&s3, true, false).unwrap().tasks[0].label,
        "Planned task 1"
    );

    // 04
    for bad in [
        "https://example.com/path",
        r"C:\secret",
        "person@example.org",
        "name\u{202e}",
        &"x".repeat(65),
    ] {
        let mut s4 = demo_snapshot();
        s4.wallpaper_tasks[0].public_alias = Some(bad.to_string());
        assert_eq!(
            project(&s4, true, false).unwrap().tasks[0].label,
            "Planned task 1"
        );
    }

    // 05 (allowlist projection never leaks unknown fields; struct only carries allowlisted fields)
    let v5 = project(&s, true, false).unwrap();
    assert!(!format!("{v5:?}").to_lowercase().contains("private"));

    // 06
    let mut s6 = demo_snapshot();
    s6.privacy.paused = true;
    assert_eq!(
        project(&s6, true, true).unwrap(),
        ProjectedView::privacy("Tracking paused")
    );

    // 07
    let mut s7 = demo_snapshot();
    s7.privacy.projection = "dashboard".to_string();
    assert!(project(&s7, false, false).is_err());

    // 08
    assert_eq!(
        project(&s, false, false).unwrap().phone.as_deref(),
        Some("unavailable")
    );

    // 09
    let mut s9 = demo_snapshot();
    s9.health.android = "available".to_string();
    s9.focus.phone_confirmed_fresh = true;
    assert_eq!(
        project(&s9, false, false).unwrap().phone.as_deref(),
        Some("applied")
    );

    // 10
    let mut s10 = demo_snapshot();
    s10.health.android = "available".to_string();
    assert_eq!(
        project(&s10, false, false).unwrap().phone.as_deref(),
        Some("unavailable")
    );

    // 11
    let mut s11 = demo_snapshot();
    s11.score = SnapshotScore {
        status: "complete".to_string(),
        value: Some(99.0),
        lower: None,
        upper: None,
    };
    assert!(
        project(&s11, false, true)
            .unwrap()
            .score
            .unwrap()
            .text
            .is_none()
    );

    // 12
    let mut s12 = demo_snapshot();
    s12.score = SnapshotScore {
        status: "complete".to_string(),
        value: Some(80.0),
        lower: None,
        upper: None,
    };
    s12.plan_status = "complete".to_string();
    s12.focus.state = "ended".to_string();
    assert_eq!(
        project(&s12, false, true)
            .unwrap()
            .score
            .unwrap()
            .text
            .as_deref(),
        Some("80")
    );

    // 13
    let mut s13 = demo_snapshot();
    s13.score = SnapshotScore {
        status: "range".to_string(),
        value: None,
        lower: Some(76.2),
        upper: Some(83.0),
    };
    s13.plan_status = "range".to_string();
    s13.focus.state = "ended".to_string();
    assert_eq!(
        project(&s13, false, true)
            .unwrap()
            .score
            .unwrap()
            .text
            .as_deref(),
        Some("76.2\u{2013}83")
    );

    // 14
    let mut s14 = demo_snapshot();
    s14.score = SnapshotScore {
        status: "range".to_string(),
        value: None,
        lower: Some(90.0),
        upper: Some(80.0),
    };
    s14.plan_status = "range".to_string();
    assert!(project(&s14, false, true).is_err());

    // 15
    let mut s15 = demo_snapshot();
    s15.score = SnapshotScore {
        status: "insufficient_evidence".to_string(),
        value: Some(96.0),
        lower: None,
        upper: None,
    };
    assert!(
        project(&s15, false, true)
            .unwrap()
            .score
            .unwrap()
            .text
            .is_none()
    );

    // 16
    let mut s16 = demo_snapshot();
    s16.plan_status = "no_plan".to_string();
    s16.focus.state = "idle".to_string();
    let v16 = project(&s16, false, false).unwrap();
    assert_eq!(v16.mode, "no_plan");
    assert!(v16.aligned_ms.is_none());
    assert!(v16.target_ms.is_none());

    // 17
    let mut s17 = demo_snapshot();
    s17.plan_status = "rest_day".to_string();
    s17.focus.state = "idle".to_string();
    let v17 = project(&s17, false, false).unwrap();
    assert_eq!(v17.mode, "rest");
    assert!(v17.target_ms.is_none());

    // 18
    let mut s18 = demo_snapshot();
    s18.study = SnapshotStudy {
        aligned_ms: None,
        target_ms: None,
        coverage: None,
        observed_total_ms: None,
    };
    assert!(project(&s18, false, false).unwrap().aligned_ms.is_none());
    assert_eq!(dur(None), "—");

    // 19
    let mut s19 = demo_snapshot();
    s19.outcomes.completed = Some(10);
    assert!(project(&s19, false, false).is_err());

    // 20
    for bad in [-1.0, f64::NAN] {
        let mut s20 = demo_snapshot();
        s20.study.coverage = Some(bad);
        assert!(project(&s20, false, false).is_err());
    }

    // 21
    let mut s21 = demo_snapshot();
    let orig = s21.wallpaper_tasks.clone();
    for _ in 0..3 {
        s21.wallpaper_tasks.extend(orig.clone());
    }
    assert_eq!(project(&s21, false, false).unwrap().tasks.len(), 3);

    // 22
    let mut s22 = demo_snapshot();
    s22.health.android = "unknown".to_string();
    assert_eq!(
        project(&s22, false, false).unwrap().health.unwrap().android,
        "unknown"
    );
}

#[test]
fn checks_23_to_42_state_and_refresh() {
    let mut c = SnapshotController::new(true, true);
    c.connect(EPOCH_DEMO);
    let s = demo_snapshot();

    // 23
    assert_eq!(c.current(1).mode, "offline");
    // 24
    c.apply(&s, 1000, NOW).unwrap();
    assert_eq!(c.current(1000).mode, "focus");
    // 25
    assert_eq!(c.current(181_000).mode, "offline");

    // 26
    let mut c26 = SnapshotController::new(true, true);
    c26.connect(EPOCH_DEMO);
    let mut s26 = demo_snapshot();
    s26.as_of_ms = NOW - 170_000;
    c26.apply(&s26, 1000, NOW).unwrap();
    assert_eq!(c26.current(11_000).mode, "offline");

    // 27
    let mut s27 = demo_snapshot();
    s27.as_of_ms = NOW + 10_000;
    assert!(c.apply(&s27, 1000, NOW).is_err());

    // 28
    let mut s28 = demo_snapshot();
    s28.engine_epoch = EPOCH_OTHER;
    assert!(c.apply(&s28, 1000, NOW).is_err());

    // 29
    let mut s29 = demo_snapshot();
    s29.snapshot_seq -= 1;
    assert!(c.apply(&s29, 1000, NOW).is_err());

    // 30
    c.connect(EPOCH_OTHER);
    let mut s30 = demo_snapshot();
    s30.engine_epoch = EPOCH_OTHER;
    s30.snapshot_seq = 0;
    c.apply(&s30, 1000, NOW).unwrap();
    assert_eq!(c.current(1000).mode, "focus");

    // 31
    c.disconnect();
    assert_eq!(c.current(1000).mode, "offline");

    // 32
    let mut c32 = SnapshotController::new(true, true);
    c32.connect(EPOCH_DEMO);
    c32.apply(&s, 1000, NOW).unwrap();
    c32.set_locked(true);
    assert_eq!(c32.current(1000).mode, "privacy");
    c32.set_locked(false);
    assert_eq!(c32.current(1000).mode, "offline");

    // 33
    c32.apply(&s, 1000, NOW).unwrap();
    c32.set_privacy(true);
    assert_eq!(c32.current(1000).mode, "privacy");
    c32.set_privacy(false);
    assert_eq!(c32.current(1000).mode, "offline");

    // 34
    c32.apply(&s, 1000, NOW).unwrap();
    let mut s34 = demo_snapshot();
    s34.snapshot_seq += 1;
    s34.privacy.projection = "full".to_string();
    assert!(c32.apply(&s34, 1000, NOW).is_err());
    assert_eq!(c32.current(1000).mode, "offline");

    // 35
    c32.apply(&s, 1000, NOW).unwrap();
    assert_eq!(c32.current(900).mode, "offline");

    // 36-42 RefreshGate
    let mut g = RefreshGate::new(60_000);
    let mut v = project(&s, false, false).unwrap();
    let (ok, h) = g.decision(&v, "A", 1000, false);
    assert!(ok);
    g.committed(&v, h, 1000);
    // 36
    assert!(!g.decision(&v, "A", 90_000, false).0);
    // 37
    v.completed = Some(3);
    assert!(!g.decision(&v, "A", 1100, false).0);
    assert!(g.decision(&v, "A", 61_000, false).0);
    // 38
    g.suppressed = true;
    assert!(
        g.decision(&ProjectedView::privacy("paused"), "A", 1100, false)
            .0
    );
    // 39
    assert!(
        g.decision(&ProjectedView::offline("wait"), "A", 1001, false)
            .0
    );
    // 40
    assert!(!g.decision(&v, "A", 70_000, false).0);
    // 41
    assert!(g.decision(&v, "B", 1100, true).0);
    // 42
    let g42 = RefreshGate::new(60_000);
    assert_eq!(
        g42.decision(&v, "A", 1000, false),
        g42.decision(&v, "A", 1000, false)
    );
}

#[test]
fn checks_43_to_66_layout_render_ownership_and_extra() {
    // 43
    for (w, h) in [(1366, 768), (1920, 1080), (2560, 1440), (3840, 2160)] {
        let m = Monitor {
            width: w,
            height: h,
            work: (0, 0, w, h - 40),
            icon_fraction: 0.25,
            icon_side: "left".to_string(),
        };
        let g = m.layout().unwrap();
        assert_eq!(g.kind, LayoutKind::Wide);
        assert!(g.rect.0 >= w as f64 * 0.25);
    }
    // 44
    let m44 = Monitor {
        width: 1080,
        height: 1920,
        work: (0, 0, 1080, 1880),
        icon_fraction: 0.25,
        icon_side: "left".to_string(),
    };
    assert_eq!(m44.layout().unwrap().kind, LayoutKind::Compact);
    // 45
    let m45 = Monitor {
        width: 1920,
        height: 1080,
        work: (80, 0, 1920, 1080),
        icon_fraction: 0.25,
        icon_side: "left".to_string(),
    };
    assert!(m45.layout().unwrap().rect.0 >= 80.0 + (1920.0 - 80.0) * 0.25);
    // 46
    let m46 = Monitor {
        width: 1920,
        height: 1080,
        work: (0, 0, 1920, 1040),
        icon_fraction: 0.25,
        icon_side: "right".to_string(),
    };
    assert!(m46.layout().unwrap().rect.2 <= 1440.0);

    // 47 random bounds
    let mut seed: u64 = 9;
    let mut next_u64 = || -> u64 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed
    };
    let sides = ["left", "right", "none"];
    for _ in 0..150 {
        let w = 640 + (next_u64() % (3840 - 640 + 1)) as i32;
        let h = 480 + (next_u64() % (2160 - 480 + 1)) as i32;
        let frac = ((next_u64() % 1000) as f64 / 1000.0) * 0.35;
        let side = sides[(next_u64() as usize) % 3].to_string();
        let m = Monitor {
            width: w,
            height: h,
            work: (0, 0, w, h - 40),
            icon_fraction: frac,
            icon_side: side,
        };
        let g = m.layout().unwrap();
        assert!(g.rect.0 >= g.safe.0 as f64 - 1e-6);
        assert!(g.rect.1 >= g.safe.1 as f64 - 1e-6);
        assert!(g.rect.2 <= g.safe.2 as f64 + 1e-6);
        assert!(g.rect.3 <= g.safe.3 as f64 + 1e-6);
    }

    // 48
    for m in [
        Monitor {
            width: 10,
            height: 20,
            work: (0, 0, 10, 20),
            icon_fraction: 0.25,
            icon_side: "left".to_string(),
        },
        Monitor {
            width: 1920,
            height: 1080,
            work: (0, 0, 1921, 1080),
            icon_fraction: 0.25,
            icon_side: "left".to_string(),
        },
    ] {
        assert!(m.layout().is_err());
    }

    // 49 deterministic render
    let v49 = project(&demo_snapshot(), true, true).unwrap();
    let m49 = Monitor {
        width: 1366,
        height: 768,
        work: (0, 0, 1366, 728),
        icon_fraction: 0.25,
        icon_side: "left".to_string(),
    };
    let a49 = render(&v49, &m49, WallpaperTheme::Midnight).unwrap();
    let b49 = render(&v49, &m49, WallpaperTheme::Midnight).unwrap();
    assert_eq!((a49.width, a49.height), (1366, 768));
    assert_eq!(a49.rgb, b49.rgb);

    // 50 neutral renders same regardless of private task alias
    let mut s50a = demo_snapshot();
    s50a.privacy.paused = true;
    let v50a = project(&s50a, true, true).unwrap();
    let mut s50b = s50a.clone();
    s50b.wallpaper_tasks[0].public_alias = Some("Changed".to_string());
    let v50b = project(&s50b, true, true).unwrap();
    assert_eq!(
        render(&v50a, &m49, WallpaperTheme::Midnight).unwrap().rgb,
        render(&v50b, &m49, WallpaperTheme::Midnight).unwrap().rgb
    );

    // 51 atomic PNG write
    let tmp_dir: PathBuf = std::env::temp_dir().join(format!("lifeos-desk-{}", Uuid::new_v4()));
    let png_path = tmp_dir.join("frame.png");
    atomic_png(&a49, &png_path).unwrap();
    let bytes = std::fs::read(&png_path).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let entries: Vec<_> = std::fs::read_dir(&tmp_dir).unwrap().collect();
    assert_eq!(entries.len(), 1);
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 52 small render
    let m52 = Monitor {
        width: 640,
        height: 480,
        work: (0, 0, 640, 440),
        icon_fraction: 0.25,
        icon_side: "left".to_string(),
    };
    let im52 = render(
        &project(&demo_snapshot(), false, false).unwrap(),
        &m52,
        WallpaperTheme::Midnight,
    )
    .unwrap();
    assert_eq!((im52.width, im52.height), (640, 480));

    // 53-60 OwnershipTests
    let mut o53 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[
        ("A", "a.jpg"),
        ("B", "b.jpg"),
    ]));
    assert_eq!(o53.apply("A", "new.png"), ApplyOutcome::Disabled);

    let mut o54 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[
        ("A", "a.jpg"),
        ("B", "b.jpg"),
    ]));
    o54.enable(&["A"], true).unwrap();
    assert_eq!(o54.apply("A", "new.png"), ApplyOutcome::Applied);
    assert_eq!(o54.disable()["A"], RestoreOutcome::Restored);
    assert_eq!(o54.adapter.get_wallpaper("A").as_deref(), Some("a.jpg"));

    let mut o55 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[
        ("A", "a.jpg"),
        ("B", "b.jpg"),
    ]));
    o55.enable(&["A"], true).unwrap();
    o55.apply("A", "new.png");
    o55.adapter.set_wallpaper("A", "manual.jpg");
    assert_eq!(o55.apply("A", "next.png"), ApplyOutcome::ExternalChange);
    assert_eq!(o55.disable()["A"], RestoreOutcome::LeftUnchanged);
    assert_eq!(
        o55.adapter.get_wallpaper("A").as_deref(),
        Some("manual.jpg")
    );

    let mut o56 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[
        ("A", "a.jpg"),
        ("B", "b.jpg"),
    ]));
    o56.enable(&["A"], true).unwrap();
    o56.apply("A", "new.png");
    assert_eq!(o56.adapter.get_wallpaper("B").as_deref(), Some("b.jpg"));
    assert_eq!(o56.apply("B", "new.png"), ApplyOutcome::Disabled);

    let mut o57 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[("A", "a.jpg")]));
    o57.enable(&["A"], true).unwrap();
    o57.adapter.fail.insert("A".to_string());
    assert_eq!(o57.apply("A", "new.png"), ApplyOutcome::Failed);
    assert_eq!(o57.adapter.get_wallpaper("A").as_deref(), Some("a.jpg"));

    let mut o58 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[("A", "a.jpg")]));
    assert!(o58.enable(&["A"], false).is_err());

    let mut o59 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[("A", "a.jpg")]));
    o59.enable(&["A"], true).unwrap();
    o59.apply("A", "new.png");
    o59.adapter.fail.insert("A".to_string());
    assert_eq!(o59.disable()["A"], RestoreOutcome::RestoreFailed);

    let mut o60 = WallpaperOwnership::new(MockWallpaperAdapter::with_monitors(&[("A", "a.jpg")]));
    o60.enable(&["A"], true).unwrap();
    o60.adapter.set_wallpaper("A", "manual.jpg");
    assert_eq!(o60.apply("A", "new.png"), ApplyOutcome::ExternalChange);

    // 61
    assert_eq!(
        project(&demo_snapshot(), false, false)
            .unwrap()
            .as_of_label
            .as_deref(),
        Some("10:00")
    );

    // 62
    let mut s62 = demo_snapshot();
    let mut g62 = RefreshGate::new(60_000);
    let v62 = project(&s62, false, false).unwrap();
    let (ok62, h62) = g62.decision(&v62, "A", 1000, false);
    assert!(ok62);
    g62.committed(&v62, h62, 1000);
    s62.as_of_ms += 120_000;
    assert!(
        !g62.decision(&project(&s62, false, false).unwrap(), "A", 121_000, false)
            .0
    );

    // 63
    let mut s63 = demo_snapshot();
    s63.plan_status = "no_plan".to_string();
    s63.focus.state = "idle".to_string();
    let v63 = project(&s63, true, true).unwrap();
    assert!(v63.tasks.is_empty());
    assert!(v63.planned.is_none());

    // 64
    let mut s64 = demo_snapshot();
    s64.score = SnapshotScore {
        status: "complete".to_string(),
        value: Some(90.0),
        lower: None,
        upper: None,
    };
    assert_eq!(
        project(&s64, false, true).unwrap().score.unwrap().state,
        "in_progress"
    );

    // 65
    let v65 = project(&demo_snapshot(), false, false).unwrap();
    assert_ne!(
        render(&v65, &m52, WallpaperTheme::Paper).unwrap().rgb,
        render(&v65, &m52, WallpaperTheme::Midnight).unwrap().rgb
    );

    // 66
    let m66 = Monitor {
        width: 320,
        height: 240,
        work: (0, 0, 320, 220),
        icon_fraction: 0.5,
        icon_side: "left".to_string(),
    };
    assert!(m66.layout().is_err());
}
