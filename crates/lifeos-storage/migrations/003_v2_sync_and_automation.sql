-- LifeOS V2 migration (M6-M8): mTLS sync grants/receipts, pairing invites,
-- cross-device status, automation outbox & consent state.
PRAGMA foreign_keys = ON;
BEGIN IMMEDIATE;

CREATE TABLE IF NOT EXISTS sync_grants (
    peer_id TEXT PRIMARY KEY NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
    epoch TEXT NOT NULL CHECK(length(epoch) BETWEEN 1 AND 128),
    revision INTEGER NOT NULL CHECK(revision >= 1),
    active INTEGER NOT NULL CHECK(active IN (0, 1)),
    usage_allowed INTEGER NOT NULL CHECK(usage_allowed IN (0, 1)),
    scopes_json TEXT NOT NULL CHECK(json_valid(scopes_json) AND json_type(scopes_json) = 'array'),
    cert_fingerprint TEXT CHECK(cert_fingerprint IS NULL OR length(cert_fingerprint) = 64),
    stream_id INTEGER NOT NULL REFERENCES streams(stream_id) ON DELETE CASCADE,
    cursor INTEGER NOT NULL DEFAULT 0 CHECK(cursor >= 0),
    updated_at_utc_ms INTEGER NOT NULL CHECK(updated_at_utc_ms >= 0)
) STRICT;

CREATE TABLE IF NOT EXISTS sync_receipts (
    peer_id TEXT NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
    epoch TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq >= 1),
    op_id TEXT NOT NULL UNIQUE CHECK(length(op_id) = 36),
    digest TEXT NOT NULL CHECK(length(digest) = 64),
    result_json TEXT NOT NULL CHECK(json_valid(result_json)),
    committed_at_utc_ms INTEGER NOT NULL CHECK(committed_at_utc_ms >= 0),
    PRIMARY KEY (peer_id, epoch, seq)
) STRICT;

CREATE TABLE IF NOT EXISTS pairing_invites (
    invite_id TEXT PRIMARY KEY NOT NULL CHECK(length(invite_id) = 36),
    secret_digest TEXT CHECK(secret_digest IS NULL OR length(secret_digest) = 64),
    expires_utc_ms INTEGER NOT NULL CHECK(expires_utc_ms >= 0),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts >= 0),
    state TEXT NOT NULL CHECK(state IN ('open', 'pending', 'consumed', 'cancelled')),
    csr_fingerprint TEXT CHECK(csr_fingerprint IS NULL OR length(csr_fingerprint) = 64),
    scopes_json TEXT CHECK(scopes_json IS NULL OR (json_valid(scopes_json) AND json_type(scopes_json) = 'array')),
    created_at_utc_ms INTEGER NOT NULL CHECK(created_at_utc_ms >= 0)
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
    phone_confirmed_fresh INTEGER NOT NULL DEFAULT 0 CHECK(phone_confirmed_fresh IN (0, 1)),
    updated_at_utc_ms INTEGER NOT NULL CHECK(updated_at_utc_ms >= 0)
) STRICT;

CREATE TABLE IF NOT EXISTS automation_state (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    consent INTEGER NOT NULL DEFAULT 0 CHECK(consent IN (0, 1)),
    policy_generation INTEGER NOT NULL DEFAULT 0 CHECK(policy_generation >= 0),
    focus_session TEXT,
    focus_revision INTEGER NOT NULL DEFAULT 0 CHECK(focus_revision >= 0),
    last_notice INTEGER,
    notice_count INTEGER NOT NULL DEFAULT 0 CHECK(notice_count >= 0),
    halted INTEGER NOT NULL DEFAULT 0 CHECK(halted IN (0, 1)),
    lecture_id TEXT,
    focus_until INTEGER,
    focus_control_feature_enabled INTEGER NOT NULL DEFAULT 0 CHECK(focus_control_feature_enabled IN (0, 1))
) STRICT;

INSERT OR IGNORE INTO automation_state (
    id, consent, policy_generation, focus_session, focus_revision,
    last_notice, notice_count, halted, lecture_id, focus_until, focus_control_feature_enabled
) VALUES (1, 0, 0, NULL, 0, NULL, 0, 0, NULL, NULL, 0);

CREATE TABLE IF NOT EXISTS automation_event_receipts (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT UNIQUE NOT NULL,
    digest TEXT NOT NULL CHECK(length(digest) = 64),
    result TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL CHECK(created_at_utc_ms >= 0)
) STRICT;

CREATE TABLE IF NOT EXISTS automation_closed_sessions (
    session_id TEXT PRIMARY KEY NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS automation_outbox (
    id TEXT PRIMARY KEY NOT NULL CHECK(length(id) = 64),
    event_id TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('focus.apply', 'focus.release', 'notification.show')),
    session_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision >= 0),
    generation INTEGER NOT NULL CHECK(generation >= 0),
    expires INTEGER NOT NULL,
    status TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts >= 0),
    next_attempt INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS automation_rules (
    revision INTEGER PRIMARY KEY CHECK(revision >= 1),
    rules_json TEXT NOT NULL CHECK(json_valid(rules_json)),
    updated_at_utc_ms INTEGER NOT NULL CHECK(updated_at_utc_ms >= 0)
) STRICT;

PRAGMA user_version = 3;
COMMIT;
