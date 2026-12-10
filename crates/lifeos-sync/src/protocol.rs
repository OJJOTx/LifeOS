use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use lifeos_contracts::{PairedDeviceInfo, PairingInviteInfo};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MAX_FRAME: usize = 256 * 1024;
pub const MAX_BATCH: usize = 512;
pub const MAX_FUTURE_MS: i64 = 120_000;
pub const MAX_HISTORY_MS: i64 = 7 * 24 * 3600 * 1000;
pub const MAX_LEASE_MS: i64 = 120_000;
pub const MAX_POLL_MS: i64 = 15_000;

pub const PAIRING_SCOPES: &[&str] = &[
    "usage:write",
    "snapshot:read",
    "focus:receive",
    "focus:status",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected(pub String);

impl Rejected {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

pub type Result<T> = std::result::Result<T, Rejected>;

pub fn canonical_json(value: &Value) -> Result<String> {
    let normalized = normalize_json(value)?;
    serde_json::to_string(&normalized).map_err(|e| Rejected::new(e.to_string()))
}

fn normalize_json(value: &Value) -> Result<Value> {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(value.clone()),
        Value::Number(n) => {
            if let Some(f) = n.as_f64()
                && !f.is_finite()
            {
                return Err(Rejected::new("non-finite float rejected"));
            }
            Ok(Value::Number(n.clone()))
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(normalize_json(item)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), normalize_json(v)?);
            }
            let mut out = Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Ok(Value::Object(out))
        }
    }
}

pub fn digest(obj: &Value) -> Result<String> {
    let raw = canonical_json(obj)?;
    Ok(hex::encode(Sha256::digest(raw.as_bytes())))
}

pub fn valid_uid(v: &str) -> bool {
    Uuid::parse_str(v).is_ok_and(|u| u.hyphenated().to_string() == v)
}

fn require(cond: bool, detail: &str) -> Result<()> {
    if !cond {
        return Err(Rejected::new(detail));
    }
    Ok(())
}

fn integer(v: Option<&Value>, low: i64, high: i64) -> Option<i64> {
    let n = v?.as_i64()?;
    (low..=high).contains(&n).then_some(n)
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::getrandom(&mut buf).map_err(|e| Rejected::new(format!("rng failed: {e}")))?;
    Ok(hex::encode(buf))
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClockSample {
    pub offset_ms: f64,
    pub round_trip_ms: i64,
    pub network_uncertainty_ms: f64,
}

pub fn clock_quality(c1: i64, s2: i64, s3: i64, c4: i64, max_delay: i64) -> Option<ClockSample> {
    if c1 < 0 || s2 < 0 || s3 < 0 || c4 < 0 || c4 < c1 || s3 < s2 {
        return None;
    }
    let delay = (c4 - c1) - (s3 - s2);
    if delay < 0 || delay > max_delay {
        return None;
    }
    let offset_ms = ((s2 - c1) as f64 + (s3 - c4) as f64) / 2.0;
    let uncertainty = delay as f64 / 2.0;
    Some(ClockSample {
        offset_ms,
        round_trip_ms: delay,
        network_uncertainty_ms: uncertainty,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncGrant {
    pub peer_id: String,
    pub epoch: String,
    pub revision: i64,
    pub active: bool,
    pub usage_allowed: bool,
    pub scopes: Vec<String>,
    pub cert_fingerprint: Option<String>,
    pub stream_id: i64,
    pub cursor: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageRow {
    pub coverage: String,
    pub state_key: Option<String>,
    pub subject_key: Option<String>,
    pub reason: Option<String>,
    pub start_utc_ms: i64,
    pub end_utc_ms: i64,
}

fn ensure_sync_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS sync_grants (
            peer_id TEXT PRIMARY KEY NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
            epoch TEXT NOT NULL,
            revision INTEGER NOT NULL,
            active INTEGER NOT NULL,
            usage_allowed INTEGER NOT NULL,
            scopes_json TEXT NOT NULL,
            cert_fingerprint TEXT,
            stream_id INTEGER NOT NULL REFERENCES streams(stream_id) ON DELETE CASCADE,
            cursor INTEGER NOT NULL DEFAULT 0,
            updated_at_utc_ms INTEGER NOT NULL DEFAULT 0
        ) STRICT;
        CREATE TABLE IF NOT EXISTS sync_receipts (
            peer_id TEXT NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
            epoch TEXT NOT NULL,
            seq INTEGER NOT NULL,
            op_id TEXT NOT NULL UNIQUE,
            digest TEXT NOT NULL,
            result_json TEXT NOT NULL,
            committed_at_utc_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (peer_id, epoch, seq)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS pairing_invites (
            invite_id TEXT PRIMARY KEY NOT NULL,
            secret_digest TEXT,
            expires_utc_ms INTEGER NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL,
            csr_fingerprint TEXT,
            scopes_json TEXT,
            created_at_utc_ms INTEGER NOT NULL DEFAULT 0,
            csr_pem TEXT,
            issued_cert_pem TEXT,
            issued_cert_fingerprint TEXT,
            assigned_peer_id TEXT,
            assigned_epoch TEXT,
            assigned_revision INTEGER
        ) STRICT;
        CREATE TABLE IF NOT EXISTS device_sync_status (
            device_id TEXT PRIMARY KEY NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
            last_collected_utc_ms INTEGER,
            last_synced_utc_ms INTEGER,
            last_live_utc_ms INTEGER,
            last_offset_ms REAL,
            last_rtt_ms INTEGER,
            last_uncertainty_ms REAL,
            phone_actual TEXT NOT NULL DEFAULT 'unavailable',
            phone_confirmed_fresh INTEGER NOT NULL DEFAULT 0,
            updated_at_utc_ms INTEGER NOT NULL DEFAULT 0
        ) STRICT;",
    )
    .map_err(|e| Rejected::new(e.to_string()))
}

pub fn enroll_on(
    conn: &mut Connection,
    peer: &str,
    label: &str,
    now: i64,
    allow_usage: bool,
    scopes: Option<&[String]>,
    cert_fingerprint: Option<&str>,
) -> Result<(String, i64)> {
    require(valid_uid(peer), "invalid device")?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let old: Option<(i64, i64)> = tx
        .query_row(
            "SELECT revision, active FROM sync_grants WHERE peer_id = ?1",
            params![peer],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    if let Some((_, active)) = old {
        require(active == 0, "already enrolled")?;
    }
    let epoch = Uuid::new_v4().hyphenated().to_string();
    let rev = old.map_or(1, |(r, _)| r + 1);
    tx.execute(
        "INSERT OR IGNORE INTO devices (device_id, platform, label, enrolled_utc_ms, enabled)
         VALUES (?1, 'android', ?2, ?3, 1)",
        params![peer, label, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    let stream_key = format!("android:{epoch}");
    tx.execute(
        "INSERT INTO streams (device_id, stream_key, kind) VALUES (?1, ?2, 'android_app')",
        params![peer, stream_key],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    let stream_id = tx.last_insert_rowid();

    let scope_vec: Vec<String> = match scopes {
        Some(s) => s.to_vec(),
        None => {
            if allow_usage {
                vec!["usage:write".to_string(), "snapshot:read".to_string()]
            } else {
                vec!["snapshot:read".to_string()]
            }
        }
    };
    let scopes_json =
        serde_json::to_string(&scope_vec).map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "INSERT OR REPLACE INTO sync_grants
         (peer_id, epoch, revision, active, usage_allowed, scopes_json, cert_fingerprint, stream_id, cursor, updated_at_utc_ms)
         VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, 0, ?8)",
        params![
            peer,
            epoch,
            rev,
            i64::from(allow_usage),
            scopes_json,
            cert_fingerprint,
            stream_id,
            now.max(0)
        ],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    tx.execute(
        "INSERT OR IGNORE INTO device_sync_status (device_id, updated_at_utc_ms) VALUES (?1, ?2)",
        params![peer, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok((epoch, rev))
}

pub fn grant_on(conn: &Connection, peer: &str) -> Result<SyncGrant> {
    let row: Option<SyncGrant> = conn
        .query_row(
            "SELECT peer_id, epoch, revision, active, usage_allowed, scopes_json,
                    cert_fingerprint, stream_id, cursor
             FROM sync_grants WHERE peer_id = ?1",
            params![peer],
            |r| {
                let scopes_raw: String = r.get(5)?;
                let scopes: Vec<String> = serde_json::from_str(&scopes_raw).unwrap_or_default();
                Ok(SyncGrant {
                    peer_id: r.get(0)?,
                    epoch: r.get(1)?,
                    revision: r.get(2)?,
                    active: r.get::<_, i64>(3)? != 0,
                    usage_allowed: r.get::<_, i64>(4)? != 0,
                    scopes,
                    cert_fingerprint: r.get(6)?,
                    stream_id: r.get(7)?,
                    cursor: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some(g) = row else {
        return Err(Rejected::new("not authorized"));
    };
    require(g.active && g.usage_allowed, "not authorized")?;
    Ok(g)
}

pub fn revoke_on(
    conn: &mut Connection,
    peer: &str,
    purge: bool,
    now: i64,
) -> Result<Option<String>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let fp: Option<Option<String>> = tx
        .query_row(
            "SELECT cert_fingerprint FROM sync_grants WHERE peer_id = ?1",
            params![peer],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some(fp_opt) = fp else {
        return Err(Rejected::new("unknown peer"));
    };
    tx.execute(
        "UPDATE sync_grants SET active = 0, revision = revision + 1, updated_at_utc_ms = ?1
         WHERE peer_id = ?2",
        params![now.max(0), peer],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "UPDATE generations
         SET closed_offset_ms = covered_until_offset_ms, close_reason = 'retired'
         WHERE closed_offset_ms IS NULL
           AND stream_id IN (SELECT stream_id FROM streams WHERE device_id = ?1)",
        params![peer],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    if purge {
        tx.execute(
            "DELETE FROM intervals WHERE stream_id IN (SELECT stream_id FROM streams WHERE device_id = ?1)",
            params![peer],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.execute(
            "DELETE FROM event_markers WHERE stream_id IN (SELECT stream_id FROM streams WHERE device_id = ?1)",
            params![peer],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    }
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(fp_opt)
}

pub fn ingest_op_on(
    conn: &mut Connection,
    authenticated_peer: &str,
    op: &Value,
    now: i64,
) -> Result<Value> {
    let g = grant_on(conn, authenticated_peer)?;
    let obj = op
        .as_object()
        .ok_or_else(|| Rejected::new("bad envelope"))?;
    let expected_keys: BTreeSet<&str> = [
        "version", "peer", "epoch", "revision", "seq", "op_id", "kind", "body",
    ]
    .into_iter()
    .collect();
    let actual_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    require(actual_keys == expected_keys, "bad envelope")?;
    require(
        obj.get("version").and_then(Value::as_i64) == Some(1),
        "unsupported version",
    )?;
    let peer_val = obj.get("peer").and_then(Value::as_str);
    let epoch_val = obj.get("epoch").and_then(Value::as_str);
    let rev_val = obj.get("revision").and_then(Value::as_i64);
    require(
        peer_val == Some(authenticated_peer)
            && epoch_val == Some(g.epoch.as_str())
            && rev_val == Some(g.revision),
        "peer/epoch/grant mismatch",
    )?;

    let seq = integer(obj.get("seq"), 1, (1_i64 << 53) - 1)
        .ok_or_else(|| Rejected::new("bad identity"))?;
    let op_id = obj
        .get("op_id")
        .and_then(Value::as_str)
        .filter(|s| valid_uid(s))
        .ok_or_else(|| Rejected::new("bad identity"))?;
    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| Rejected::new("bad identity"))?;
    let body = obj
        .get("body")
        .filter(|v| v.is_object())
        .ok_or_else(|| Rejected::new("bad identity"))?;

    let raw = canonical_json(op)?;
    require(raw.len() <= MAX_FRAME, "frame too large")?;
    let d = digest(op)?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;

    let old: Option<(String, String, String)> = tx
        .query_row(
            "SELECT op_id, digest, result_json FROM sync_receipts
             WHERE peer_id = ?1 AND epoch = ?2 AND seq = ?3",
            params![authenticated_peer, g.epoch, seq],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    if let Some((old_op_id, old_digest, old_result_json)) = old {
        require(old_op_id == op_id && old_digest == d, "receipt conflict")?;
        let parsed: Value =
            serde_json::from_str(&old_result_json).map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(parsed);
    }

    let expected_seq = g.cursor + 1;
    if seq != expected_seq {
        return Err(Rejected::new(format!("expected sequence:{expected_seq}")));
    }
    let reused: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM sync_receipts WHERE op_id = ?1",
            params![op_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    require(reused.is_none(), "op id reused")?;

    let (answer, max_end_utc) = mutate_sync_op(&tx, &g, kind, body, now)?;
    let ack = json!({
        "peer": authenticated_peer,
        "epoch": g.epoch,
        "revision": g.revision,
        "seq": seq,
        "op_id": op_id,
        "digest": d,
        "result": answer,
        "origin": "backfill",
    });
    let ack_raw = canonical_json(&ack)?;
    tx.execute(
        "INSERT INTO sync_receipts (peer_id, epoch, seq, op_id, digest, result_json, committed_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![authenticated_peer, g.epoch, seq, op_id, d, ack_raw, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "UPDATE sync_grants SET cursor = ?1, updated_at_utc_ms = ?2 WHERE peer_id = ?3",
        params![seq, now.max(0), authenticated_peer],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "INSERT INTO device_sync_status (device_id, last_collected_utc_ms, last_synced_utc_ms, updated_at_utc_ms)
         VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT(device_id) DO UPDATE SET
           last_collected_utc_ms = COALESCE(MAX(last_collected_utc_ms, excluded.last_collected_utc_ms), excluded.last_collected_utc_ms, last_collected_utc_ms),
           last_synced_utc_ms = excluded.last_synced_utc_ms,
           updated_at_utc_ms = excluded.updated_at_utc_ms",
        params![authenticated_peer, max_end_utc, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(ack)
}

fn mutate_sync_op(
    tx: &Connection,
    grant: &SyncGrant,
    kind: &str,
    body: &Value,
    now: i64,
) -> Result<(String, Option<i64>)> {
    let b = body.as_object().ok_or_else(|| Rejected::new("bad body"))?;
    let gid = b
        .get("generation_id")
        .and_then(Value::as_str)
        .filter(|s| valid_uid(s))
        .ok_or_else(|| Rejected::new("generation id"))?;

    if kind == "open" {
        let req_keys: BTreeSet<&str> = [
            "generation_id",
            "anchor_utc_ms",
            "clock_basis",
            "boot_key",
            "session_key",
        ]
        .into_iter()
        .collect();
        let act_keys: BTreeSet<&str> = b.keys().map(String::as_str).collect();
        require(act_keys == req_keys, "bad open")?;
        let anchor = integer(
            b.get("anchor_utc_ms"),
            (now - MAX_HISTORY_MS).max(0),
            now + MAX_FUTURE_MS,
        )
        .ok_or_else(|| Rejected::new("anchor outside import window"))?;
        let clock_basis = b
            .get("clock_basis")
            .and_then(Value::as_str)
            .filter(|s| matches!(*s, "monotonic" | "reported_utc"))
            .ok_or_else(|| Rejected::new("clock basis"))?;
        let boot_key = b
            .get("boot_key")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or_else(|| Rejected::new("bad generation metadata"))?;
        let session_key = b
            .get("session_key")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or_else(|| Rejected::new("bad generation metadata"))?;
        tx.execute(
            "INSERT INTO generations (generation_id, stream_id, boot_key, session_key, clock_basis, anchor_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![gid, grant.stream_id, boot_key, session_key, clock_basis, anchor],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(("opened".to_string(), None));
    }

    let gen_row: Option<(i64, i64, i64)> = tx
        .query_row(
            "SELECT anchor_utc_ms, covered_until_offset_ms, last_sequence
             FROM generations
             WHERE generation_id = ?1 AND stream_id = ?2 AND closed_offset_ms IS NULL",
            params![gid, grant.stream_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((anchor_utc_ms, covered_until, last_seq)) = gen_row else {
        return Err(Rejected::new("foreign/closed generation"));
    };

    if kind == "close" {
        let req_keys: BTreeSet<&str> = ["generation_id", "reason", "final_offset_ms"]
            .into_iter()
            .collect();
        let act_keys: BTreeSet<&str> = b.keys().map(String::as_str).collect();
        require(act_keys == req_keys, "bad close")?;
        let reason = b
            .get("reason")
            .and_then(Value::as_str)
            .filter(|s| {
                matches!(
                    *s,
                    "normal"
                        | "restart"
                        | "gap"
                        | "privacy"
                        | "clock_jump"
                        | "lock"
                        | "suspend"
                        | "pause"
                        | "disconnect"
                )
            })
            .ok_or_else(|| Rejected::new("bad close"))?;
        let final_off = integer(b.get("final_offset_ms"), 0, (1_i64 << 53) - 1)
            .ok_or_else(|| Rejected::new("unknown tail must be explicit"))?;
        require(final_off == covered_until, "unknown tail must be explicit")?;
        tx.execute(
            "UPDATE generations SET closed_offset_ms = ?1, close_reason = ?2
             WHERE generation_id = ?3",
            params![final_off, reason, gid],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(("closed".to_string(), None));
    }

    require(kind == "batch", "bad batch")?;
    let req_keys: BTreeSet<&str> = ["generation_id", "sequence", "batch_id", "spans"]
        .into_iter()
        .collect();
    let act_keys: BTreeSet<&str> = b.keys().map(String::as_str).collect();
    require(act_keys == req_keys, "bad batch")?;

    let batch_id = b
        .get("batch_id")
        .and_then(Value::as_str)
        .filter(|s| valid_uid(s))
        .ok_or_else(|| Rejected::new("batch identity/sequence"))?;
    let sequence = integer(b.get("sequence"), 1, (1_i64 << 53) - 1)
        .ok_or_else(|| Rejected::new("batch identity/sequence"))?;
    require(sequence == last_seq + 1, "batch identity/sequence")?;

    let spans = b
        .get("spans")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty() && arr.len() <= MAX_BATCH)
        .ok_or_else(|| Rejected::new("batch length"))?;

    let mut end = covered_until;
    let span_keys: BTreeSet<&str> = ["start", "end", "coverage", "subject", "reason"]
        .into_iter()
        .collect();
    for f in spans {
        let obj = f.as_object().ok_or_else(|| Rejected::new("bad span"))?;
        let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        require(keys == span_keys, "bad span")?;
        let a = integer(obj.get("start"), 0, (1_i64 << 53) - 1)
            .ok_or_else(|| Rejected::new("span gap/range/future"))?;
        let z = integer(obj.get("end"), 0, (1_i64 << 53) - 1)
            .ok_or_else(|| Rejected::new("span gap/range/future"))?;
        require(
            a == end && a < z && anchor_utc_ms + z <= now + MAX_FUTURE_MS,
            "span gap/range/future",
        )?;
        let cov = obj
            .get("coverage")
            .and_then(Value::as_str)
            .ok_or_else(|| Rejected::new("gap data not allowed"))?;
        let subject = match obj.get("subject") {
            Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            _ => return Err(Rejected::new("gap data not allowed")),
        };
        let reason = match obj.get("reason") {
            Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            _ => return Err(Rejected::new("gap data not allowed")),
        };

        let state: Option<&str> = if cov == "observed" {
            let subj = subject.ok_or_else(|| Rejected::new("bad observed subject"))?;
            require(
                subj.starts_with("pkg:")
                    && subj.len() > 4
                    && subj.len() <= 256
                    && subj
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':'))
                    && reason.is_none(),
                "bad observed subject",
            )?;
            Some("foreground")
        } else {
            require(
                matches!(cov, "unknown" | "unavailable" | "redacted")
                    && subject.is_none()
                    && reason.is_some_and(|r| {
                        matches!(
                            r,
                            "missing"
                                | "permission"
                                | "privacy"
                                | "clock"
                                | "retention"
                                | "ambiguous"
                                | "offline_loss"
                        )
                    }),
                "gap data not allowed",
            )?;
            None
        };

        tx.execute(
            "INSERT INTO intervals
             (stream_id, generation_id, start_offset_ms, end_offset_ms, start_utc_ms, end_utc_ms, coverage, state_key, subject_key, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                grant.stream_id,
                gid,
                a,
                z,
                anchor_utc_ms + a,
                anchor_utc_ms + z,
                cov,
                state,
                subject,
                reason
            ],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        end = z;
    }

    let batch_digest_hex = digest(body)?;
    let batch_digest_bytes =
        hex::decode(batch_digest_hex).map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "INSERT INTO ingest_receipts (generation_id, sequence, batch_id, payload_digest, received_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![gid, sequence, batch_id, batch_digest_bytes, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(("committed".to_string(), Some(anchor_utc_ms + end)))
}

pub fn coverage_on(conn: &Connection, peer: &str) -> Result<Vec<CoverageRow>> {
    let mut stmt = conn
        .prepare(
            "SELECT i.coverage, i.state_key, i.subject_key, i.reason, i.start_utc_ms, i.end_utc_ms
             FROM intervals i
             JOIN streams s ON s.stream_id = i.stream_id
             WHERE s.device_id = ?1
             ORDER BY i.start_utc_ms",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    let rows = stmt
        .query_map(params![peer], |r| {
            Ok(CoverageRow {
                coverage: r.get(0)?,
                state_key: r.get(1)?,
                subject_key: r.get(2)?,
                reason: r.get(3)?,
                start_utc_ms: r.get(4)?,
                end_utc_ms: r.get(5)?,
            })
        })
        .map_err(|e| Rejected::new(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(rows)
}

pub fn list_devices_on(conn: &Connection) -> Result<Vec<PairedDeviceInfo>> {
    let mut stmt = conn
        .prepare(
            "SELECT g.peer_id, d.label, g.epoch, g.revision, g.active, g.scopes_json, g.cursor,
                    g.cert_fingerprint, s.last_collected_utc_ms, s.last_synced_utc_ms,
                    s.last_live_utc_ms, COALESCE(s.phone_actual, 'unavailable'),
                    COALESCE(s.phone_confirmed_fresh, 0)
             FROM sync_grants g
             JOIN devices d ON d.device_id = g.peer_id
             LEFT JOIN device_sync_status s ON s.device_id = g.peer_id
             ORDER BY d.enrolled_utc_ms ASC",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            let pid_str: String = r.get(0)?;
            let scopes_raw: String = r.get(5)?;
            let scopes: Vec<String> = serde_json::from_str(&scopes_raw).unwrap_or_default();
            Ok(PairedDeviceInfo {
                peer_id: Uuid::parse_str(&pid_str).unwrap_or_else(|_| Uuid::nil()),
                label: r.get(1)?,
                epoch: r.get(2)?,
                revision: r.get::<_, i64>(3)? as u64,
                active: r.get::<_, i64>(4)? != 0,
                scopes,
                cursor: r.get::<_, i64>(6)? as u64,
                cert_fingerprint: r.get(7)?,
                last_collected_utc_ms: r.get(8)?,
                last_synced_utc_ms: r.get(9)?,
                last_live_utc_ms: r.get(10)?,
                phone_actual: r.get(11)?,
                phone_confirmed_fresh: r.get::<_, i64>(12)? != 0,
            })
        })
        .map_err(|e| Rejected::new(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(rows)
}

pub fn update_device_live_status_on(
    conn: &mut Connection,
    peer_id: &str,
    phone_actual: &str,
    confirmed_fresh: bool,
    now: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO device_sync_status (device_id, last_live_utc_ms, phone_actual, phone_confirmed_fresh, updated_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?2)
         ON CONFLICT(device_id) DO UPDATE SET
           last_live_utc_ms = excluded.last_live_utc_ms,
           phone_actual = excluded.phone_actual,
           phone_confirmed_fresh = excluded.phone_confirmed_fresh,
           updated_at_utc_ms = excluded.updated_at_utc_ms",
        params![peer_id, now.max(0), phone_actual, i64::from(confirmed_fresh)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(())
}

pub fn active_peer_registry_on(
    conn: &Connection,
) -> Result<BTreeMap<String, (String, Vec<String>)>> {
    let mut stmt = conn
        .prepare(
            "SELECT peer_id, scopes_json, cert_fingerprint
             FROM sync_grants
             WHERE active = 1 AND cert_fingerprint IS NOT NULL",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    let mut map = BTreeMap::new();
    let rows = stmt
        .query_map([], |r| {
            let pid: String = r.get(0)?;
            let scopes_raw: String = r.get(1)?;
            let fp: String = r.get(2)?;
            let scopes: Vec<String> = serde_json::from_str(&scopes_raw).unwrap_or_default();
            Ok((fp, (pid, scopes)))
        })
        .map_err(|e| Rejected::new(e.to_string()))?;
    for r in rows {
        let (fp, entry) = r.map_err(|e| Rejected::new(e.to_string()))?;
        map.insert(fp, entry);
    }
    Ok(map)
}

pub fn create_invite_on(
    conn: &mut Connection,
    now: i64,
    server_fingerprint: Option<&str>,
) -> Result<PairingInviteInfo> {
    let token = random_hex(32)?;
    let inv = Uuid::new_v4().hyphenated().to_string();
    let sec_digest = hex::encode(Sha256::digest(token.as_bytes()));
    let expires = now + 120_000;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "INSERT INTO pairing_invites (invite_id, secret_digest, expires_utc_ms, attempts, state, csr_fingerprint, scopes_json, created_at_utc_ms)
         VALUES (?1, ?2, ?3, 0, 'open', NULL, NULL, ?4)",
        params![inv, sec_digest, expires, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(PairingInviteInfo {
        invite_id: inv,
        token: Some(token),
        server_fingerprint: server_fingerprint.map(str::to_string),
        expires_utc_ms: expires,
        attempts: 0,
        state: "open".to_string(),
        csr_fingerprint: None,
        scopes: vec![],
    })
}

pub fn claim_invite_on(
    conn: &mut Connection,
    inv: &str,
    token: &str,
    csr_fp: &str,
    scopes: &[String],
    now: i64,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let row: Option<(Option<String>, i64, i64, String)> = tx
        .query_row(
            "SELECT secret_digest, expires_utc_ms, attempts, state
             FROM pairing_invites WHERE invite_id = ?1",
            params![inv],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((sec_digest_opt, expires, attempts, state)) = row else {
        return Ok(false);
    };
    if state != "open" || now >= expires || attempts >= 5 {
        return Ok(false);
    }

    let token_ok = sec_digest_opt.is_some_and(|sd| {
        token.len() == 64 && ct_eq_hex(&hex::encode(Sha256::digest(token.as_bytes())), &sd)
    });
    let fp_ok = csr_fp.len() == 64 && csr_fp.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let scopes_ok =
        !scopes.is_empty() && scopes.iter().all(|s| PAIRING_SCOPES.contains(&s.as_str()));

    if !(token_ok && fp_ok && scopes_ok) {
        tx.execute(
            "UPDATE pairing_invites SET attempts = attempts + 1 WHERE invite_id = ?1",
            params![inv],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(false);
    }

    let mut dedup: Vec<String> = scopes.to_vec();
    dedup.sort();
    dedup.dedup();
    let scopes_json = serde_json::to_string(&dedup).map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "UPDATE pairing_invites
         SET state = 'pending', secret_digest = NULL, csr_fingerprint = ?1, scopes_json = ?2
         WHERE invite_id = ?3",
        params![csr_fp, scopes_json, inv],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(true)
}

pub fn approve_invite_on(
    conn: &mut Connection,
    inv: &str,
    csr_fp: &str,
    selected: &[String],
    now: i64,
) -> Result<Vec<String>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let row: Option<(String, i64, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT state, expires_utc_ms, csr_fingerprint, scopes_json
             FROM pairing_invites WHERE invite_id = ?1",
            params![inv],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((state, expires, row_fp, scopes_raw)) = row else {
        return Err(Rejected::new("expired or unconfirmed"));
    };
    require(
        state == "pending" && now < expires && row_fp.as_deref() == Some(csr_fp),
        "expired or unconfirmed",
    )?;
    let requested: BTreeSet<String> = scopes_raw
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let sel_set: BTreeSet<String> = selected.iter().cloned().collect();
    require(
        !selected.is_empty() && sel_set.is_subset(&requested),
        "scope escalation",
    )?;
    tx.execute(
        "UPDATE pairing_invites SET state = 'consumed' WHERE invite_id = ?1",
        params![inv],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(sel_set.into_iter().collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimedInvite {
    pub invite_id: String,
    pub csr_fingerprint: String,
    pub poll_secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedEnrollment {
    pub peer_id: String,
    pub epoch: String,
    pub revision: i64,
    pub issued_cert_fingerprint: String,
    pub issued_cert_pem: String,
    pub approved_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InvitePollStatus {
    Pending,
    Approved {
        peer_id: String,
        epoch: String,
        revision: i64,
        scopes: Vec<String>,
        client_cert_pem: String,
        issued_cert_fingerprint: String,
    },
    Rejected {
        reason: String,
    },
}

/// Real enrollment claim: validates one-time invite token, attempt/TTL caps,
/// requested scopes, and PKCS#10 CSR proof-of-possession signature.
/// Atomically transitions invite from `open` -> `pending` and issues a one-time
/// `poll_secret` bound to `(invite_id, csr_fingerprint)` for status pickup.
pub fn claim_invite_with_csr_on(
    conn: &mut Connection,
    inv: &str,
    token: &str,
    csr_pem: &str,
    scopes: &[String],
    now: i64,
) -> Result<Option<ClaimedInvite>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let row: Option<(Option<String>, i64, i64, String)> = tx
        .query_row(
            "SELECT secret_digest, expires_utc_ms, attempts, state
             FROM pairing_invites WHERE invite_id = ?1",
            params![inv],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((sec_digest_opt, expires, attempts, state)) = row else {
        return Ok(None);
    };
    if state != "open" || now >= expires || attempts >= 5 {
        return Ok(None);
    }

    let token_ok = sec_digest_opt.is_some_and(|sd| {
        token.len() == 64 && ct_eq_hex(&hex::encode(Sha256::digest(token.as_bytes())), &sd)
    });
    let scopes_ok =
        !scopes.is_empty() && scopes.iter().all(|s| PAIRING_SCOPES.contains(&s.as_str()));
    let csr_parsed = crate::pki::parse_and_verify_csr_pem(csr_pem).ok();

    let (token_and_scopes_ok, csr_fp) = match (token_ok && scopes_ok, csr_parsed) {
        (true, Some((_der, fp))) => (true, fp),
        _ => (false, String::new()),
    };

    if !token_and_scopes_ok {
        tx.execute(
            "UPDATE pairing_invites SET attempts = attempts + 1 WHERE invite_id = ?1",
            params![inv],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(None);
    }

    let poll_secret = random_hex(32)?;
    let poll_digest = hex::encode(Sha256::digest(poll_secret.as_bytes()));
    let mut dedup: Vec<String> = scopes.to_vec();
    dedup.sort();
    dedup.dedup();
    let scopes_json = serde_json::to_string(&dedup).map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "UPDATE pairing_invites
         SET state = 'pending', secret_digest = ?1, csr_fingerprint = ?2, csr_pem = ?3, scopes_json = ?4
         WHERE invite_id = ?5",
        params![poll_digest, csr_fp, csr_pem, scopes_json, inv],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(Some(ClaimedInvite {
        invite_id: inv.to_string(),
        csr_fingerprint: csr_fp,
        poll_secret,
    }))
}

/// Real owner approval: signs the claimed PKCS#10 CSR with the local LifeOS CA,
/// computes the actual issued X.509 certificate SHA-256 fingerprint, atomically
/// enrolls the peer with that issued cert fingerprint (never the CSR fingerprint),
/// and stages one-time cert delivery on `pairing_invites`.
pub fn approve_and_issue_invite_on(
    conn: &mut Connection,
    ca: &crate::pki::CertAuthority,
    inv: &str,
    csr_fp: &str,
    selected: &[String],
    label: &str,
    now: i64,
) -> Result<IssuedEnrollment> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    #[allow(clippy::type_complexity)]
    let row: Option<(String, i64, Option<String>, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT state, expires_utc_ms, csr_fingerprint, scopes_json, csr_pem
             FROM pairing_invites WHERE invite_id = ?1",
            params![inv],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((state, expires, row_fp, scopes_raw, csr_pem_opt)) = row else {
        return Err(Rejected::new("expired or unconfirmed"));
    };
    require(
        state == "pending" && now < expires && row_fp.as_deref() == Some(csr_fp),
        "expired or unconfirmed",
    )?;
    let requested: BTreeSet<String> = scopes_raw
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let sel_set: BTreeSet<String> = selected.iter().cloned().collect();
    require(
        !selected.is_empty() && sel_set.is_subset(&requested),
        "scope escalation",
    )?;
    let csr_pem = csr_pem_opt.ok_or_else(|| Rejected::new("missing claimed csr_pem"))?;
    let (csr_der, verified_csr_fp) = crate::pki::parse_and_verify_csr_pem(&csr_pem)
        .map_err(|e| Rejected::new(format!("csr verify failed: {e}")))?;
    require(verified_csr_fp == csr_fp, "csr fingerprint mismatch")?;

    let (_cert_der, issued_cert_pem, issued_cert_fp) = ca
        .sign_csr_der(&csr_der)
        .map_err(|e| Rejected::new(format!("csr sign failed: {e}")))?;

    let approved_scopes: Vec<String> = sel_set.into_iter().collect();
    let scopes_json =
        serde_json::to_string(&approved_scopes).map_err(|e| Rejected::new(e.to_string()))?;
    let allow_usage = approved_scopes.iter().any(|s| s == "usage:write");

    let peer_id = Uuid::new_v4().hyphenated().to_string();
    let epoch = Uuid::new_v4().hyphenated().to_string();
    let rev: i64 = 1;

    tx.execute(
        "INSERT INTO devices (device_id, platform, label, enrolled_utc_ms, enabled)
         VALUES (?1, 'android', ?2, ?3, 1)",
        params![peer_id, label, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    let stream_key = format!("android:{epoch}");
    tx.execute(
        "INSERT INTO streams (device_id, stream_key, kind) VALUES (?1, ?2, 'android_app')",
        params![peer_id, stream_key],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    let stream_id = tx.last_insert_rowid();

    tx.execute(
        "INSERT INTO sync_grants (peer_id, epoch, revision, active, usage_allowed, scopes_json, cert_fingerprint, stream_id, cursor, updated_at_utc_ms)
         VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, 0, ?8)",
        params![
            peer_id,
            epoch,
            rev,
            i64::from(allow_usage),
            scopes_json,
            issued_cert_fp,
            stream_id,
            now.max(0)
        ],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    tx.execute(
        "INSERT OR REPLACE INTO device_sync_status (device_id, phone_actual, phone_confirmed_fresh, updated_at_utc_ms)
         VALUES (?1, 'unavailable', 0, ?2)",
        params![peer_id, now.max(0)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    tx.execute(
        "UPDATE pairing_invites
         SET state = 'consumed',
             scopes_json = ?1,
             issued_cert_pem = ?2,
             issued_cert_fingerprint = ?3,
             assigned_peer_id = ?4,
             assigned_epoch = ?5,
             assigned_revision = ?6
         WHERE invite_id = ?7",
        params![
            scopes_json,
            issued_cert_pem,
            issued_cert_fp,
            peer_id,
            epoch,
            rev,
            inv
        ],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;

    Ok(IssuedEnrollment {
        peer_id,
        epoch,
        revision: rev,
        issued_cert_fingerprint: issued_cert_fp,
        issued_cert_pem,
        approved_scopes,
    })
}

/// Phone polls `/v1/pair/status` with `(invite_id, poll_secret, csr_fingerprint)`.
/// Once owner approves, returns the signed client certificate PEM **once** and
/// clears the staged certificate and poll secret from `pairing_invites`.
pub fn poll_invite_status_on(
    conn: &mut Connection,
    inv: &str,
    poll_secret: &str,
    csr_fp: &str,
    now: i64,
) -> Result<InvitePollStatus> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    #[allow(clippy::type_complexity)]
    let row: Option<(
        Option<String>,
        i64,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
    )> = tx
        .query_row(
            "SELECT secret_digest, expires_utc_ms, state, csr_fingerprint, scopes_json,
                    issued_cert_pem, issued_cert_fingerprint, assigned_peer_id, assigned_epoch, assigned_revision
             FROM pairing_invites WHERE invite_id = ?1",
            params![inv],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((
        sec_digest_opt,
        expires,
        state,
        row_fp,
        scopes_raw,
        cert_pem_opt,
        cert_fp_opt,
        peer_opt,
        epoch_opt,
        rev_opt,
    )) = row
    else {
        return Ok(InvitePollStatus::Rejected {
            reason: "unknown_invite".to_string(),
        });
    };

    let secret_ok = sec_digest_opt.is_some_and(|sd| {
        poll_secret.len() == 64
            && ct_eq_hex(&hex::encode(Sha256::digest(poll_secret.as_bytes())), &sd)
    });
    if !secret_ok || row_fp.as_deref() != Some(csr_fp) {
        return Ok(InvitePollStatus::Rejected {
            reason: "unauthorized".to_string(),
        });
    }

    if state == "pending" {
        if now >= expires {
            return Ok(InvitePollStatus::Rejected {
                reason: "expired".to_string(),
            });
        }
        return Ok(InvitePollStatus::Pending);
    }

    if state == "consumed"
        && let (Some(cert_pem), Some(cert_fp), Some(peer_id), Some(epoch), Some(revision)) =
            (cert_pem_opt, cert_fp_opt, peer_opt, epoch_opt, rev_opt)
    {
        let scopes: Vec<String> = scopes_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default();
        // One-time delivery: wipe staged certificate and poll secret immediately
        tx.execute(
            "UPDATE pairing_invites SET issued_cert_pem = NULL, secret_digest = NULL WHERE invite_id = ?1",
            params![inv],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(InvitePollStatus::Approved {
            peer_id,
            epoch,
            revision,
            scopes,
            client_cert_pem: cert_pem,
            issued_cert_fingerprint: cert_fp,
        });
    }

    Ok(InvitePollStatus::Rejected {
        reason: "unavailable".to_string(),
    })
}

pub fn has_active_enrollment_invites_on(conn: &Connection, now: i64) -> Result<bool> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pairing_invites
             WHERE (state IN ('open', 'pending') AND expires_utc_ms > ?1)
                OR (state = 'consumed' AND issued_cert_pem IS NOT NULL)",
            params![now],
            |r| r.get(0),
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(count > 0)
}

pub fn cancel_invite_on(conn: &mut Connection, inv: &str) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "UPDATE pairing_invites SET state = 'cancelled', secret_digest = NULL
         WHERE invite_id = ?1 AND state != 'consumed'",
        params![inv],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))
}

pub fn list_invites_on(
    conn: &Connection,
    server_fingerprint: Option<&str>,
) -> Result<Vec<PairingInviteInfo>> {
    let mut stmt = conn
        .prepare(
            "SELECT invite_id, expires_utc_ms, attempts, state, csr_fingerprint, scopes_json
             FROM pairing_invites ORDER BY created_at_utc_ms DESC, invite_id ASC",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            let scopes_raw: Option<String> = r.get(5)?;
            let scopes = scopes_raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default();
            Ok(PairingInviteInfo {
                invite_id: r.get(0)?,
                token: None,
                server_fingerprint: server_fingerprint.map(str::to_string),
                expires_utc_ms: r.get(1)?,
                attempts: r.get::<_, i64>(2)? as u32,
                state: r.get(3)?,
                csr_fingerprint: r.get(4)?,
                scopes,
            })
        })
        .map_err(|e| Rejected::new(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(rows)
}

fn ct_eq_hex(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub struct SyncCore {
    conn: Connection,
}

impl SyncCore {
    pub fn open_in_memory() -> Result<Self> {
        let mut storage =
            lifeos_storage::Storage::open_in_memory().map_err(|e| Rejected::new(e.to_string()))?;
        ensure_sync_schema(storage.connection_mut())?;
        // Use dedicated in-memory connection initialized with storage migrations by reusing file/connection?
        // Instead, keep standalone schema check on Connection::open_in_memory for isolated SyncCore tests.
        drop(storage);
        Self::from_fresh_conn(
            Connection::open_in_memory().map_err(|e| Rejected::new(e.to_string()))?,
        )
    }

    pub fn open_file(path: &Path) -> Result<Self> {
        let storage =
            lifeos_storage::Storage::open(path).map_err(|e| Rejected::new(e.to_string()))?;
        drop(storage);
        let conn = Connection::open(path).map_err(|e| Rejected::new(e.to_string()))?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        ensure_sync_schema(&conn)?;
        Ok(Self { conn })
    }

    fn from_fresh_conn(conn: Connection) -> Result<Self> {
        conn.execute_batch(include_str!(
            "../../lifeos-storage/migrations/001_initial.sql"
        ))
        .map_err(|e| Rejected::new(e.to_string()))?;
        conn.execute_batch(include_str!(
            "../../lifeos-storage/migrations/002_v1_plans_and_rules.sql"
        ))
        .map_err(|e| Rejected::new(e.to_string()))?;
        conn.execute_batch(include_str!(
            "../../lifeos-storage/migrations/003_v2_sync_and_automation.sql"
        ))
        .map_err(|e| Rejected::new(e.to_string()))?;
        ensure_sync_schema(&conn)?;
        Ok(Self { conn })
    }

    pub fn enroll(&mut self, peer: &str, now: i64, allow_usage: bool) -> Result<(String, i64)> {
        enroll_on(
            &mut self.conn,
            peer,
            "Synthetic phone",
            now,
            allow_usage,
            None,
            None,
        )
    }

    pub fn grant(&self, peer: &str) -> Result<SyncGrant> {
        grant_on(&self.conn, peer)
    }

    pub fn revoke(&mut self, peer: &str, purge: bool) -> Result<()> {
        let _ = revoke_on(&mut self.conn, peer, purge, 0)?;
        Ok(())
    }

    pub fn ingest(&mut self, authenticated_peer: &str, op: &Value, now: i64) -> Result<Value> {
        ingest_op_on(&mut self.conn, authenticated_peer, op, now)
    }

    pub fn coverage(&self, peer: &str) -> Result<Vec<CoverageRow>> {
        coverage_on(&self.conn, peer)
    }
}

pub struct PhoneSpool {
    conn: Connection,
    max_ops: i64,
    max_bytes: usize,
}

impl PhoneSpool {
    pub fn open_in_memory(
        peer: &str,
        epoch: &str,
        revision: i64,
        max_ops: i64,
        max_bytes: usize,
    ) -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| Rejected::new(e.to_string()))?;
        Self::init(conn, peer, epoch, revision, max_ops, max_bytes)
    }

    pub fn open_file(
        peer: &str,
        epoch: &str,
        revision: i64,
        path: &Path,
        max_ops: i64,
        max_bytes: usize,
    ) -> Result<Self> {
        let conn = Connection::open(path).map_err(|e| Rejected::new(e.to_string()))?;
        Self::init(conn, peer, epoch, revision, max_ops, max_bytes)
    }

    fn init(
        conn: Connection,
        peer: &str,
        epoch: &str,
        revision: i64,
        max_ops: i64,
        max_bytes: usize,
    ) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS local_state (
                 id INTEGER PRIMARY KEY CHECK(id = 1),
                 peer TEXT NOT NULL,
                 epoch TEXT NOT NULL,
                 revision INTEGER NOT NULL,
                 next_seq INTEGER NOT NULL,
                 acked INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS queue (
                 seq INTEGER PRIMARY KEY,
                 op_id TEXT UNIQUE NOT NULL,
                 digest TEXT NOT NULL,
                 body BLOB NOT NULL
             ) STRICT;",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;

        let tx = conn
            .unchecked_transaction()
            .map_err(|e| Rejected::new(e.to_string()))?;
        tx.execute(
            "INSERT OR IGNORE INTO local_state VALUES (1, ?1, ?2, ?3, 1, 0)",
            params![peer, epoch, revision],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        let (sp, se, sr): (String, String, i64) = tx
            .query_row(
                "SELECT peer, epoch, revision FROM local_state WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        require(
            sp == peer && se == epoch && sr == revision,
            "spool identity mismatch; use new enrolled spool",
        )?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        Ok(Self {
            conn,
            max_ops,
            max_bytes,
        })
    }

    pub fn next_seq(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT next_seq FROM local_state WHERE id = 1", [], |r| {
                r.get(0)
            })
            .map_err(|e| Rejected::new(e.to_string()))
    }

    pub fn add(&mut self, kind: &str, body: &Value) -> Result<Value> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| Rejected::new(e.to_string()))?;
        let (peer, epoch, rev, next_seq): (String, String, i64, i64) = tx
            .query_row(
                "SELECT peer, epoch, revision, next_seq FROM local_state WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        let op = json!({
            "version": 1,
            "peer": peer,
            "epoch": epoch,
            "revision": rev,
            "seq": next_seq,
            "op_id": Uuid::new_v4().hyphenated().to_string(),
            "kind": kind,
            "body": body,
        });
        let raw = canonical_json(&op)?;
        let (count, sum_bytes): (i64, i64) = tx
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(length(body)), 0) FROM queue",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        require(
            raw.len() <= MAX_FRAME
                && count < self.max_ops
                && (sum_bytes as usize) + raw.len() <= self.max_bytes,
            "spool full: retain old data, stop and record explicit gap when capacity returns",
        )?;
        let d = digest(&op)?;
        tx.execute(
            "INSERT INTO queue (seq, op_id, digest, body) VALUES (?1, ?2, ?3, ?4)",
            params![next_seq, op["op_id"].as_str().unwrap(), d, raw.as_bytes()],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.execute(
            "UPDATE local_state SET next_seq = next_seq + 1 WHERE id = 1",
            [],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        Ok(op)
    }

    pub fn head(&self) -> Result<Option<Value>> {
        let row: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT body FROM queue ORDER BY seq LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| Rejected::new(e.to_string()))?;
        match row {
            None => Ok(None),
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| Rejected::new(e.to_string())),
        }
    }

    pub fn ack(&mut self, receipt: &Value) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| Rejected::new(e.to_string()))?;
        let (peer, epoch, rev, acked): (String, String, i64, i64) = tx
            .query_row(
                "SELECT peer, epoch, revision, acked FROM local_state WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        require(
            receipt.get("peer").and_then(Value::as_str) == Some(peer.as_str())
                && receipt.get("epoch").and_then(Value::as_str) == Some(epoch.as_str())
                && receipt.get("revision").and_then(Value::as_i64) == Some(rev),
            "ack wrong peer/epoch/revision",
        )?;
        let seq = integer(receipt.get("seq"), 1, (1_i64 << 53) - 1)
            .ok_or_else(|| Rejected::new("bad ack sequence"))?;
        if seq <= acked {
            tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
            return Ok(false);
        }
        let head_row: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT seq, op_id, digest FROM queue ORDER BY seq LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| Rejected::new(e.to_string()))?;
        let Some((qseq, qop, qdig)) = head_row else {
            return Err(Rejected::new("ack mismatch"));
        };
        let res_str = receipt.get("result").and_then(Value::as_str);
        require(
            qseq == seq
                && seq == acked + 1
                && receipt.get("op_id").and_then(Value::as_str) == Some(qop.as_str())
                && receipt.get("digest").and_then(Value::as_str) == Some(qdig.as_str())
                && matches!(res_str, Some("opened" | "committed" | "closed")),
            "ack mismatch",
        )?;
        tx.execute("DELETE FROM queue WHERE seq = ?1", params![seq])
            .map_err(|e| Rejected::new(e.to_string()))?;
        tx.execute(
            "UPDATE local_state SET acked = ?1 WHERE id = 1",
            params![seq],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        Ok(true)
    }

    pub fn count(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM queue", [], |r| r.get(0))
            .map_err(|e| Rejected::new(e.to_string()))
    }
}

pub struct PairingGate {
    conn: Connection,
}

impl PairingGate {
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| Rejected::new(e.to_string()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS pairing_invites (
                invite_id TEXT PRIMARY KEY NOT NULL,
                secret_digest TEXT,
                expires_utc_ms INTEGER NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                state TEXT NOT NULL,
                csr_fingerprint TEXT,
                scopes_json TEXT,
                created_at_utc_ms INTEGER NOT NULL DEFAULT 0
            ) STRICT;",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        Ok(Self { conn })
    }

    pub fn create(&mut self, now: i64) -> Result<(String, String)> {
        let info = create_invite_on(&mut self.conn, now, None)?;
        Ok((info.invite_id, info.token.unwrap_or_default()))
    }

    pub fn claim(
        &mut self,
        inv: &str,
        token: &str,
        csr_fp: &str,
        scopes: &[String],
        now: i64,
    ) -> Result<bool> {
        claim_invite_on(&mut self.conn, inv, token, csr_fp, scopes, now)
    }

    pub fn approve(
        &mut self,
        inv: &str,
        csr_fp: &str,
        selected: &[String],
        now: i64,
    ) -> Result<Vec<String>> {
        approve_invite_on(&mut self.conn, inv, csr_fp, selected, now)
    }

    pub fn cancel(&mut self, inv: &str) -> Result<()> {
        cancel_invite_on(&mut self.conn, inv)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseEntry {
    pub session: String,
    pub revision: i64,
    pub until: i64,
}

pub struct LeaseGate {
    pub peer: String,
    pub epoch: String,
    pub grant: i64,
    pub enabled: bool,
    pub armed: bool,
    pub lease: Option<LeaseEntry>,
    polls: BTreeMap<String, i64>,
    closed: BTreeSet<String>,
    highest_revision: i64,
    receipts: BTreeMap<String, (String, String)>,
}

impl LeaseGate {
    pub fn new(peer: String, epoch: String, revision: i64) -> Self {
        Self {
            peer,
            epoch,
            grant: revision,
            enabled: true,
            armed: true,
            lease: None,
            polls: BTreeMap::new(),
            closed: BTreeSet::new(),
            highest_revision: 0,
            receipts: BTreeMap::new(),
        }
    }

    pub fn poll(&mut self, mono: i64) -> Result<String> {
        require(self.enabled && mono >= 0, "not enabled")?;
        self.polls
            .retain(|_, &mut t| mono >= t && mono - t <= MAX_POLL_MS);
        require(self.polls.len() < 8, "too many polls")?;
        let nonce = random_hex(16)?;
        self.polls.insert(nonce.clone(), mono);
        Ok(nonce)
    }

    pub fn active(&mut self, mono: i64) -> bool {
        if let Some(ref lease) = self.lease
            && mono >= lease.until
        {
            self.closed.insert(lease.session.clone());
            self.lease = None;
        }
        self.lease.is_some()
    }

    pub fn stop(&mut self) {
        self.armed = false;
        if let Some(lease) = self.lease.take() {
            self.closed.insert(lease.session);
        }
        self.polls.clear();
    }

    pub fn arm(&mut self) -> Result<()> {
        require(self.enabled, "revoked")?;
        self.armed = true;
        Ok(())
    }

    pub fn reboot(&mut self) {
        self.stop();
    }

    pub fn revoke(&mut self) {
        self.enabled = false;
        self.stop();
    }

    pub fn apply(&mut self, cmd: &Value, mono: i64) -> Result<String> {
        self.active(mono);
        let obj = cmd
            .as_object()
            .ok_or_else(|| Rejected::new("bad command"))?;
        require(
            self.enabled
                && obj.get("peer").and_then(Value::as_str) == Some(self.peer.as_str())
                && obj.get("epoch").and_then(Value::as_str) == Some(self.epoch.as_str())
                && obj.get("grant").and_then(Value::as_i64) == Some(self.grant),
            "wrong device/grant",
        )?;
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| valid_uid(s))
            .ok_or_else(|| Rejected::new("bad command"))?;
        let sess = obj
            .get("session")
            .and_then(Value::as_str)
            .filter(|s| valid_uid(s))
            .ok_or_else(|| Rejected::new("bad command"))?;
        let rev = integer(obj.get("revision"), 1, (1_i64 << 53) - 1)
            .ok_or_else(|| Rejected::new("bad command"))?;
        let action = obj
            .get("action")
            .and_then(Value::as_str)
            .filter(|a| matches!(*a, "apply" | "release"))
            .ok_or_else(|| Rejected::new("bad command"))?;

        let nonce = obj
            .get("nonce")
            .and_then(Value::as_str)
            .ok_or_else(|| Rejected::new("stale/unknown poll"))?;
        let sent = self
            .polls
            .remove(nonce)
            .ok_or_else(|| Rejected::new("stale/unknown poll"))?;
        require(
            mono >= 0 && 0 <= mono - sent && mono - sent <= MAX_POLL_MS,
            "stale/unknown poll",
        )?;

        let mut stripped = obj.clone();
        stripped.remove("nonce");
        stripped.remove("remaining_ms");
        let d = digest(&Value::Object(stripped))?;

        if let Some((old_d, old_res)) = self.receipts.get(id) {
            require(old_d == &d, "command conflict")?;
            return Ok(old_res.clone());
        }

        let result = if action == "release" {
            self.closed.insert(sess.to_string());
            if self.lease.as_ref().is_some_and(|l| l.session == sess) {
                self.lease = None;
            }
            self.highest_revision = self.highest_revision.max(rev);
            "released".to_string()
        } else if !self.armed || self.closed.contains(sess) || rev < self.highest_revision {
            "stale".to_string()
        } else if self.lease.as_ref().is_some_and(|l| l.session != sess) {
            "conflict".to_string()
        } else {
            let rem = integer(obj.get("remaining_ms"), 1, MAX_LEASE_MS)
                .ok_or_else(|| Rejected::new("bad TTL"))?;
            let usable = rem - (mono - sent);
            if usable <= 0 {
                "expired".to_string()
            } else {
                self.lease = Some(LeaseEntry {
                    session: sess.to_string(),
                    revision: rev,
                    until: mono + usable,
                });
                self.highest_revision = rev;
                "applied".to_string()
            }
        };

        self.receipts.insert(id.to_string(), (d, result.clone()));
        Ok(result)
    }
}
