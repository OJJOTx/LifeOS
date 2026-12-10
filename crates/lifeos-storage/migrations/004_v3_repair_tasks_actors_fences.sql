-- LifeOS Migration 004: scoped IPC actors, durable external producer ingest,
-- deletion resurrection fences, LifeOS-native task domain, immutable plan revision history,
-- verified lecture progress catalog, wallpaper journal hardening, pairing cert issuance,
-- and target-partitioned automation outbox + focus poll nonces.
PRAGMA foreign_keys = ON;
BEGIN IMMEDIATE;

CREATE TABLE IF NOT EXISTS ipc_actors (
    actor_id TEXT PRIMARY KEY NOT NULL CHECK(length(actor_id) BETWEEN 1 AND 64),
    role TEXT NOT NULL CHECK(role IN ('owner', 'dashboard_readonly', 'browser_writer', 'student_tracker_writer')),
    label TEXT NOT NULL CHECK(length(label) BETWEEN 1 AND 128),
    token_hash TEXT NOT NULL UNIQUE CHECK(length(token_hash) = 64),
    active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0, 1)),
    created_utc_ms INTEGER NOT NULL CHECK(created_utc_ms >= 0),
    revoked_utc_ms INTEGER CHECK(revoked_utc_ms IS NULL OR revoked_utc_ms >= 0),
    last_seen_utc_ms INTEGER CHECK(last_seen_utc_ms IS NULL OR last_seen_utc_ms >= 0)
) STRICT;

CREATE TABLE IF NOT EXISTS external_sources (
    source_id TEXT PRIMARY KEY NOT NULL CHECK(length(source_id) BETWEEN 1 AND 128),
    actor_id TEXT NOT NULL CHECK(length(actor_id) BETWEEN 1 AND 64),
    stream_kind TEXT NOT NULL CHECK(stream_kind IN ('browser', 'lecture_playback')),
    epoch TEXT NOT NULL CHECK(length(epoch) BETWEEN 1 AND 128),
    cursor INTEGER NOT NULL DEFAULT 0 CHECK(cursor >= 0),
    retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0, 1)),
    source_version TEXT NOT NULL CHECK(length(source_version) BETWEEN 1 AND 64),
    last_observed_utc_ms INTEGER CHECK(last_observed_utc_ms IS NULL OR last_observed_utc_ms >= 0),
    last_committed_utc_ms INTEGER CHECK(last_committed_utc_ms IS NULL OR last_committed_utc_ms >= 0),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms >= 0)
) STRICT;

CREATE TABLE IF NOT EXISTS external_op_receipts (
    source_id TEXT NOT NULL CHECK(length(source_id) BETWEEN 1 AND 128),
    epoch TEXT NOT NULL CHECK(length(epoch) BETWEEN 1 AND 128),
    seq INTEGER NOT NULL CHECK(seq >= 1),
    op_id TEXT NOT NULL UNIQUE CHECK(length(op_id) = 36),
    canonical_digest TEXT NOT NULL CHECK(length(canonical_digest) = 64),
    origin TEXT NOT NULL CHECK(origin IN ('live', 'backfill')),
    committed_utc_ms INTEGER NOT NULL CHECK(committed_utc_ms >= 0),
    PRIMARY KEY (source_id, epoch, seq)
) STRICT;
CREATE INDEX IF NOT EXISTS idx_external_op_receipts_committed ON external_op_receipts(source_id, committed_utc_ms);

CREATE TABLE IF NOT EXISTS external_retired_epochs (
    source_id TEXT NOT NULL CHECK(length(source_id) BETWEEN 1 AND 128),
    epoch TEXT NOT NULL CHECK(length(epoch) BETWEEN 1 AND 128),
    retired_utc_ms INTEGER NOT NULL CHECK(retired_utc_ms >= 0),
    PRIMARY KEY (source_id, epoch)
) STRICT;

CREATE TABLE IF NOT EXISTS deletion_fences (
    fence_id TEXT PRIMARY KEY NOT NULL CHECK(length(fence_id) = 36),
    stream_kind TEXT CHECK(stream_kind IS NULL OR stream_kind IN (
        'foreground', 'presence', 'power', 'desktop_session',
        'browser', 'lecture_playback', 'android_app', 'manual_activity'
    )),
    from_utc_ms INTEGER NOT NULL CHECK(from_utc_ms >= 0),
    to_utc_ms INTEGER NOT NULL CHECK(to_utc_ms > from_utc_ms),
    created_utc_ms INTEGER NOT NULL CHECK(created_utc_ms >= 0),
    reason TEXT NOT NULL CHECK(length(reason) BETWEEN 1 AND 128)
) STRICT;
CREATE INDEX IF NOT EXISTS idx_deletion_fences_range ON deletion_fences(to_utc_ms, from_utc_ms);

-- Internal transaction-scoped guard for owner-controlled partial-interval split during delete_range.
-- Empty at rest; normal append-only and monotonic cursor invariants remain strictly enforced.
CREATE TABLE IF NOT EXISTS deletion_split_tx (
    active INTEGER PRIMARY KEY CHECK(active = 1)
) STRICT;

DROP TRIGGER IF EXISTS interval_append_guard;
CREATE TRIGGER interval_append_guard BEFORE INSERT ON intervals BEGIN
    SELECT CASE
        WHEN EXISTS (SELECT 1 FROM deletion_split_tx WHERE active = 1) THEN
            CASE WHEN NOT EXISTS (
                SELECT 1 FROM generations g WHERE g.generation_id = NEW.generation_id
                 AND g.stream_id = NEW.stream_id
                 AND NEW.start_utc_ms = g.anchor_utc_ms + NEW.start_offset_ms
                 AND NEW.end_utc_ms = g.anchor_utc_ms + NEW.end_offset_ms
            ) THEN RAISE(ABORT, 'invalid generation or UTC mapping during delete split') END
        WHEN NOT EXISTS (
            SELECT 1 FROM generations g WHERE g.generation_id = NEW.generation_id
             AND g.stream_id = NEW.stream_id AND g.closed_offset_ms IS NULL
             AND g.covered_until_offset_ms = NEW.start_offset_ms
             AND NEW.start_utc_ms = g.anchor_utc_ms + NEW.start_offset_ms
             AND NEW.end_utc_ms = g.anchor_utc_ms + NEW.end_offset_ms
        ) THEN RAISE(ABORT, 'invalid generation, noncontiguous append, or UTC mapping')
    END;
END;

DROP TRIGGER IF EXISTS interval_append_cursor;
CREATE TRIGGER interval_append_cursor AFTER INSERT ON intervals BEGIN
    UPDATE generations
       SET covered_until_offset_ms = max(covered_until_offset_ms, NEW.end_offset_ms)
     WHERE generation_id = NEW.generation_id
       AND closed_offset_ms IS NULL
       AND NOT EXISTS (SELECT 1 FROM deletion_split_tx WHERE active = 1);
END;

DROP TRIGGER IF EXISTS interval_extend_guard;
CREATE TRIGGER interval_extend_guard BEFORE UPDATE ON intervals BEGIN
    SELECT CASE
        WHEN EXISTS (SELECT 1 FROM deletion_split_tx WHERE active = 1) THEN
            CASE WHEN NEW.interval_id IS NOT OLD.interval_id
                OR NEW.generation_id IS NOT OLD.generation_id
                OR NEW.stream_id IS NOT OLD.stream_id
                OR NEW.coverage IS NOT OLD.coverage
                OR NEW.state_key IS NOT OLD.state_key
                OR NEW.subject_key IS NOT OLD.subject_key
                OR NEW.payload_version IS NOT OLD.payload_version
                OR NEW.payload_json IS NOT OLD.payload_json
                OR NEW.reason IS NOT OLD.reason
                OR NEW.start_offset_ms < OLD.start_offset_ms
                OR NEW.end_offset_ms > OLD.end_offset_ms
                OR NOT EXISTS (
                    SELECT 1 FROM generations g WHERE g.generation_id = NEW.generation_id
                      AND NEW.start_utc_ms = g.anchor_utc_ms + NEW.start_offset_ms
                      AND NEW.end_utc_ms = g.anchor_utc_ms + NEW.end_offset_ms
                )
            THEN RAISE(ABORT, 'invalid interval trim during delete split') END
        WHEN NEW.interval_id IS NOT OLD.interval_id
            OR NEW.generation_id IS NOT OLD.generation_id OR NEW.stream_id IS NOT OLD.stream_id
            OR NEW.start_offset_ms IS NOT OLD.start_offset_ms OR NEW.start_utc_ms IS NOT OLD.start_utc_ms
            OR NEW.coverage IS NOT OLD.coverage OR NEW.state_key IS NOT OLD.state_key
            OR NEW.subject_key IS NOT OLD.subject_key OR NEW.payload_version IS NOT OLD.payload_version
            OR NEW.payload_json IS NOT OLD.payload_json OR NEW.reason IS NOT OLD.reason
            OR NEW.end_offset_ms <= OLD.end_offset_ms
            OR NOT EXISTS (SELECT 1 FROM generations g WHERE g.generation_id = NEW.generation_id
              AND g.closed_offset_ms IS NULL AND g.covered_until_offset_ms = OLD.end_offset_ms
              AND NEW.end_utc_ms = g.anchor_utc_ms + NEW.end_offset_ms)
        THEN RAISE(ABORT, 'only latest matching interval may be extended')
    END;
END;

DROP TRIGGER IF EXISTS interval_extend_cursor;
CREATE TRIGGER interval_extend_cursor AFTER UPDATE ON intervals BEGIN
    UPDATE generations
       SET covered_until_offset_ms = max(covered_until_offset_ms, NEW.end_offset_ms)
     WHERE generation_id = NEW.generation_id
       AND closed_offset_ms IS NULL
       AND NOT EXISTS (SELECT 1 FROM deletion_split_tx WHERE active = 1);
END;

CREATE TABLE IF NOT EXISTS tasks (
    task_id TEXT PRIMARY KEY NOT NULL CHECK(length(task_id) BETWEEN 1 AND 128),
    title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 256),
    public_alias TEXT CHECK(public_alias IS NULL OR length(public_alias) <= 64),
    alias_approved INTEGER NOT NULL DEFAULT 0 CHECK(alias_approved IN (0, 1)),
    status TEXT NOT NULL DEFAULT 'todo' CHECK(status IN ('todo', 'in_progress', 'done', 'archived')),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision >= 1),
    planned_date TEXT CHECK(planned_date IS NULL OR length(planned_date) = 10),
    due_utc_ms INTEGER CHECK(due_utc_ms IS NULL OR due_utc_ms >= 0),
    subject_key TEXT CHECK(subject_key IS NULL OR length(subject_key) BETWEEN 1 AND 128),
    project_key TEXT CHECK(project_key IS NULL OR length(project_key) BETWEEN 1 AND 128),
    lecture_ref TEXT CHECK(lecture_ref IS NULL OR length(lecture_ref) BETWEEN 1 AND 128),
    media_ref TEXT CHECK(media_ref IS NULL OR length(media_ref) BETWEEN 1 AND 128),
    auto_complete_policy TEXT CHECK(auto_complete_policy IS NULL OR length(auto_complete_policy) <= 64),
    created_utc_ms INTEGER NOT NULL CHECK(created_utc_ms >= 0),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms >= 0)
) STRICT;
CREATE INDEX IF NOT EXISTS idx_tasks_planned_date ON tasks(planned_date, status);
CREATE INDEX IF NOT EXISTS idx_tasks_lecture_ref ON tasks(lecture_ref);

CREATE TABLE IF NOT EXISTS task_status_journal (
    journal_id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    prev_status TEXT CHECK(prev_status IS NULL OR prev_status IN ('todo', 'in_progress', 'done', 'archived')),
    new_status TEXT NOT NULL CHECK(new_status IN ('todo', 'in_progress', 'done', 'archived')),
    revision INTEGER NOT NULL CHECK(revision >= 1),
    provenance TEXT NOT NULL CHECK(length(provenance) BETWEEN 1 AND 64),
    note TEXT CHECK(note IS NULL OR length(note) <= 512),
    changed_utc_ms INTEGER NOT NULL CHECK(changed_utc_ms >= 0)
) STRICT;
CREATE INDEX IF NOT EXISTS idx_task_journal_task ON task_status_journal(task_id, journal_id);

CREATE TABLE IF NOT EXISTS daily_plan_revisions (
    plan_id TEXT NOT NULL CHECK(length(plan_id) = 36),
    local_date TEXT NOT NULL CHECK(length(local_date) = 10),
    revision INTEGER NOT NULL CHECK(revision >= 1),
    effective_utc_ms INTEGER NOT NULL CHECK(effective_utc_ms >= 0),
    finalized INTEGER NOT NULL DEFAULT 0 CHECK(finalized IN (0, 1)),
    plan_json TEXT NOT NULL CHECK(json_valid(plan_json) AND length(CAST(plan_json AS BLOB)) <= 131072),
    provenance TEXT NOT NULL DEFAULT 'owner_edit' CHECK(length(provenance) BETWEEN 1 AND 64),
    PRIMARY KEY (plan_id, revision)
) STRICT;
CREATE INDEX IF NOT EXISTS idx_plan_revisions_date ON daily_plan_revisions(local_date, revision);

CREATE TABLE IF NOT EXISTS lecture_progress (
    media_id TEXT PRIMARY KEY NOT NULL CHECK(length(media_id) BETWEEN 1 AND 128),
    lecture_id TEXT NOT NULL CHECK(length(lecture_id) BETWEEN 1 AND 128),
    source_id TEXT NOT NULL CHECK(length(source_id) BETWEEN 1 AND 128),
    course_key TEXT CHECK(course_key IS NULL OR length(course_key) <= 128),
    media_mode TEXT NOT NULL DEFAULT 'video' CHECK(media_mode IN ('video', 'audio', 'audio_slides', 'pdf', 'unknown')),
    duration_ms INTEGER CHECK(duration_ms IS NULL OR duration_ms >= 0),
    resume_position_ms INTEGER NOT NULL DEFAULT 0 CHECK(resume_position_ms >= 0),
    verified_wall_ms INTEGER NOT NULL DEFAULT 0 CHECK(verified_wall_ms >= 0),
    unique_coverage_ms INTEGER NOT NULL DEFAULT 0 CHECK(unique_coverage_ms >= 0),
    coverage_intervals_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(coverage_intervals_json)),
    completion_status TEXT NOT NULL DEFAULT 'in_progress' CHECK(completion_status IN ('not_started', 'in_progress', 'completed_verified', 'completed_manual', 'completed_legacy')),
    completion_provenance TEXT NOT NULL DEFAULT 'none' CHECK(length(completion_provenance) BETWEEN 1 AND 64),
    source_revision INTEGER NOT NULL DEFAULT 0 CHECK(source_revision >= 0),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms >= 0)
) STRICT;
CREATE INDEX IF NOT EXISTS idx_lecture_progress_lecture ON lecture_progress(lecture_id);

ALTER TABLE wallpaper_ownership ADD COLUMN pending_path TEXT;
ALTER TABLE wallpaper_ownership ADD COLUMN restore_error TEXT;

ALTER TABLE pairing_invites ADD COLUMN csr_pem TEXT;
ALTER TABLE pairing_invites ADD COLUMN issued_cert_pem TEXT;
ALTER TABLE pairing_invites ADD COLUMN issued_cert_fingerprint TEXT CHECK(issued_cert_fingerprint IS NULL OR length(issued_cert_fingerprint) = 64);
ALTER TABLE pairing_invites ADD COLUMN assigned_peer_id TEXT;
ALTER TABLE pairing_invites ADD COLUMN assigned_epoch TEXT;
ALTER TABLE pairing_invites ADD COLUMN assigned_revision INTEGER;

ALTER TABLE automation_outbox ADD COLUMN target TEXT NOT NULL DEFAULT 'phone';
ALTER TABLE automation_outbox ADD COLUMN target_peer_id TEXT;

CREATE TABLE IF NOT EXISTS focus_poll_nonces (
    nonce TEXT PRIMARY KEY NOT NULL CHECK(length(nonce) BETWEEN 16 AND 128),
    peer_id TEXT NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
    command_id TEXT,
    issued_utc_ms INTEGER NOT NULL CHECK(issued_utc_ms >= 0),
    expires_utc_ms INTEGER NOT NULL CHECK(expires_utc_ms >= issued_utc_ms)
) STRICT;

PRAGMA user_version = 4;
COMMIT;
