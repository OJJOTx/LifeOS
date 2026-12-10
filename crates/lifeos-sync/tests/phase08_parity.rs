use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use lifeos_sync::pki::{CertAuthority, is_allowed_private_bind, protect_secret, unprotect_secret};
use lifeos_sync::protocol::{
    LeaseGate, MAX_FRAME, MAX_HISTORY_MS, MAX_LEASE_MS, PairingGate, PhoneSpool, SyncCore,
    clock_quality, digest,
};
use lifeos_sync::tls::{HttpResponse, MtlsServerHandle, PeerAuth, mtls_http_request};
use serde_json::{Value, json};
use uuid::Uuid;

const NOW: i64 = 1_796_889_600_000;

fn uid() -> String {
    Uuid::new_v4().hyphenated().to_string()
}

fn opening(gid: Option<String>, clock: &str, anchor: i64) -> Value {
    json!({
        "generation_id": gid.unwrap_or_else(uid),
        "anchor_utc_ms": anchor,
        "clock_basis": clock,
        "boot_key": "boot",
        "session_key": "session",
    })
}

fn span(a: i64, b: i64, coverage: &str, subject: Option<&str>, reason: Option<&str>) -> Value {
    json!({
        "start": a,
        "end": b,
        "coverage": coverage,
        "subject": subject,
        "reason": reason,
    })
}

fn span_obs() -> Value {
    span(0, 10_000, "observed", Some("pkg:com.example.study"), None)
}

fn batch(gid: &str, seq: i64, spans: Option<Vec<Value>>) -> Value {
    json!({
        "generation_id": gid,
        "sequence": seq,
        "batch_id": uid(),
        "spans": spans.unwrap_or_else(|| vec![span_obs()]),
    })
}

fn close(gid: &str, end: i64, reason: &str) -> Value {
    json!({
        "generation_id": gid,
        "reason": reason,
        "final_offset_ms": end,
    })
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lifeos-phase08-{tag}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct SyncHarness {
    c: SyncCore,
    p: String,
    epoch: String,
    rev: i64,
    s: PhoneSpool,
    o: Value,
    g: String,
}

impl SyncHarness {
    fn new() -> Self {
        let mut c = SyncCore::open_in_memory().unwrap();
        let p = uid();
        let (epoch, rev) = c.enroll(&p, NOW, true).unwrap();
        let s = PhoneSpool::open_in_memory(&p, &epoch, rev, 2000, 32 * 1024 * 1024).unwrap();
        let o = opening(None, "reported_utc", NOW - 100_000);
        let g = o["generation_id"].as_str().unwrap().to_string();
        Self {
            c,
            p,
            epoch,
            rev,
            s,
            o,
            g,
        }
    }

    fn send(&mut self, ack: bool) -> Value {
        let op = self.s.head().unwrap().unwrap();
        let result = self.c.ingest(&self.p, &op, NOW).unwrap();
        if ack {
            self.s.ack(&result).unwrap();
        }
        result
    }

    fn start(&mut self) {
        self.s.add("open", &self.o).unwrap();
        self.send(true);
    }

    fn data(&mut self) -> Value {
        self.start();
        let b = batch(&self.g, 1, None);
        self.s.add("batch", &b).unwrap();
        self.send(true)
    }
}

#[test]
fn phase08_sync_checks_01_to_35() {
    // 01: happy path
    {
        let mut h = SyncHarness::new();
        h.start();
        h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        h.send(true);
        h.s.add("close", &close(&h.g, 10_000, "normal")).unwrap();
        h.send(true);
        assert_eq!(h.c.coverage(&h.p).unwrap().len(), 1);
        assert_eq!(h.s.count().unwrap(), 0);
    }

    // 02: send not prune
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        h.send(false);
        assert_eq!(h.s.count().unwrap(), 1);
    }

    // 03: lost ack duplicate
    {
        let mut h = SyncHarness::new();
        h.start();
        h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        let a = h.send(false);
        let b = h.send(true);
        assert_eq!(a, b);
        assert_eq!(h.c.coverage(&h.p).unwrap().len(), 1);
    }

    // 04: conflicting retry
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        h.send(false);
        let mut bad = h.s.head().unwrap().unwrap();
        bad["body"]["anchor_utc_ms"] = json!(bad["body"]["anchor_utc_ms"].as_i64().unwrap() + 5);
        assert!(h.c.ingest(&h.p, &bad, NOW).is_err());
    }

    // 05: out of order
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        let b = h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        let err = h.c.ingest(&h.p, &b, NOW).unwrap_err();
        assert!(err.to_string().contains("expected sequence:1"));
        h.send(true);
        h.send(true);
    }

    // 06: wrong peer
    {
        let mut h = SyncHarness::new();
        let op = h.s.add("open", &h.o).unwrap();
        assert!(h.c.ingest(&uid(), &op, NOW).is_err());
    }

    // 07: other enrolled peer
    {
        let mut h = SyncHarness::new();
        let p2 = uid();
        h.c.enroll(&p2, NOW, true).unwrap();
        let op = h.s.add("open", &h.o).unwrap();
        assert!(h.c.ingest(&p2, &op, NOW).is_err());
    }

    // 08: scope
    {
        let mut c = SyncCore::open_in_memory().unwrap();
        let p = uid();
        let (e, r) = c.enroll(&p, NOW, false).unwrap();
        let mut s = PhoneSpool::open_in_memory(&p, &e, r, 2000, MAX_FRAME * 10).unwrap();
        let op = s
            .add("open", &opening(None, "reported_utc", NOW - 100_000))
            .unwrap();
        assert!(c.ingest(&p, &op, NOW).is_err());
    }

    // 09: bad ack
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        let mut a = h.send(false);
        a["digest"] = json!("bad");
        assert!(h.s.ack(&a).is_err());
        assert_eq!(h.s.count().unwrap(), 1);
    }

    // 10: ack wrong epoch
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        let mut a = h.send(false);
        a["epoch"] = json!(uid());
        assert!(h.s.ack(&a).is_err());
    }

    // 11: duplicate ack
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        let a = h.send(true);
        assert!(!h.s.ack(&a).unwrap());
    }

    // 12: ack out of order
    {
        let mut h = SyncHarness::new();
        h.s.add("open", &h.o).unwrap();
        let b = h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        let fake_ack = json!({
            "peer": h.p,
            "epoch": h.epoch,
            "revision": h.rev,
            "seq": 2,
            "op_id": b["op_id"],
            "digest": digest(&b).unwrap(),
            "result": "committed",
        });
        assert!(h.s.ack(&fake_ack).is_err());
    }

    // 13: multiple spans atomic
    {
        let mut h = SyncHarness::new();
        h.start();
        let a = batch(
            &h.g,
            1,
            Some(vec![
                span_obs(),
                span(
                    11_000,
                    20_000,
                    "observed",
                    Some("pkg:com.example.study"),
                    None,
                ),
            ]),
        );
        h.s.add("batch", &a).unwrap();
        let op = h.s.head().unwrap().unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
        assert!(h.c.coverage(&h.p).unwrap().is_empty());
        assert_eq!(h.c.grant(&h.p).unwrap().cursor, 1);
    }

    // 14: explicit gap
    {
        let mut h = SyncHarness::new();
        h.start();
        let a = batch(
            &h.g,
            1,
            Some(vec![
                span_obs(),
                span(10_000, 30_000, "unknown", None, Some("missing")),
                span(
                    30_000,
                    40_000,
                    "observed",
                    Some("pkg:com.example.study"),
                    None,
                ),
            ]),
        );
        h.s.add("batch", &a).unwrap();
        h.send(true);
        let cov: Vec<_> =
            h.c.coverage(&h.p)
                .unwrap()
                .into_iter()
                .map(|r| r.coverage)
                .collect();
        assert_eq!(cov, vec!["observed", "unknown", "observed"]);
    }

    // 15: private no subject
    {
        let mut h = SyncHarness::new();
        h.start();
        let a = batch(
            &h.g,
            1,
            Some(vec![span(
                0,
                10_000,
                "redacted",
                Some("pkg:com.example.study"),
                Some("privacy"),
            )]),
        );
        h.s.add("batch", &a).unwrap();
        let op = h.s.head().unwrap().unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 16: privacy gap
    {
        let mut h = SyncHarness::new();
        h.start();
        let a = batch(
            &h.g,
            1,
            Some(vec![span(0, 10_000, "redacted", None, Some("privacy"))]),
        );
        h.s.add("batch", &a).unwrap();
        h.send(true);
        assert!(h.c.coverage(&h.p).unwrap()[0].subject_key.is_none());
    }

    // 17: revoke
    {
        let mut h = SyncHarness::new();
        h.start();
        let op = h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        h.c.revoke(&h.p, false).unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 18: purge no resurrection
    {
        let mut h = SyncHarness::new();
        h.start();
        let old = h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        h.send(true);
        h.c.revoke(&h.p, true).unwrap();
        assert!(h.c.coverage(&h.p).unwrap().is_empty());
        h.c.enroll(&h.p, NOW, true).unwrap();
        assert!(h.c.ingest(&h.p, &old, NOW).is_err());
        assert!(h.c.coverage(&h.p).unwrap().is_empty());
    }

    // 19: reenroll new epoch
    {
        let mut h = SyncHarness::new();
        h.c.revoke(&h.p, false).unwrap();
        let (e, r) = h.c.enroll(&h.p, NOW, true).unwrap();
        assert_ne!(e, h.epoch);
        assert!(r > h.rev);
    }

    // 20: open before close rejected
    {
        let mut h = SyncHarness::new();
        h.start();
        let op =
            h.s.add("open", &opening(None, "reported_utc", NOW - 100_000))
                .unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 21: restart order
    {
        let mut h = SyncHarness::new();
        h.data();
        h.s.add("close", &close(&h.g, 10_000, "restart")).unwrap();
        h.send(true);
        h.s.add("open", &opening(None, "reported_utc", NOW - 100_000))
            .unwrap();
        h.send(true);
        assert_eq!(h.c.grant(&h.p).unwrap().cursor, 4);
    }

    // 22: closed generation
    {
        let mut h = SyncHarness::new();
        h.data();
        h.s.add("close", &close(&h.g, 10_000, "normal")).unwrap();
        h.send(true);
        let op =
            h.s.add(
                "batch",
                &batch(
                    &h.g,
                    2,
                    Some(vec![span(
                        10_000,
                        20_000,
                        "observed",
                        Some("pkg:com.example.study"),
                        None,
                    )]),
                ),
            )
            .unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 23: wrong generation peer
    {
        let mut h = SyncHarness::new();
        h.start();
        let p2 = uid();
        let (e, r) = h.c.enroll(&p2, NOW, true).unwrap();
        let mut s2 = PhoneSpool::open_in_memory(&p2, &e, r, 2000, MAX_FRAME * 10).unwrap();
        let op = s2.add("batch", &batch(&h.g, 1, None)).unwrap();
        assert!(h.c.ingest(&p2, &op, NOW).is_err());
    }

    // 24: wrong batch seq
    {
        let mut h = SyncHarness::new();
        h.start();
        let op = h.s.add("batch", &batch(&h.g, 3, None)).unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 25: bad close tail
    {
        let mut h = SyncHarness::new();
        h.data();
        let op = h.s.add("close", &close(&h.g, 20_000, "normal")).unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 26: future data
    {
        let mut h = SyncHarness::new();
        h.start();
        let op =
            h.s.add(
                "batch",
                &batch(
                    &h.g,
                    1,
                    Some(vec![span(
                        0,
                        1_000_000,
                        "observed",
                        Some("pkg:com.example.study"),
                        None,
                    )]),
                ),
            )
            .unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 27: old open
    {
        let mut h = SyncHarness::new();
        let op =
            h.s.add(
                "open",
                &opening(None, "reported_utc", NOW - MAX_HISTORY_MS - 1),
            )
            .unwrap();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 28: oversize
    {
        let mut h = SyncHarness::new();
        let huge = "x".repeat(MAX_FRAME);
        assert!(h.s.add("open", &json!({"x": huge})).is_err());
    }

    // 29: bounded spool
    {
        let h = SyncHarness::new();
        let mut s = PhoneSpool::open_in_memory(&h.p, &h.epoch, h.rev, 1, 32 * 1024 * 1024).unwrap();
        s.add("open", &h.o).unwrap();
        assert!(s.add("batch", &batch(&h.g, 1, None)).is_err());
        assert_eq!(s.count().unwrap(), 1);
        assert_eq!(s.next_seq().unwrap(), 2);
    }

    // 30: durable reconnect
    {
        let dir = temp_dir("c30");
        let cp = dir.join("core.db");
        let sp = dir.join("phone.db");
        let p = uid();
        let o = opening(None, "reported_utc", NOW - 100_000);
        let gid = o["generation_id"].as_str().unwrap().to_string();
        let (e, r, ack2) = {
            let mut c = SyncCore::open_file(&cp).unwrap();
            let (e, r) = c.enroll(&p, NOW, true).unwrap();
            let mut s = PhoneSpool::open_file(&p, &e, r, &sp, 2000, 32 * 1024 * 1024).unwrap();
            s.add("open", &o).unwrap();
            let a1 = c.ingest(&p, &s.head().unwrap().unwrap(), NOW).unwrap();
            s.ack(&a1).unwrap();
            s.add("batch", &batch(&gid, 1, None)).unwrap();
            let a2 = c.ingest(&p, &s.head().unwrap().unwrap(), NOW).unwrap();
            (e, r, a2)
        };
        let mut c2 = SyncCore::open_file(&cp).unwrap();
        let mut s2 = PhoneSpool::open_file(&p, &e, r, &sp, 2000, 32 * 1024 * 1024).unwrap();
        assert_eq!(
            c2.ingest(&p, &s2.head().unwrap().unwrap(), NOW).unwrap(),
            ack2
        );
        s2.ack(&ack2).unwrap();
        assert_eq!(s2.count().unwrap(), 0);
        assert_eq!(c2.coverage(&p).unwrap().len(), 1);
        drop(c2);
        drop(s2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 31: unsupported version
    {
        let mut h = SyncHarness::new();
        let mut op = h.s.add("open", &h.o).unwrap();
        op["version"] = json!(99);
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 32: backfill not live
    {
        let mut h = SyncHarness::new();
        let a = h.data();
        assert_eq!(a["origin"], "backfill");
    }

    // 33: op id reuse
    {
        let mut h = SyncHarness::new();
        let pre = h.s.add("open", &h.o).unwrap();
        h.send(true);
        let mut op = h.s.add("batch", &batch(&h.g, 1, None)).unwrap();
        op["op_id"] = pre["op_id"].clone();
        assert!(h.c.ingest(&h.p, &op, NOW).is_err());
    }

    // 34 & 35: clock quality
    {
        let sample = clock_quality(1000, 1110, 1120, 1030, 2000).unwrap();
        assert_eq!(sample.offset_ms, 100.0);
        assert_eq!(sample.round_trip_ms, 20);
        assert_eq!(sample.network_uncertainty_ms, 10.0);
        for (c1, s2, s3, c4) in [
            (1000, 1110, 1120, 990),
            (1000, 1110, 1100, 1050),
            (1000, 1110, 2110, 1050),
            (1000, 1110, 1120, 4000),
        ] {
            assert!(clock_quality(c1, s2, s3, c4, 2000).is_none());
        }
    }
}

#[test]
fn phase08_lease_and_pairing_checks_36_to_52_and_60_to_67() {
    fn cmd(l: &mut LeaseGate, s: &str, mono: i64, overrides: Value) -> Value {
        let mut base = json!({
            "id": uid(),
            "session": s,
            "peer": l.peer,
            "epoch": l.epoch,
            "grant": 1,
            "revision": 1,
            "action": "apply",
            "remaining_ms": 120_000,
            "nonce": l.poll(mono).unwrap(),
        });
        if let Some(map) = overrides.as_object() {
            for (k, v) in map {
                base[k] = v.clone();
            }
        }
        base
    }

    // 36: fresh
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        assert_eq!(l.apply(&c, 2000).unwrap(), "applied");
        assert_eq!(l.lease.as_ref().unwrap().until, 121_000);
    }

    // 37: delayed cannot extend
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({"remaining_ms": 1000}));
        assert_eq!(l.apply(&c, 2500).unwrap(), "expired");
    }

    // 38: stale poll
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        assert!(l.apply(&c, 19_000).is_err());
    }

    // 39: nonce replay
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c, 2000).unwrap();
        assert!(l.apply(&c, 2001).is_err());
    }

    // 40: new nonce duplicate no extension
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let mut c = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c, 2000).unwrap();
        let end = l.lease.as_ref().unwrap().until;
        c["nonce"] = json!(l.poll(3000).unwrap());
        c["remaining_ms"] = json!(110_000);
        assert_eq!(l.apply(&c, 4000).unwrap(), "applied");
        assert_eq!(l.lease.as_ref().unwrap().until, end);
    }

    // 41: lease expires offline
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c1 = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c1, 1000).unwrap();
        assert!(!l.active(121_000));
        let c2 = cmd(&mut l, &s, 122_000, json!({}));
        assert_eq!(l.apply(&c2, 123_000).unwrap(), "stale");
    }

    // 42: manual stop
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c1 = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c1, 1000).unwrap();
        l.stop();
        let c2 = cmd(&mut l, &s, 2000, json!({}));
        assert_eq!(l.apply(&c2, 2000).unwrap(), "stale");
        assert!(!l.active(2000));
    }

    // 43: pending stop
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.stop();
        assert!(l.apply(&c, 1100).is_err());
        let c2 = cmd(&mut l, &s, 2000, json!({}));
        assert_eq!(l.apply(&c2, 2100).unwrap(), "stale");
    }

    // 44: revoke
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.revoke();
        assert!(l.apply(&c, 1000).is_err());
    }

    // 45: wrong grant
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({"grant": 2}));
        assert!(l.apply(&c, 1000).is_err());
    }

    // 46: wrong peer
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({"peer": uid()}));
        assert!(l.apply(&c, 1000).is_err());
    }

    // 47: release before apply
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let rel = cmd(
            &mut l,
            &s,
            1000,
            json!({"action": "release", "revision": 2}),
        );
        l.apply(&rel, 1000).unwrap();
        let c = cmd(&mut l, &s, 2000, json!({}));
        assert_eq!(l.apply(&c, 2000).unwrap(), "stale");
    }

    // 48: release other
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c, 1000).unwrap();
        let rel = cmd(
            &mut l,
            &s,
            2000,
            json!({"session": uid(), "action": "release"}),
        );
        l.apply(&rel, 2000).unwrap();
        assert!(l.active(2000));
    }

    // 49: excess ttl
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({"remaining_ms": MAX_LEASE_MS + 1}));
        assert!(l.apply(&c, 1000).is_err());
    }

    // 50: reboot blocks
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c, 1000).unwrap();
        l.reboot();
        assert!(!l.active(1));
        let c2 = cmd(&mut l, &s, 5, json!({}));
        assert_eq!(l.apply(&c2, 5).unwrap(), "stale");
    }

    // 51: conflict
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c, 1000).unwrap();
        let c2 = cmd(&mut l, &s, 2000, json!({"session": uid()}));
        assert_eq!(l.apply(&c2, 2000).unwrap(), "conflict");
    }

    // 52: new explicit arm
    {
        let (p, e, s) = (uid(), uid(), uid());
        let mut l = LeaseGate::new(p, e, 1);
        let c = cmd(&mut l, &s, 1000, json!({}));
        l.apply(&c, 1000).unwrap();
        l.stop();
        l.arm().unwrap();
        let c2 = cmd(&mut l, &s, 2000, json!({"session": uid(), "revision": 2}));
        assert_eq!(l.apply(&c2, 2000).unwrap(), "applied");
    }

    // Pairing checks 60-67
    let fp = "a".repeat(64);
    let default_scopes = vec!["usage:write".to_string(), "snapshot:read".to_string()];

    // 60: pending requires approval
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        assert!(
            g.approve(&inv, &fp, &["usage:write".to_string()], 2000)
                .is_err()
        );
        assert!(g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
        assert_eq!(
            g.approve(&inv, &fp, &["usage:write".to_string()], 3000)
                .unwrap(),
            vec!["usage:write".to_string()]
        );
    }

    // 61: one-use
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        assert!(g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
        assert!(!g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
        g.approve(&inv, &fp, &["usage:write".to_string()], 3000)
            .unwrap();
        assert!(
            g.approve(&inv, &fp, &["usage:write".to_string()], 4000)
                .is_err()
        );
    }

    // 62: expiry
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        assert!(!g.claim(&inv, &tok, &fp, &default_scopes, 121_000).unwrap());
    }

    // 63: approval expiry
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        assert!(g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
        assert!(
            g.approve(&inv, &fp, &["usage:write".to_string()], 121_000)
                .is_err()
        );
    }

    // 64: wrong token attempt limit
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        let wrong = "0".repeat(64);
        for _ in 0..5 {
            assert!(!g.claim(&inv, &wrong, &fp, &default_scopes, 2000).unwrap());
        }
        assert!(!g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
    }

    // 65: cancel
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        g.cancel(&inv).unwrap();
        assert!(!g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
    }

    // 66: no scope escalation
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        assert!(g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
        assert!(
            g.approve(&inv, &fp, &["focus:receive".to_string()], 3000)
                .is_err()
        );
    }

    // 67: key binding
    {
        let mut g = PairingGate::open_in_memory().unwrap();
        let (inv, tok) = g.create(1000).unwrap();
        assert!(g.claim(&inv, &tok, &fp, &default_scopes, 2000).unwrap());
        let other_fp = "b".repeat(64);
        assert!(
            g.approve(&inv, &other_fp, &["usage:write".to_string()], 3000)
                .is_err()
        );
    }
}

#[test]
fn phase08_tls_checks_53_to_59_bind_fence_and_dpapi() {
    let ca = CertAuthority::generate("lab-ca").unwrap();
    let other_ca = CertAuthority::generate("unknown-ca").unwrap();
    let server = ca
        .issue_server_cert("lifeos.test", &[IpAddr::V4(Ipv4Addr::LOCALHOST)])
        .unwrap();
    let phone = ca.issue_client_cert("paired-phone").unwrap();
    let unenrolled = ca.issue_client_cert("not-paired").unwrap();
    let foreign = other_ca.issue_client_cert("foreign").unwrap();

    let allowed = Arc::new(RwLock::new(BTreeMap::new()));
    allowed.write().unwrap().insert(
        phone.fingerprint.clone(),
        PeerAuth {
            peer_id: uid(),
            scopes: vec!["usage:write".to_string()],
            fingerprint: phone.fingerprint.clone(),
        },
    );

    let initial = allowed.read().unwrap().clone();
    let srv = MtlsServerHandle::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        &ca.ca_cert_der,
        &server,
        initial,
        true,
        Arc::new(|_method, _path, peer, _body| match peer {
            Some(_) => HttpResponse::ok_text("OK"),
            None => HttpResponse::denied("DENIED"),
        }),
    )
    .unwrap();
    let addr = srv.addr();

    // 53: mutual TLS 1.3 succeeds
    let (status, tls_ver, body) = mtls_http_request(
        addr,
        "lifeos.test",
        &ca.ca_cert_der,
        Some(phone.as_rustls().unwrap()),
        "GET",
        "/v1/health",
        b"",
    )
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(tls_ver, "TLSv1.3");
    assert_eq!(body, b"OK");

    // 54: without client cert fails TLS
    assert!(
        mtls_http_request(
            addr,
            "lifeos.test",
            &ca.ca_cert_der,
            None,
            "GET",
            "/v1/health",
            b"",
        )
        .is_err()
    );

    // 55: wrong client CA fails TLS
    assert!(
        mtls_http_request(
            addr,
            "lifeos.test",
            &ca.ca_cert_der,
            Some(foreign.as_rustls().unwrap()),
            "GET",
            "/v1/health",
            b"",
        )
        .is_err()
    );

    // 56: wrong server CA fails TLS
    assert!(
        mtls_http_request(
            addr,
            "lifeos.test",
            &other_ca.ca_cert_der,
            Some(phone.as_rustls().unwrap()),
            "GET",
            "/v1/health",
            b"",
        )
        .is_err()
    );

    // 57: hostname mismatch fails TLS
    assert!(
        mtls_http_request(
            addr,
            "wrong.test",
            &ca.ca_cert_der,
            Some(phone.as_rustls().unwrap()),
            "GET",
            "/v1/health",
            b"",
        )
        .is_err()
    );

    // 58: trusted but unenrolled -> 403 DENIED
    let (status, _, body) = mtls_http_request(
        addr,
        "lifeos.test",
        &ca.ca_cert_der,
        Some(unenrolled.as_rustls().unwrap()),
        "GET",
        "/v1/health",
        b"",
    )
    .unwrap();
    assert_eq!(status, 403);
    assert_eq!(body, b"DENIED");

    // 59: revoked certificate -> 403 DENIED
    srv.revoke_fingerprint(&phone.fingerprint);
    let (status, _, body) = mtls_http_request(
        addr,
        "lifeos.test",
        &ca.ca_cert_der,
        Some(phone.as_rustls().unwrap()),
        "GET",
        "/v1/health",
        b"",
    )
    .unwrap();
    assert_eq!(status, 403);
    assert_eq!(body, b"DENIED");
    srv.stop();

    // Private bind fence checks
    assert!(!is_allowed_private_bind(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
    assert!(!is_allowed_private_bind(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
    assert!(!is_allowed_private_bind(IpAddr::V4(Ipv4Addr::new(
        8, 8, 8, 8
    ))));
    assert!(is_allowed_private_bind(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert!(is_allowed_private_bind(IpAddr::V4(Ipv4Addr::new(
        192, 168, 1, 50
    ))));
    assert!(is_allowed_private_bind(IpAddr::V4(Ipv4Addr::new(
        100, 64, 0, 1
    ))));
    assert!(
        MtlsServerHandle::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
            &ca.ca_cert_der,
            &server,
            BTreeMap::new(),
            true,
            Arc::new(|_, _, _, _| HttpResponse::ok_text("OK")),
        )
        .is_err()
    );

    // DPAPI protection round-trip
    let secret = b"lifeos-test-private-key-material";
    let protected = protect_secret(secret).unwrap();
    let recovered = unprotect_secret(&protected).unwrap();
    assert_eq!(recovered, secret);
}
