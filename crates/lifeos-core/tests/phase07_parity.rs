use std::path::PathBuf;

use lifeos_core::automation::{
    AutomationEngine, AutomationRule, AutomationRuleConfig, OutboxCommand, SimulatedReceiver,
    SnapshotRing, SnapshotSync,
};
use serde_json::{Value, json};
use uuid::Uuid;

fn ev(id: &str, typ: &str, source: &str, time: i64, origin: &str, data: Value) -> Value {
    json!({
        "id": id,
        "type": typ,
        "source": source,
        "time": time,
        "origin": origin,
        "data": data,
    })
}

fn off_data(session: &str) -> Value {
    json!({
        "session": session,
        "confidence": "high",
        "private": false,
        "conflict": false,
        "quiet": false,
        "sustained_seconds": 35,
    })
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lifeos-phase07-{tag}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Harness {
    e: AutomationEngine,
    r: SimulatedReceiver,
}

impl Harness {
    fn new() -> Self {
        Self {
            e: AutomationEngine::open_in_memory().unwrap(),
            r: SimulatedReceiver::open_in_memory().unwrap(),
        }
    }

    fn start(&mut self, duration: i64, lecture_id: Option<&str>, now: i64) -> String {
        self.e.consent().unwrap();
        let data = match lecture_id {
            Some(l) => json!({"session": "S", "duration": duration, "lecture_id": l}),
            None => json!({"session": "S", "duration": duration}),
        };
        self.e
            .ingest(
                "user",
                &ev("s", "focus.start", "user", now, "live", data),
                now,
            )
            .unwrap()
    }

    fn stop(&mut self, now: i64) -> String {
        self.e
            .ingest(
                "user",
                &ev(
                    "stop",
                    "focus.stop",
                    "user",
                    now,
                    "live",
                    json!({"session": "S"}),
                ),
                now,
            )
            .unwrap()
    }

    fn dispatch(&mut self, now: i64, ack: bool) -> Option<(OutboxCommand, String)> {
        let cmd = self.e.pending(now).unwrap()?;
        let result = self.r.apply(&cmd, now).unwrap();
        if ack {
            self.e.ack(&cmd.id, &result, now).unwrap();
        }
        Some((cmd, result))
    }
}

#[test]
fn phase07_checks_01_to_25() {
    // 01: default off
    {
        let mut h = Harness::new();
        let res =
            h.e.ingest(
                "user",
                &ev(
                    "s",
                    "focus.start",
                    "user",
                    100,
                    "live",
                    json!({"session": "S"}),
                ),
                100,
            )
            .unwrap();
        assert_eq!(res, "disabled");
        assert!(h.e.rows().unwrap().is_empty());
    }

    // 02: start opt in
    {
        let mut h = Harness::new();
        assert_eq!(h.start(1500, Some("L"), 100), "started");
        assert_eq!(h.dispatch(100, true).unwrap().1, "applied");
    }

    // 03: idempotent event
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let same = ev(
            "s",
            "focus.start",
            "user",
            100,
            "live",
            json!({"session": "S", "duration": 1500, "lecture_id": "L"}),
        );
        assert_eq!(h.e.ingest("user", &same, 100).unwrap(), "started");
        assert_eq!(h.e.rows().unwrap().len(), 1);
    }

    // 04: conflicting event
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let other = ev(
            "s",
            "focus.start",
            "user",
            100,
            "live",
            json!({"session": "other"}),
        );
        assert!(h.e.ingest("user", &other, 100).is_err());
    }

    // 05: source binding
    {
        let mut h = Harness::new();
        assert!(
            h.e.ingest(
                "student",
                &ev(
                    "x",
                    "focus.start",
                    "user",
                    100,
                    "live",
                    json!({"session": "S"})
                ),
                100,
            )
            .is_err()
        );
    }

    // 06: scope
    {
        let mut h = Harness::new();
        assert!(
            h.e.ingest(
                "student",
                &ev(
                    "x",
                    "focus.start",
                    "student",
                    100,
                    "live",
                    json!({"session": "S"})
                ),
                100,
            )
            .is_err()
        );
    }

    // 07: replay/backfill/reclass ignored
    {
        let mut h = Harness::new();
        h.e.consent().unwrap();
        for origin in ["replay", "backfill", "reclass"] {
            let res =
                h.e.ingest(
                    "user",
                    &ev(
                        origin,
                        "focus.start",
                        "user",
                        100,
                        origin,
                        json!({"session": "S"}),
                    ),
                    100,
                )
                .unwrap();
            assert_eq!(res, "historical");
        }
        assert!(h.e.rows().unwrap().is_empty());
    }

    // 08: stale
    {
        let mut h = Harness::new();
        h.e.consent().unwrap();
        let res =
            h.e.ingest(
                "user",
                &ev(
                    "x",
                    "focus.start",
                    "user",
                    50,
                    "live",
                    json!({"session": "S"}),
                ),
                100,
            )
            .unwrap();
        assert_eq!(res, "historical");
    }

    // 09: future clock
    {
        let mut h = Harness::new();
        assert!(
            h.e.ingest(
                "user",
                &ev(
                    "x",
                    "focus.start",
                    "user",
                    150,
                    "live",
                    json!({"session": "S"})
                ),
                100,
            )
            .is_err()
        );
    }

    // 10: play not restriction
    {
        let mut h = Harness::new();
        h.e.consent().unwrap();
        let res =
            h.e.ingest(
                "student",
                &ev(
                    "play",
                    "lecture.playing",
                    "student",
                    100,
                    "live",
                    json!({"session": "S"}),
                ),
                100,
            )
            .unwrap();
        assert_eq!(res, "observed");
        assert!(h.e.rows().unwrap().is_empty());
    }

    // 11: pause not end
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.e.ingest(
            "student",
            &ev(
                "pause",
                "lecture.paused",
                "student",
                100,
                "live",
                json!({"session": "S"}),
            ),
            100,
        )
        .unwrap();
        assert_eq!(h.e.state().unwrap().focus_session.as_deref(), Some("S"));
    }

    // 12: verified linked end
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        let res =
            h.e.ingest(
                "student",
                &ev(
                    "end",
                    "lecture.ended",
                    "student",
                    100,
                    "live",
                    json!({"session": "S", "lecture_id": "L", "verified": true}),
                ),
                100,
            )
            .unwrap();
        assert_eq!(res, "stopped");
        assert_eq!(h.dispatch(100, true).unwrap().1, "released");
    }

    // 13: unlinked end ignored
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.e.ingest(
            "student",
            &ev(
                "end",
                "lecture.ended",
                "student",
                100,
                "live",
                json!({"session": "S", "lecture_id": "other", "verified": true}),
            ),
            100,
        )
        .unwrap();
        assert_eq!(h.e.state().unwrap().focus_session.as_deref(), Some("S"));
    }

    // 14: manual stop cancels offline start
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.stop(110);
        assert_eq!(h.e.rows().unwrap()[0].status, "cancelled");
        assert_eq!(h.dispatch(110, true).unwrap().1, "released");
        assert!(h.dispatch(111, true).is_none());
    }

    // 15: stop beats reordered start
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let start = h.e.pending(100).unwrap().unwrap();
        h.stop(110);
        let release = h.e.pending(110).unwrap().unwrap();
        h.r.apply(&release, 110).unwrap();
        assert_eq!(h.r.apply(&start, 111).unwrap(), "manual_stop");
        assert!(h.r.state().unwrap().session_id.is_none());
    }

    // 16: expired pending start
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        assert!(h.e.pending(220).unwrap().is_none());
        assert_eq!(h.e.rows().unwrap()[0].status, "expired");
    }

    // 17: receiver rejects expired
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let cmd = h.e.pending(100).unwrap().unwrap();
        assert_eq!(h.r.apply(&cmd, 220).unwrap(), "expired");
    }

    // 18: retry same key
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let a = h.dispatch(100, false).unwrap().0;
        assert!(h.e.pending(101).unwrap().is_none());
        let b = h.dispatch(102, true).unwrap().0;
        assert_eq!(a.id, b.id);
        assert_eq!(h.r.state().unwrap().applies, 1);
    }

    // 19: duplicate does not extend lease
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let c = h.dispatch(100, false).unwrap().0;
        let before = h.r.state().unwrap().lease_until;
        h.r.apply(&c, 110).unwrap();
        assert_eq!(h.r.state().unwrap().lease_until, before);
    }

    // 20: lease expires offline
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.r.tick(220).unwrap();
        assert!(h.r.state().unwrap().session_id.is_none());
    }

    // 21: manual stop renewal denied
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.r.manual_stop().unwrap();
        h.e.renew(130, "r").unwrap();
        assert_eq!(h.dispatch(130, true).unwrap().1, "manual_stop");
        assert!(h.e.state().unwrap().focus_session.is_none());
    }

    // 22: renew before expiry
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.renew(150, "r").unwrap();
        assert_eq!(h.dispatch(150, true).unwrap().1, "applied");
        assert_eq!(h.r.state().unwrap().lease_until, Some(270));
    }

    // 23: expired lease not restarted
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.renew(230, "r").unwrap();
        assert_eq!(h.dispatch(230, true).unwrap().1, "manual_stop");
    }

    // 24: revoke releases
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.ingest(
            "user",
            &ev(
                "revoke",
                "automation.revoke",
                "user",
                110,
                "live",
                json!({}),
            ),
            110,
        )
        .unwrap();
        assert_eq!(h.dispatch(110, true).unwrap().1, "released");
        assert!(h.e.renew(111, "r").unwrap().is_none());
    }

    // 25: consent no restart
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.stop(110);
        h.e.consent().unwrap();
        let res =
            h.e.ingest(
                "user",
                &ev(
                    "new",
                    "focus.start",
                    "user",
                    111,
                    "live",
                    json!({"session": "S"}),
                ),
                111,
            )
            .unwrap();
        assert_eq!(res, "closed session");
    }
}

#[test]
fn phase07_checks_26_to_45_and_rules() {
    // 26: session deadline clamps lease
    {
        let mut h = Harness::new();
        h.start(20, Some("L"), 100);
        h.dispatch(100, true);
        assert_eq!(h.r.state().unwrap().lease_until, Some(120));
        h.e.tick(120).unwrap();
        assert!(h.e.state().unwrap().focus_session.is_none());
    }

    // 27: low confidence
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let mut d = off_data("S");
        d["confidence"] = json!("low");
        let res =
            h.e.ingest(
                "context",
                &ev("off", "context.off_plan", "context", 110, "live", d),
                110,
            )
            .unwrap();
        assert_eq!(res, "insufficient evidence or quiet");
    }

    // 28: private/conflict/quiet true or null
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        for f in ["private", "conflict", "quiet"] {
            for v in [json!(true), Value::Null] {
                let mut d = off_data("S");
                d[f] = v.clone();
                let eid = format!("{f}{v}");
                let res =
                    h.e.ingest(
                        "context",
                        &ev(&eid, "context.off_plan", "context", 110, "live", d),
                        110,
                    )
                    .unwrap();
                assert_eq!(res, "insufficient evidence or quiet");
            }
        }
    }

    // 29: sustained threshold
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let mut d = off_data("S");
        d["sustained_seconds"] = json!(29);
        let res =
            h.e.ingest(
                "context",
                &ev("off", "context.off_plan", "context", 110, "live", d),
                110,
            )
            .unwrap();
        assert_eq!(res, "not sustained");
    }

    // 30: notification cooldown & cap
    {
        let mut h = Harness::new();
        h.start(2400, Some("L"), 100);
        assert_eq!(
            h.e.ingest(
                "context",
                &ev(
                    "off",
                    "context.off_plan",
                    "context",
                    110,
                    "live",
                    off_data("S")
                ),
                110,
            )
            .unwrap(),
            "notified"
        );
        assert_eq!(
            h.e.ingest(
                "context",
                &ev(
                    "off2",
                    "context.off_plan",
                    "context",
                    120,
                    "live",
                    off_data("S")
                ),
                120,
            )
            .unwrap(),
            "cooldown or cap"
        );
        assert_eq!(
            h.e.ingest(
                "context",
                &ev(
                    "off3",
                    "context.off_plan",
                    "context",
                    710,
                    "live",
                    off_data("S")
                ),
                710,
            )
            .unwrap(),
            "notified"
        );
        assert_eq!(
            h.e.ingest(
                "context",
                &ev(
                    "off4",
                    "context.off_plan",
                    "context",
                    1310,
                    "live",
                    off_data("S")
                ),
                1310,
            )
            .unwrap(),
            "notified"
        );
        assert_eq!(
            h.e.ingest(
                "context",
                &ev(
                    "off5",
                    "context.off_plan",
                    "context",
                    1910,
                    "live",
                    off_data("S")
                ),
                1910,
            )
            .unwrap(),
            "cooldown or cap"
        );
    }

    // 31: notification dedupe
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.ingest(
            "context",
            &ev(
                "off",
                "context.off_plan",
                "context",
                110,
                "live",
                off_data("S"),
            ),
            110,
        )
        .unwrap();
        let c = h.dispatch(110, false).unwrap().0;
        h.r.apply(&c, 112).unwrap();
        assert_eq!(h.r.state().unwrap().notices, 1);
    }

    // 32: notifications cancel on end
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.ingest(
            "context",
            &ev(
                "off",
                "context.off_plan",
                "context",
                110,
                "live",
                off_data("S"),
            ),
            110,
        )
        .unwrap();
        h.stop(111);
        assert_eq!(h.e.rows().unwrap()[1].status, "cancelled");
    }

    // 33: bounded retry -> uncertain
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        for t in [100, 102, 106] {
            assert!(h.e.pending(t).unwrap().is_some());
        }
        assert!(h.e.pending(114).unwrap().is_none());
        assert_eq!(h.e.rows().unwrap()[0].status, "uncertain");
    }

    // 34: receiver conflicting payload
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let mut c = h.dispatch(100, true).unwrap().0;
        c.session_id = "fake".to_string();
        assert!(h.r.apply(&c, 101).is_err());
    }

    // 35: release not other session
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.stop(110);
        let mut c = h.e.pending(110).unwrap().unwrap();
        c.session_id = "other".to_string();
        h.r.apply(&c, 110).unwrap();
        assert_eq!(h.r.state().unwrap().session_id.as_deref(), Some("S"));
    }

    // 36: durable commit & reconnect
    {
        let dir = temp_dir("c36");
        let ep = dir.join("e.db");
        let rp = dir.join("r.db");
        let c_id = {
            let mut h = Harness {
                e: AutomationEngine::open_file(&ep).unwrap(),
                r: SimulatedReceiver::open_file(&rp).unwrap(),
            };
            h.start(1500, Some("L"), 100);
            h.dispatch(100, false).unwrap().0.id
        };
        let mut h2 = Harness {
            e: AutomationEngine::open_file(&ep).unwrap(),
            r: SimulatedReceiver::open_file(&rp).unwrap(),
        };
        assert_eq!(h2.dispatch(102, true).unwrap().0.id, c_id);
        assert_eq!(h2.r.state().unwrap().applies, 1);
        drop(h2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 37: failed transaction not receipted
    {
        let mut h = Harness::new();
        h.e.consent().unwrap();
        assert!(
            h.e.ingest(
                "user",
                &ev(
                    "x",
                    "focus.start",
                    "user",
                    100,
                    "live",
                    json!({"session": "S", "duration": 0})
                ),
                100,
            )
            .is_err()
        );
        assert!(h.e.rows().unwrap().is_empty());
        assert_eq!(
            h.e.ingest(
                "user",
                &ev(
                    "x",
                    "focus.start",
                    "user",
                    100,
                    "live",
                    json!({"session": "S", "duration": 20})
                ),
                100,
            )
            .unwrap(),
            "started"
        );
    }

    // 38: snapshot lag
    {
        let mut ring = SnapshotRing::new(2);
        for i in 0..4 {
            ring.publish(i);
        }
        assert_eq!(
            ring.since(0),
            SnapshotSync::Resync {
                sequence: 4,
                snapshot: Some(3)
            }
        );
        assert_eq!(
            ring.since(3),
            SnapshotSync::Delta {
                events: vec![(4, 3)]
            }
        );
    }

    // 39: late ack does not undo stop
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let c = h.e.pending(100).unwrap().unwrap();
        h.stop(110);
        h.e.ack(&c.id, "applied", 111).unwrap();
        assert_eq!(h.e.rows().unwrap()[0].status, "cancelled");
    }

    // 40: session mismatch
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        assert_eq!(
            h.e.ingest(
                "context",
                &ev(
                    "off",
                    "context.off_plan",
                    "context",
                    110,
                    "live",
                    off_data("other")
                ),
                110,
            )
            .unwrap(),
            "no matching session"
        );
    }

    // 41: stale revision
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        let mut stale = h.e.pending(100).unwrap().unwrap();
        h.stop(110);
        let rel = h.e.pending(110).unwrap().unwrap();
        h.r.apply(&rel, 110).unwrap();
        stale.id = "stale".to_string();
        stale.session_id = "new".to_string();
        assert_eq!(h.r.apply(&stale, 111).unwrap(), "stale");
    }

    // 42: context clear cancels pending notice
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.ingest(
            "context",
            &ev(
                "off",
                "context.off_plan",
                "context",
                110,
                "live",
                off_data("S"),
            ),
            110,
        )
        .unwrap();
        h.e.ingest(
            "context",
            &ev(
                "clear",
                "context.cleared",
                "context",
                111,
                "live",
                json!({"session": "S"}),
            ),
            111,
        )
        .unwrap();
        assert_eq!(h.e.rows().unwrap()[1].status, "cancelled");
        assert!(h.dispatch(112, true).is_none());
    }

    // 43: new unknown cancels notice
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        h.e.ingest(
            "context",
            &ev(
                "off",
                "context.off_plan",
                "context",
                110,
                "live",
                off_data("S"),
            ),
            110,
        )
        .unwrap();
        let mut d = off_data("S");
        d["confidence"] = json!("unknown");
        h.e.ingest(
            "context",
            &ev("unknown", "context.off_plan", "context", 111, "live", d),
            111,
        )
        .unwrap();
        assert_eq!(h.e.rows().unwrap()[1].status, "cancelled");
    }

    // 44: live manual stop not blocked by stale clock
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        let res =
            h.e.ingest(
                "user",
                &ev(
                    "oldstop",
                    "focus.stop",
                    "user",
                    10,
                    "live",
                    json!({"session": "S"}),
                ),
                111,
            )
            .unwrap();
        assert_eq!(res, "stopped");
    }

    // 45: replayed stop not executed
    {
        let mut h = Harness::new();
        h.start(1500, Some("L"), 100);
        h.dispatch(100, true);
        let res =
            h.e.ingest(
                "user",
                &ev(
                    "replay",
                    "focus.stop",
                    "user",
                    110,
                    "replay",
                    json!({"session": "S"}),
                ),
                111,
            )
            .unwrap();
        assert_eq!(res, "historical");
        assert_eq!(h.e.state().unwrap().focus_session.as_deref(), Some("S"));
    }

    // Extra: starter rule validation & disabled-by-default focus control safety gate
    let starter = AutomationRuleConfig::starter();
    assert!(!starter.enabled);
    starter.validate().unwrap();
    let mut bad = starter.clone();
    bad.rules.push(AutomationRule {
        id: "score-punish".to_string(),
        trigger: "score.low".to_string(),
        action: "focus.apply".to_string(),
        require_high_confidence: true,
        min_sustained_seconds: 0,
        cooldown_seconds: 0,
        priority: 1,
    });
    assert!(bad.validate().is_err());

    let engine = AutomationEngine::open_in_memory().unwrap();
    let st = engine.state().unwrap();
    assert!(!st.consent);
    assert!(!st.focus_control_feature_enabled);
}
