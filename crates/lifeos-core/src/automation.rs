use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const LEASE_TTL_SECS: i64 = 120;
pub const MAX_EVENT_AGE_SECS: i64 = 30;
pub const NOTICE_COOLDOWN_SECS: i64 = 600;
pub const MAX_OUTBOX_TRIES: i64 = 3;
pub const NOTICE_CAP_PER_SESSION: i64 = 3;

const ALLOWED_ACTIONS: &[&str] = &["focus.apply", "focus.release", "notification.show"];
const ALLOWED_TRIGGERS: &[&str] = &[
    "lecture.playing",
    "lecture.paused",
    "lecture.ended",
    "context.off_plan",
    "context.cleared",
    "focus.start",
    "focus.stop",
    "automation.revoke",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected(pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

impl Rejected {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

pub type Result<T> = std::result::Result<T, Rejected>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationState {
    pub consent: bool,
    pub policy_generation: i64,
    pub focus_session: Option<String>,
    pub focus_revision: i64,
    pub last_notice: Option<i64>,
    pub notice_count: i64,
    pub halted: bool,
    pub lecture_id: Option<String>,
    pub focus_until: Option<i64>,
    pub focus_control_feature_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxCommand {
    pub id: String,
    pub event_id: String,
    pub action: String,
    pub session_id: String,
    pub revision: i64,
    pub generation: i64,
    pub expires: i64,
    pub status: String,
    pub attempts: i64,
    pub next_attempt: i64,
    pub lease_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRow {
    pub id: String,
    pub event_id: String,
    pub action: String,
    pub session_id: String,
    pub revision: i64,
    pub generation: i64,
    pub expires: i64,
    pub status: String,
    pub attempts: i64,
    pub next_attempt: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiverState {
    pub highest_revision: i64,
    pub session_id: Option<String>,
    pub lease_until: Option<i64>,
    pub notices: i64,
    pub applies: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationDryRunReport {
    pub would_fire: bool,
    pub reason: String,
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRule {
    pub id: String,
    pub trigger: String,
    pub action: String,
    pub require_high_confidence: bool,
    pub min_sustained_seconds: i64,
    pub cooldown_seconds: i64,
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRuleConfig {
    pub version: u64,
    pub enabled: bool,
    pub quiet_hours: Vec<(u8, u8)>,
    pub daily_notice_cap: u32,
    pub rules: Vec<AutomationRule>,
}

impl AutomationRuleConfig {
    pub fn starter() -> Self {
        Self {
            version: 1,
            enabled: false,
            quiet_hours: vec![(23, 7)],
            daily_notice_cap: 6,
            rules: vec![
                AutomationRule {
                    id: "gentle-off-plan-nudge".to_string(),
                    trigger: "context.off_plan".to_string(),
                    action: "notification.show".to_string(),
                    require_high_confidence: true,
                    min_sustained_seconds: 30,
                    cooldown_seconds: NOTICE_COOLDOWN_SECS,
                    priority: 50,
                },
                AutomationRule {
                    id: "explicit-focus-lease".to_string(),
                    trigger: "focus.start".to_string(),
                    action: "focus.apply".to_string(),
                    require_high_confidence: false,
                    min_sustained_seconds: 0,
                    cooldown_seconds: 0,
                    priority: 100,
                },
                AutomationRule {
                    id: "linked-lecture-end-release".to_string(),
                    trigger: "lecture.ended".to_string(),
                    action: "focus.release".to_string(),
                    require_high_confidence: false,
                    min_sustained_seconds: 0,
                    cooldown_seconds: 0,
                    priority: 100,
                },
            ],
        }
    }

    pub fn validate(&self) -> Result<()> {
        let mut seen = BTreeSet::new();
        for rule in &self.rules {
            if rule.id.trim().is_empty() || !seen.insert(rule.id.as_str()) {
                return Err(Rejected::new("duplicate or empty rule id"));
            }
            if !ALLOWED_TRIGGERS.contains(&rule.trigger.as_str()) {
                return Err(Rejected::new(format!(
                    "disallowed trigger '{}'",
                    rule.trigger
                )));
            }
            if !ALLOWED_ACTIONS.contains(&rule.action.as_str()) {
                return Err(Rejected::new(format!(
                    "disallowed action '{}'",
                    rule.action
                )));
            }
            if rule.trigger.contains("score") || rule.action.contains("score") {
                return Err(Rejected::new("score-based enforcement is prohibited"));
            }
            if rule.min_sustained_seconds < 0 || rule.cooldown_seconds < 0 {
                return Err(Rejected::new("negative rule timings are invalid"));
            }
        }
        for &(start_h, end_h) in &self.quiet_hours {
            if start_h > 23 || end_h > 23 {
                return Err(Rejected::new("quiet hour out of 0..=23 range"));
            }
        }
        Ok(())
    }
}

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

pub fn ident(parts: &[Value]) -> Result<String> {
    let encoded = canonical_json(&Value::Array(parts.to_vec()))?;
    let digest = Sha256::digest(encoded.as_bytes());
    Ok(hex::encode(digest))
}

fn ident_value(value: &Value) -> Result<String> {
    let encoded = canonical_json(value)?;
    let digest = Sha256::digest(encoded.as_bytes());
    Ok(hex::encode(digest))
}

fn allowed_event_types_for(peer: &str) -> &'static [&'static str] {
    match peer {
        "student" => &["lecture.playing", "lecture.paused", "lecture.ended"],
        "context" => &["context.off_plan", "context.cleared"],
        "user" => &["focus.start", "focus.stop", "automation.revoke"],
        _ => &[],
    }
}

fn ensure_automation_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS automation_state (
            id INTEGER PRIMARY KEY CHECK(id = 1),
            consent INTEGER NOT NULL DEFAULT 0,
            policy_generation INTEGER NOT NULL DEFAULT 0,
            focus_session TEXT,
            focus_revision INTEGER NOT NULL DEFAULT 0,
            last_notice INTEGER,
            notice_count INTEGER NOT NULL DEFAULT 0,
            halted INTEGER NOT NULL DEFAULT 0,
            lecture_id TEXT,
            focus_until INTEGER,
            focus_control_feature_enabled INTEGER NOT NULL DEFAULT 0
        ) STRICT;
        INSERT OR IGNORE INTO automation_state (
            id, consent, policy_generation, focus_session, focus_revision,
            last_notice, notice_count, halted, lecture_id, focus_until, focus_control_feature_enabled
        ) VALUES (1, 0, 0, NULL, 0, NULL, 0, 0, NULL, NULL, 0);
        CREATE TABLE IF NOT EXISTS automation_event_receipts (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            event_id TEXT UNIQUE NOT NULL,
            digest TEXT NOT NULL,
            result TEXT NOT NULL,
            created_at_utc_ms INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE IF NOT EXISTS automation_closed_sessions (
            session_id TEXT PRIMARY KEY NOT NULL
        ) STRICT;
        CREATE TABLE IF NOT EXISTS automation_outbox (
            id TEXT PRIMARY KEY NOT NULL,
            event_id TEXT NOT NULL,
            action TEXT NOT NULL,
            session_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            generation INTEGER NOT NULL,
            expires INTEGER NOT NULL,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_attempt INTEGER NOT NULL,
            target TEXT NOT NULL DEFAULT 'phone',
            target_peer_id TEXT
        ) STRICT;
        CREATE TABLE IF NOT EXISTS focus_poll_nonces (
            nonce TEXT PRIMARY KEY NOT NULL,
            peer_id TEXT NOT NULL,
            command_id TEXT,
            issued_utc_ms INTEGER NOT NULL,
            expires_utc_ms INTEGER NOT NULL
        ) STRICT;",
    )
    .map_err(|e| Rejected::new(e.to_string()))
}

pub fn state_on(conn: &Connection) -> Result<AutomationState> {
    conn.query_row(
        "SELECT consent, policy_generation, focus_session, focus_revision,
                last_notice, notice_count, halted, lecture_id, focus_until,
                focus_control_feature_enabled
         FROM automation_state WHERE id = 1",
        [],
        |r| {
            Ok(AutomationState {
                consent: r.get::<_, i64>(0)? != 0,
                policy_generation: r.get(1)?,
                focus_session: r.get(2)?,
                focus_revision: r.get(3)?,
                last_notice: r.get(4)?,
                notice_count: r.get(5)?,
                halted: r.get::<_, i64>(6)? != 0,
                lecture_id: r.get(7)?,
                focus_until: r.get(8)?,
                focus_control_feature_enabled: r.get::<_, i64>(9)? != 0,
            })
        },
    )
    .map_err(|e| Rejected::new(e.to_string()))
}

pub fn consent_on(conn: &mut Connection) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    tx.execute(
        "UPDATE automation_state
         SET consent = 1, halted = 0, policy_generation = policy_generation + 1
         WHERE id = 1 AND consent = 0",
        [],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))
}

pub fn set_focus_control_feature_on(conn: &mut Connection, enabled: bool) -> Result<()> {
    conn.execute(
        "UPDATE automation_state SET focus_control_feature_enabled = ?1 WHERE id = 1",
        params![i64::from(enabled)],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(())
}

fn enqueue_tx(
    conn: &Connection,
    ev: &str,
    action: &str,
    session: &str,
    now: i64,
    mut lifetime: i64,
) -> Result<String> {
    let s = state_on(conn)?;
    if action != "focus.release" {
        let until = s
            .focus_until
            .ok_or_else(|| Rejected::new("missing focus_until"))?;
        lifetime = lifetime.min(until - now);
    }
    let target = if action == "notification.show" {
        "local_tray"
    } else {
        "phone"
    };
    let key = ident(&[
        json!("policy-v1"),
        json!(s.policy_generation),
        json!(ev),
        json!(action),
        json!("owned-phone"),
        json!(session),
        json!(s.focus_revision),
    ])?;
    conn.execute(
        "INSERT OR IGNORE INTO automation_outbox
         (id, event_id, action, session_id, revision, generation, expires, status, attempts, next_attempt, target)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', 0, ?8, ?9)",
        params![
            key,
            ev,
            action,
            session,
            s.focus_revision,
            s.policy_generation,
            now + lifetime,
            now,
            target
        ],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(key)
}

fn close_tx(conn: &Connection, ev: &str, session: Option<&str>, now: i64) -> Result<bool> {
    let s = state_on(conn)?;
    let Some(sess) = session else {
        return Ok(false);
    };
    if sess.is_empty() || s.focus_session.as_deref() != Some(sess) {
        return Ok(false);
    }
    conn.execute(
        "INSERT OR IGNORE INTO automation_closed_sessions (session_id) VALUES (?1)",
        params![sess],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    conn.execute(
        "UPDATE automation_state
         SET focus_session = NULL, focus_revision = focus_revision + 1,
             lecture_id = NULL, focus_until = NULL
         WHERE id = 1",
        [],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    conn.execute(
        "UPDATE automation_outbox
         SET status = 'cancelled'
         WHERE session_id = ?1 AND action != 'focus.release'
           AND status IN ('pending', 'inflight')",
        params![sess],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    enqueue_tx(conn, ev, "focus.release", sess, now, LEASE_TTL_SECS)?;
    Ok(true)
}

fn tick_tx(conn: &Connection, now: i64) -> Result<()> {
    let s = state_on(conn)?;
    if let (Some(sess), Some(until)) = (s.focus_session, s.focus_until)
        && now >= until
    {
        let ev = format!("deadline:{sess}");
        let _ = close_tx(conn, &ev, Some(&sess), now)?;
    }
    Ok(())
}

pub fn tick_on(conn: &mut Connection, now: i64) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    tick_tx(&tx, now)?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))
}

pub fn ingest_on(conn: &mut Connection, peer: &str, event: &Value, now: i64) -> Result<String> {
    let obj = event
        .as_object()
        .ok_or_else(|| Rejected::new("schema or source scope"))?;
    let expected_keys: BTreeSet<&str> = ["id", "type", "source", "time", "origin", "data"]
        .into_iter()
        .collect();
    let actual_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual_keys != expected_keys {
        return Err(Rejected::new("schema or source scope"));
    }

    let ev_type = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| Rejected::new("schema or source scope"))?;
    let ev_source = obj
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| Rejected::new("schema or source scope"))?;
    if ev_source != peer || !allowed_event_types_for(peer).contains(&ev_type) {
        return Err(Rejected::new("schema or source scope"));
    }

    let origin = obj
        .get("origin")
        .and_then(Value::as_str)
        .ok_or_else(|| Rejected::new("invalid origin"))?;
    if !matches!(origin, "live" | "replay" | "backfill" | "reclass") {
        return Err(Rejected::new("invalid origin"));
    }

    let time_val = obj
        .get("time")
        .and_then(Value::as_i64)
        .ok_or_else(|| Rejected::new("bad clock"))?;
    if time_val > now + 2 {
        return Err(Rejected::new("bad clock"));
    }

    let eid = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Rejected::new("bad envelope"))?;
    let data = obj
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| Rejected::new("bad envelope"))?;

    let digest = ident_value(event)?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    tick_tx(&tx, now)?;

    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT digest, result FROM automation_event_receipts WHERE event_id = ?1",
            params![eid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    if let Some((old_digest, old_result)) = existing {
        if old_digest != digest {
            return Err(Rejected::new("event id conflict"));
        }
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(old_result);
    }

    let result = evaluate_tx(&tx, eid, ev_type, time_val, origin, data, now)?;
    tx.execute(
        "INSERT INTO automation_event_receipts (event_id, digest, result, created_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![eid, digest, result, now.max(0) * 1000],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(result)
}

fn evaluate_tx(
    conn: &Connection,
    eid: &str,
    ev_type: &str,
    ev_time: i64,
    origin: &str,
    data: &Map<String, Value>,
    now: i64,
) -> Result<String> {
    if origin != "live"
        || (now - ev_time > MAX_EVENT_AGE_SECS
            && !matches!(ev_type, "focus.stop" | "automation.revoke"))
    {
        return Ok("historical".to_string());
    }

    let s = state_on(conn)?;
    let session = data.get("session").and_then(Value::as_str);

    if ev_type == "automation.revoke" {
        conn.execute(
            "UPDATE automation_state
             SET consent = 0, halted = 1, policy_generation = policy_generation + 1
             WHERE id = 1",
            [],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        let _ = close_tx(conn, eid, s.focus_session.as_deref(), now)?;
        return Ok("revoked".to_string());
    }

    if ev_type == "focus.stop" {
        return Ok(if close_tx(conn, eid, session, now)? {
            "stopped"
        } else {
            "no matching session"
        }
        .to_string());
    }

    if !s.consent || s.halted {
        return Ok("disabled".to_string());
    }

    if ev_type == "focus.start" {
        let Some(sess) = session.filter(|v| !v.is_empty()) else {
            return Err(Rejected::new("session required"));
        };
        if s.focus_session.as_deref() == Some(sess) {
            return Ok("already active".to_string());
        }
        if s.focus_session.is_some() {
            return Ok("busy".to_string());
        }
        let closed: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM automation_closed_sessions WHERE session_id = ?1",
                params![sess],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| Rejected::new(e.to_string()))?;
        if closed.is_some() {
            return Ok("closed session".to_string());
        }

        let duration = match data.get("duration") {
            None => 1500,
            Some(v) => v
                .as_i64()
                .ok_or_else(|| Rejected::new("invalid duration/lecture"))?,
        };
        let lecture: Option<&str> = match data.get("lecture_id") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_str()
                    .ok_or_else(|| Rejected::new("invalid duration/lecture"))?,
            ),
        };
        if !(1..=14_400).contains(&duration) {
            return Err(Rejected::new("invalid duration/lecture"));
        }

        conn.execute(
            "UPDATE automation_state
             SET focus_session = ?1, focus_revision = focus_revision + 1,
                 last_notice = NULL, notice_count = 0, lecture_id = ?2, focus_until = ?3
             WHERE id = 1",
            params![sess, lecture, now + duration],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        enqueue_tx(conn, eid, "focus.apply", sess, now, LEASE_TTL_SECS)?;
        return Ok("started".to_string());
    }

    if ev_type == "lecture.ended"
        && data.get("verified").and_then(Value::as_bool) == Some(true)
        && s.lecture_id.is_some()
        && data.get("lecture_id").and_then(Value::as_str) == s.lecture_id.as_deref()
    {
        return Ok(if close_tx(conn, eid, session, now)? {
            "stopped"
        } else {
            "no matching session"
        }
        .to_string());
    }

    if ev_type == "context.cleared"
        && session.is_some()
        && session == s.focus_session.as_deref()
        && let Some(sess) = session
    {
        conn.execute(
            "UPDATE automation_outbox
             SET status = 'cancelled'
             WHERE session_id = ?1 AND action = 'notification.show'
               AND status IN ('pending', 'inflight')",
            params![sess],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        return Ok("context cleared".to_string());
    }

    if ev_type == "context.off_plan" {
        let Some(sess) = session.filter(|v| Some(*v) == s.focus_session.as_deref()) else {
            return Ok("no matching session".to_string());
        };
        let high_conf = data.get("confidence").and_then(Value::as_str) == Some("high");
        let not_private = data.get("private").and_then(Value::as_bool) == Some(false);
        let not_conflict = data.get("conflict").and_then(Value::as_bool) == Some(false);
        let not_quiet = data.get("quiet").and_then(Value::as_bool) == Some(false);
        if !high_conf || !not_private || !not_conflict || !not_quiet {
            conn.execute(
                "UPDATE automation_outbox
                 SET status = 'cancelled'
                 WHERE session_id = ?1 AND action = 'notification.show'
                   AND status IN ('pending', 'inflight')",
                params![sess],
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
            return Ok("insufficient evidence or quiet".to_string());
        }
        let age = data.get("sustained_seconds").and_then(Value::as_i64);
        if age.is_none_or(|v| v < 30) {
            return Ok("not sustained".to_string());
        }
        if s.notice_count >= NOTICE_CAP_PER_SESSION
            || s.last_notice
                .is_some_and(|last| now - last < NOTICE_COOLDOWN_SECS)
        {
            return Ok("cooldown or cap".to_string());
        }
        conn.execute(
            "UPDATE automation_state
             SET last_notice = ?1, notice_count = notice_count + 1
             WHERE id = 1",
            params![now],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        enqueue_tx(conn, eid, "notification.show", sess, now, 30)?;
        return Ok("notified".to_string());
    }

    Ok("observed".to_string())
}

pub fn renew_on(conn: &mut Connection, now: i64, nonce: &str) -> Result<Option<String>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    tick_tx(&tx, now)?;
    let s = state_on(&tx)?;
    let Some(sess) = s.focus_session else {
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(None);
    };
    if !s.consent || s.halted {
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(None);
    }
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM automation_outbox
             WHERE session_id = ?1 AND action = 'focus.apply'
               AND status IN ('pending', 'inflight')",
            params![sess],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    if let Some(id) = existing {
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(Some(id));
    }
    let key = enqueue_tx(
        &tx,
        &format!("renew:{nonce}"),
        "focus.apply",
        &sess,
        now,
        LEASE_TTL_SECS,
    )?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(Some(key))
}

pub fn pending_on(conn: &mut Connection, now: i64) -> Result<Option<OutboxCommand>> {
    pending_filtered_on(conn, None, now)
}

/// Target-partitioned outbox dequeue: filters by `target` (`"local_tray"` vs `"phone"`)
/// **before** selecting or mutating any row so local notifications and remote phone polls
/// can never steal or consume each other's commands.
pub fn pending_for_target_on(
    conn: &mut Connection,
    target: &str,
    now: i64,
) -> Result<Option<OutboxCommand>> {
    pending_filtered_on(conn, Some(target), now)
}

fn pending_filtered_on(
    conn: &mut Connection,
    target_filter: Option<&str>,
    now: i64,
) -> Result<Option<OutboxCommand>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let res = pending_filtered_tx(&tx, target_filter, now)?;
    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(res)
}

fn pending_filtered_tx(
    tx: &Connection,
    target_filter: Option<&str>,
    now: i64,
) -> Result<Option<OutboxCommand>> {
    tick_tx(tx, now)?;

    let rows: Vec<OutboxRow> = if let Some(target) = target_filter {
        let mut stmt = tx
            .prepare(
                "SELECT id, event_id, action, session_id, revision, generation,
                        expires, status, attempts, next_attempt
                 FROM automation_outbox
                 WHERE status IN ('pending', 'inflight') AND target = ?1
                 ORDER BY CASE action WHEN 'focus.release' THEN 0 ELSE 1 END, rowid",
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        stmt.query_map(params![target], |r| {
            Ok(OutboxRow {
                id: r.get(0)?,
                event_id: r.get(1)?,
                action: r.get(2)?,
                session_id: r.get(3)?,
                revision: r.get(4)?,
                generation: r.get(5)?,
                expires: r.get(6)?,
                status: r.get(7)?,
                attempts: r.get(8)?,
                next_attempt: r.get(9)?,
            })
        })
        .map_err(|e| Rejected::new(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Rejected::new(e.to_string()))?
    } else {
        let mut stmt = tx
            .prepare(
                "SELECT id, event_id, action, session_id, revision, generation,
                        expires, status, attempts, next_attempt
                 FROM automation_outbox
                 WHERE status IN ('pending', 'inflight')
                 ORDER BY CASE action WHEN 'focus.release' THEN 0 ELSE 1 END, rowid",
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        stmt.query_map([], |r| {
            Ok(OutboxRow {
                id: r.get(0)?,
                event_id: r.get(1)?,
                action: r.get(2)?,
                session_id: r.get(3)?,
                revision: r.get(4)?,
                generation: r.get(5)?,
                expires: r.get(6)?,
                status: r.get(7)?,
                attempts: r.get(8)?,
                next_attempt: r.get(9)?,
            })
        })
        .map_err(|e| Rejected::new(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Rejected::new(e.to_string()))?
    };

    for r in rows {
        let s = state_on(tx)?;
        if now >= r.expires {
            tx.execute(
                "UPDATE automation_outbox SET status = 'expired' WHERE id = ?1",
                params![r.id],
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
            continue;
        }
        if r.action != "focus.release"
            && (!s.consent
                || s.halted
                || r.generation != s.policy_generation
                || s.focus_session.as_deref() != Some(r.session_id.as_str())
                || r.revision != s.focus_revision)
        {
            tx.execute(
                "UPDATE automation_outbox SET status = 'cancelled' WHERE id = ?1",
                params![r.id],
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
            continue;
        }
        if r.attempts >= MAX_OUTBOX_TRIES {
            if now >= r.next_attempt {
                tx.execute(
                    "UPDATE automation_outbox SET status = 'uncertain' WHERE id = ?1",
                    params![r.id],
                )
                .map_err(|e| Rejected::new(e.to_string()))?;
            }
            continue;
        }
        if now < r.next_attempt {
            continue;
        }
        let backoff = (1_i64 << ((r.attempts + 1).min(5) as u32)).min(30);
        tx.execute(
            "UPDATE automation_outbox
             SET status = 'inflight', attempts = attempts + 1, next_attempt = ?1
             WHERE id = ?2",
            params![now + backoff, r.id],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        let lease_seconds = LEASE_TTL_SECS.min(r.expires - now).max(0);
        let cmd = OutboxCommand {
            id: r.id,
            event_id: r.event_id,
            action: r.action,
            session_id: r.session_id,
            revision: r.revision,
            generation: r.generation,
            expires: r.expires,
            status: r.status,
            attempts: r.attempts,
            next_attempt: r.next_attempt,
            lease_seconds,
        };
        return Ok(Some(cmd));
    }

    Ok(None)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundFocusCommand {
    pub id: String,
    pub event_id: String,
    pub action: String,
    pub session_id: String,
    pub peer_id: String,
    pub grant_epoch: String,
    pub grant_revision: i64,
    pub focus_revision: i64,
    pub policy_generation: i64,
    pub nonce: String,
    pub lease_seconds: i64,
    pub remaining_session_seconds: i64,
    pub expires: i64,
}

fn valid_poll_nonce(nonce: &str) -> bool {
    (16..=128).contains(&nonce.len())
        && nonce
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// Production `/v1/focus/poll` handler core:
/// - Rejects missing/invalid/replayed single-use nonces via persistent `focus_poll_nonces`.
/// - Enforces `focus_control_feature_enabled` (OFF by default).
/// - Pulls ONLY `target = 'phone'` commands (never steals local tray notifications).
/// - Issues a fresh renewal command with a new ID when an active session continues past previous lease.
/// - Binds command to `(peer_id, grant_epoch, grant_revision, nonce, session_id, focus_revision, lease_seconds <= 120)`.
pub fn poll_focus_command_on(
    conn: &mut Connection,
    peer_id: &str,
    grant_epoch: &str,
    grant_revision: i64,
    nonce: &str,
    now_utc_ms: i64,
) -> Result<Option<BoundFocusCommand>> {
    if !valid_poll_nonce(nonce) {
        return Err(Rejected::new("invalid poll nonce"));
    }
    let now_sec = now_utc_ms / 1000;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;

    // Prune expired poll nonces (> 5 minutes old)
    tx.execute(
        "DELETE FROM focus_poll_nonces WHERE expires_utc_ms < ?1",
        params![now_utc_ms],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    // Reject replayed nonce
    let seen: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM focus_poll_nonces WHERE nonce = ?1",
            params![nonce],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    if seen.is_some() {
        return Err(Rejected::new("nonce replayed"));
    }

    tx.execute(
        "INSERT INTO focus_poll_nonces (nonce, peer_id, command_id, issued_utc_ms, expires_utc_ms)
         VALUES (?1, ?2, NULL, ?3, ?4)",
        params![
            nonce,
            peer_id,
            now_utc_ms.max(0),
            now_utc_ms.max(0) + 300_000
        ],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    tick_tx(&tx, now_sec)?;
    let s = state_on(&tx)?;
    if !s.focus_control_feature_enabled {
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(None);
    }

    let mut cmd_opt = pending_filtered_tx(&tx, Some("phone"), now_sec)?;

    // Automatic lease renewal with fresh command ID while active authorized session continues
    if cmd_opt.is_none()
        && s.consent
        && !s.halted
        && let (Some(sess), Some(until)) = (s.focus_session.as_deref(), s.focus_until)
        && until > now_sec
    {
        let _ = enqueue_tx(
            &tx,
            &format!("renew:{nonce}"),
            "focus.apply",
            sess,
            now_sec,
            LEASE_TTL_SECS,
        )?;
        cmd_opt = pending_filtered_tx(&tx, Some("phone"), now_sec)?;
    }

    let Some(cmd) = cmd_opt else {
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        return Ok(None);
    };

    tx.execute(
        "UPDATE focus_poll_nonces SET command_id = ?1 WHERE nonce = ?2",
        params![cmd.id, nonce],
    )
    .map_err(|e| Rejected::new(e.to_string()))?;

    let remaining_session = s.focus_until.map(|u| (u - now_sec).max(0)).unwrap_or(0);
    let lease_seconds = if cmd.action == "focus.release" {
        0
    } else {
        cmd.lease_seconds
            .min(LEASE_TTL_SECS)
            .min(remaining_session)
            .max(0)
    };

    tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
    Ok(Some(BoundFocusCommand {
        id: cmd.id,
        event_id: cmd.event_id,
        action: cmd.action,
        session_id: cmd.session_id,
        peer_id: peer_id.to_string(),
        grant_epoch: grant_epoch.to_string(),
        grant_revision,
        focus_revision: cmd.revision,
        policy_generation: cmd.generation,
        nonce: nonce.to_string(),
        lease_seconds,
        remaining_session_seconds: remaining_session,
        expires: cmd.expires,
    }))
}

/// Production `/v1/focus/ack` handler core verifying `(peer_id, command_id, nonce)` binding.
pub fn ack_focus_command_on(
    conn: &mut Connection,
    peer_id: &str,
    command_id: &str,
    nonce: &str,
    result: &str,
    now_utc_ms: i64,
) -> Result<()> {
    if !valid_poll_nonce(nonce) {
        return Err(Rejected::new("invalid ack nonce"));
    }
    let bound: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT peer_id, command_id FROM focus_poll_nonces WHERE nonce = ?1",
            params![nonce],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((bound_peer, bound_cmd)) = bound else {
        return Err(Rejected::new("unknown ack nonce"));
    };
    if bound_peer != peer_id || bound_cmd.as_deref() != Some(command_id) {
        return Err(Rejected::new("ack peer/command/nonce mismatch"));
    }
    ack_on(conn, command_id, result, now_utc_ms / 1000)
}

pub fn ack_on(conn: &mut Connection, key: &str, result: &str, now: i64) -> Result<()> {
    if !matches!(
        result,
        "applied" | "released" | "shown" | "rejected" | "expired" | "stale" | "manual_stop"
    ) {
        return Err(Rejected::new("invalid receipt"));
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Rejected::new(e.to_string()))?;
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT action, session_id, status FROM automation_outbox WHERE id = ?1",
            params![key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Rejected::new(e.to_string()))?;
    let Some((action, session_id, status)) = row else {
        return Err(Rejected::new("unknown command"));
    };
    if matches!(status.as_str(), "pending" | "inflight" | "uncertain") {
        let ack_status = format!("ack:{result}");
        tx.execute(
            "UPDATE automation_outbox SET status = ?1 WHERE id = ?2",
            params![ack_status, key],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        if action == "focus.apply" && matches!(result, "manual_stop" | "stale" | "rejected") {
            let ev = format!("receiver:{key}");
            let _ = close_tx(&tx, &ev, Some(&session_id), now)?;
        }
    }
    tx.commit().map_err(|e| Rejected::new(e.to_string()))
}

pub fn rows_on(conn: &Connection) -> Result<Vec<OutboxRow>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, event_id, action, session_id, revision, generation,
                    expires, status, attempts, next_attempt
             FROM automation_outbox ORDER BY rowid",
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(OutboxRow {
                id: r.get(0)?,
                event_id: r.get(1)?,
                action: r.get(2)?,
                session_id: r.get(3)?,
                revision: r.get(4)?,
                generation: r.get(5)?,
                expires: r.get(6)?,
                status: r.get(7)?,
                attempts: r.get(8)?,
                next_attempt: r.get(9)?,
            })
        })
        .map_err(|e| Rejected::new(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Rejected::new(e.to_string()))?;
    Ok(rows)
}

#[allow(clippy::too_many_arguments)]
pub fn dry_run_on(
    conn: &Connection,
    event_type: &str,
    session_id: Option<&str>,
    confidence: Option<&str>,
    sustained_seconds: Option<i64>,
    quiet: bool,
    private: bool,
    conflict: bool,
    now: i64,
) -> Result<AutomationDryRunReport> {
    let s = state_on(conn)?;
    if !ALLOWED_TRIGGERS.contains(&event_type) {
        return Ok(AutomationDryRunReport {
            would_fire: false,
            reason: "disallowed trigger".to_string(),
            actions: vec![],
        });
    }
    if !s.consent || s.halted {
        return Ok(AutomationDryRunReport {
            would_fire: false,
            reason: "disabled (consent off or halted)".to_string(),
            actions: vec![],
        });
    }
    match event_type {
        "focus.start" => {
            if session_id.is_none_or(str::is_empty) {
                return Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "session required".to_string(),
                    actions: vec![],
                });
            }
            if s.focus_session.is_some() {
                return Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "session already active".to_string(),
                    actions: vec![],
                });
            }
            let mut actions = vec!["session.start".to_string()];
            if s.focus_control_feature_enabled {
                actions.push("focus.apply".to_string());
            } else {
                actions.push("focus.apply (blocked: remote focus feature flag OFF)".to_string());
            }
            Ok(AutomationDryRunReport {
                would_fire: true,
                reason: "started".to_string(),
                actions,
            })
        }
        "focus.stop" => {
            if session_id.is_some() && session_id == s.focus_session.as_deref() {
                Ok(AutomationDryRunReport {
                    would_fire: true,
                    reason: "stopped".to_string(),
                    actions: vec!["focus.release".to_string()],
                })
            } else {
                Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "no matching session".to_string(),
                    actions: vec![],
                })
            }
        }
        "context.off_plan" => {
            if session_id.is_none() || session_id != s.focus_session.as_deref() {
                return Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "no matching session".to_string(),
                    actions: vec![],
                });
            }
            if confidence != Some("high") || private || conflict || quiet {
                return Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "insufficient evidence or quiet".to_string(),
                    actions: vec![],
                });
            }
            if sustained_seconds.is_none_or(|v| v < 30) {
                return Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "not sustained".to_string(),
                    actions: vec![],
                });
            }
            if s.notice_count >= NOTICE_CAP_PER_SESSION
                || s.last_notice
                    .is_some_and(|last| now - last < NOTICE_COOLDOWN_SECS)
            {
                return Ok(AutomationDryRunReport {
                    would_fire: false,
                    reason: "cooldown or cap".to_string(),
                    actions: vec![],
                });
            }
            Ok(AutomationDryRunReport {
                would_fire: true,
                reason: "notified".to_string(),
                actions: vec!["notification.show".to_string()],
            })
        }
        _ => Ok(AutomationDryRunReport {
            would_fire: false,
            reason: "observed".to_string(),
            actions: vec![],
        }),
    }
}

pub struct AutomationEngine {
    conn: Connection,
}

impl AutomationEngine {
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| Rejected::new(e.to_string()))?;
        ensure_automation_schema(&conn)?;
        Ok(Self { conn })
    }

    pub fn open_file(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).map_err(|e| Rejected::new(e.to_string()))?;
        ensure_automation_schema(&conn)?;
        Ok(Self { conn })
    }

    pub fn state(&self) -> Result<AutomationState> {
        state_on(&self.conn)
    }

    pub fn consent(&mut self) -> Result<()> {
        consent_on(&mut self.conn)
    }

    pub fn ingest(&mut self, peer: &str, event: &Value, now: i64) -> Result<String> {
        ingest_on(&mut self.conn, peer, event, now)
    }

    pub fn tick(&mut self, now: i64) -> Result<()> {
        tick_on(&mut self.conn, now)
    }

    pub fn renew(&mut self, now: i64, nonce: &str) -> Result<Option<String>> {
        renew_on(&mut self.conn, now, nonce)
    }

    pub fn pending(&mut self, now: i64) -> Result<Option<OutboxCommand>> {
        pending_on(&mut self.conn, now)
    }

    pub fn ack(&mut self, key: &str, result: &str, now: i64) -> Result<()> {
        ack_on(&mut self.conn, key, result, now)
    }

    pub fn rows(&self) -> Result<Vec<OutboxRow>> {
        rows_on(&self.conn)
    }

    pub fn set_focus_control_feature(&mut self, enabled: bool) -> Result<()> {
        set_focus_control_feature_on(&mut self.conn, enabled)
    }
}

pub struct SimulatedReceiver {
    conn: Connection,
}

impl SimulatedReceiver {
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| Rejected::new(e.to_string()))?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    pub fn open_file(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).map_err(|e| Rejected::new(e.to_string()))?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    fn init(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS receiver (
                id INTEGER PRIMARY KEY CHECK(id = 1),
                highest_revision INTEGER NOT NULL,
                session_id TEXT,
                lease_until INTEGER,
                notices INTEGER NOT NULL,
                applies INTEGER NOT NULL
            ) STRICT;
            INSERT OR IGNORE INTO receiver VALUES (1, 0, NULL, NULL, 0, 0);
            CREATE TABLE IF NOT EXISTS receipts (
                id TEXT PRIMARY KEY,
                digest TEXT NOT NULL,
                result TEXT NOT NULL
            ) STRICT;
            CREATE TABLE IF NOT EXISTS stops (
                session_id TEXT PRIMARY KEY
            ) STRICT;",
        )
        .map_err(|e| Rejected::new(e.to_string()))
    }

    pub fn state(&self) -> Result<ReceiverState> {
        self.conn
            .query_row(
                "SELECT highest_revision, session_id, lease_until, notices, applies
                 FROM receiver WHERE id = 1",
                [],
                |r| {
                    Ok(ReceiverState {
                        highest_revision: r.get(0)?,
                        session_id: r.get(1)?,
                        lease_until: r.get(2)?,
                        notices: r.get(3)?,
                        applies: r.get(4)?,
                    })
                },
            )
            .map_err(|e| Rejected::new(e.to_string()))
    }

    fn stop_tx(conn: &Connection, session: Option<&str>) -> Result<()> {
        let Some(sess) = session else {
            return Ok(());
        };
        if sess.is_empty() {
            return Ok(());
        }
        conn.execute(
            "INSERT OR IGNORE INTO stops (session_id) VALUES (?1)",
            params![sess],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        conn.execute(
            "UPDATE receiver SET session_id = NULL, lease_until = NULL
             WHERE id = 1 AND session_id = ?1",
            params![sess],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        Ok(())
    }

    pub fn tick(&mut self, now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| Rejected::new(e.to_string()))?;
        let s: (Option<String>, Option<i64>) = tx
            .query_row(
                "SELECT session_id, lease_until FROM receiver WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
        if let (Some(sess), Some(until)) = s
            && now >= until
        {
            Self::stop_tx(&tx, Some(&sess))?;
        }
        tx.commit().map_err(|e| Rejected::new(e.to_string()))
    }

    pub fn manual_stop(&mut self) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| Rejected::new(e.to_string()))?;
        let sess: Option<String> = tx
            .query_row("SELECT session_id FROM receiver WHERE id = 1", [], |r| {
                r.get(0)
            })
            .map_err(|e| Rejected::new(e.to_string()))?;
        Self::stop_tx(&tx, sess.as_deref())?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))
    }

    pub fn apply(&mut self, cmd: &OutboxCommand, now: i64) -> Result<String> {
        self.tick(now)?;
        let digest = ident(&[
            json!(cmd.id),
            json!(cmd.action),
            json!(cmd.session_id),
            json!(cmd.revision),
            json!(cmd.generation),
            json!(cmd.expires),
        ])?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| Rejected::new(e.to_string()))?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT digest, result FROM receipts WHERE id = ?1",
                params![cmd.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| Rejected::new(e.to_string()))?;
        if let Some((old_digest, old_result)) = existing {
            if old_digest != digest {
                return Err(Rejected::new("command id conflict"));
            }
            tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
            return Ok(old_result);
        }

        let result = Self::apply_tx(&tx, cmd, now)?;
        tx.execute(
            "INSERT INTO receipts (id, digest, result) VALUES (?1, ?2, ?3)",
            params![cmd.id, digest, result],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        tx.commit().map_err(|e| Rejected::new(e.to_string()))?;
        Ok(result)
    }

    fn apply_tx(conn: &Connection, cmd: &OutboxCommand, now: i64) -> Result<String> {
        if !ALLOWED_ACTIONS.contains(&cmd.action.as_str()) {
            return Ok("rejected".to_string());
        }
        if now >= cmd.expires {
            return Ok("expired".to_string());
        }
        let s: ReceiverState = conn
            .query_row(
                "SELECT highest_revision, session_id, lease_until, notices, applies
                 FROM receiver WHERE id = 1",
                [],
                |r| {
                    Ok(ReceiverState {
                        highest_revision: r.get(0)?,
                        session_id: r.get(1)?,
                        lease_until: r.get(2)?,
                        notices: r.get(3)?,
                        applies: r.get(4)?,
                    })
                },
            )
            .map_err(|e| Rejected::new(e.to_string()))?;

        if cmd.action == "focus.release" {
            Self::stop_tx(conn, Some(&cmd.session_id))?;
            conn.execute(
                "UPDATE receiver SET highest_revision = MAX(highest_revision, ?1) WHERE id = 1",
                params![cmd.revision],
            )
            .map_err(|e| Rejected::new(e.to_string()))?;
            return Ok("released".to_string());
        }

        let stopped: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM stops WHERE session_id = ?1",
                params![cmd.session_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| Rejected::new(e.to_string()))?;
        if stopped.is_some() {
            return Ok("manual_stop".to_string());
        }

        if cmd.revision < s.highest_revision {
            return Ok("stale".to_string());
        }

        if cmd.action == "notification.show" {
            conn.execute("UPDATE receiver SET notices = notices + 1 WHERE id = 1", [])
                .map_err(|e| Rejected::new(e.to_string()))?;
            return Ok("shown".to_string());
        }

        if s.session_id
            .as_deref()
            .is_some_and(|cur| cur != cmd.session_id)
        {
            return Ok("rejected".to_string());
        }

        let duration = LEASE_TTL_SECS.min(cmd.lease_seconds).min(cmd.expires - now);
        if duration <= 0 {
            return Ok("expired".to_string());
        }
        conn.execute(
            "UPDATE receiver
             SET highest_revision = ?1, session_id = ?2, lease_until = ?3, applies = applies + 1
             WHERE id = 1",
            params![cmd.revision, cmd.session_id, now + duration],
        )
        .map_err(|e| Rejected::new(e.to_string()))?;
        Ok("applied".to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotSync<T> {
    Resync { sequence: u64, snapshot: Option<T> },
    Delta { events: Vec<(u64, T)> },
}

#[derive(Debug, Clone)]
pub struct SnapshotRing<T: Clone> {
    capacity: usize,
    seq: u64,
    latest: Option<T>,
    ring: Vec<(u64, T)>,
}

impl<T: Clone> SnapshotRing<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            seq: 0,
            latest: None,
            ring: Vec::new(),
        }
    }

    pub fn publish(&mut self, snapshot: T) {
        self.seq += 1;
        self.latest = Some(snapshot.clone());
        self.ring.push((self.seq, snapshot));
        if self.ring.len() > self.capacity {
            let drain = self.ring.len() - self.capacity;
            self.ring.drain(..drain);
        }
    }

    pub fn since(&self, seq: u64) -> SnapshotSync<T> {
        if seq > self.seq
            || self
                .ring
                .first()
                .is_some_and(|(first, _)| seq < first.saturating_sub(1))
        {
            SnapshotSync::Resync {
                sequence: self.seq,
                snapshot: self.latest.clone(),
            }
        } else {
            SnapshotSync::Delta {
                events: self
                    .ring
                    .iter()
                    .filter(|(s, _)| *s > seq)
                    .cloned()
                    .collect(),
            }
        }
    }
}
