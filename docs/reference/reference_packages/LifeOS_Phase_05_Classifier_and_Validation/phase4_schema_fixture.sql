-- LifeOS Phase 04. Proposal / tested migration for a NEW empty database.
-- Production: set journal_mode=WAL outside this transaction at open; verify
-- patched SQLite >= 3.51.3, foreign_keys=ON for every connection; writer
-- synchronous=FULL. Never use this as an upgrade of an existing user DB.
PRAGMA foreign_keys = ON;
BEGIN IMMEDIATE;
CREATE TABLE devices (
    device_id TEXT PRIMARY KEY NOT NULL CHECK(length(device_id)=36),
    platform TEXT NOT NULL CHECK(platform IN ('windows','android','other')),
    label TEXT NOT NULL CHECK(length(label) BETWEEN 1 AND 128),
    enrolled_utc_ms INTEGER NOT NULL CHECK(enrolled_utc_ms>=0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1))
) STRICT;

CREATE TABLE streams (
    stream_id INTEGER PRIMARY KEY,
    device_id TEXT NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
    stream_key TEXT NOT NULL CHECK(length(stream_key) BETWEEN 1 AND 128),
    kind TEXT NOT NULL CHECK(kind IN ('foreground','presence','power','desktop_session',
        'browser','lecture_playback','android_app','manual_activity')),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    UNIQUE(device_id,stream_key)
) STRICT;

-- One generation is an ordered, continuous clock epoch for ONE stream.
-- UUIDs and authorized device/session/producer binding verified in Rust.
-- All wall times are UTC Unix milliseconds. Offsets start at zero, increase
-- within a generation, and map to anchor_utc_ms; never compare offsets
-- across generations. New anchor after clock jump, producer restart, etc.
CREATE TABLE generations (
    generation_id TEXT PRIMARY KEY NOT NULL CHECK(length(generation_id)=36),
    stream_id INTEGER NOT NULL REFERENCES streams(stream_id) ON DELETE CASCADE,
    boot_key TEXT NOT NULL CHECK(length(boot_key) BETWEEN 1 AND 128),
    session_key TEXT NOT NULL CHECK(length(session_key) BETWEEN 1 AND 128),
    clock_basis TEXT NOT NULL CHECK(clock_basis IN ('monotonic','reported_utc')),
    anchor_utc_ms INTEGER NOT NULL CHECK(anchor_utc_ms BETWEEN 0 AND 253402300799999),
    covered_until_offset_ms INTEGER NOT NULL DEFAULT 0 CHECK(covered_until_offset_ms>=0),
    last_sequence INTEGER NOT NULL DEFAULT 0 CHECK(last_sequence>=0),
    closed_offset_ms INTEGER,
    close_reason TEXT CHECK(close_reason IN ('normal','lock','suspend','disconnect',
        'pause','privacy','clock_jump','restart','gap','retired')),
    CHECK((closed_offset_ms IS NULL AND close_reason IS NULL) OR
          (closed_offset_ms IS NOT NULL AND close_reason IS NOT NULL AND
           closed_offset_ms>=covered_until_offset_ms)),
    UNIQUE(generation_id,stream_id)
) STRICT;
CREATE UNIQUE INDEX uq_open_generation ON generations(stream_id)
    WHERE closed_offset_ms IS NULL;
CREATE TRIGGER generation_guard BEFORE UPDATE ON generations BEGIN
    SELECT CASE WHEN NEW.generation_id IS NOT OLD.generation_id
        OR NEW.stream_id IS NOT OLD.stream_id OR NEW.boot_key IS NOT OLD.boot_key
        OR NEW.session_key IS NOT OLD.session_key OR NEW.clock_basis IS NOT OLD.clock_basis
        OR NEW.anchor_utc_ms IS NOT OLD.anchor_utc_ms
        OR NEW.covered_until_offset_ms<OLD.covered_until_offset_ms
        OR NEW.last_sequence<OLD.last_sequence
        OR (OLD.closed_offset_ms IS NOT NULL AND
          (NEW.closed_offset_ms IS NOT OLD.closed_offset_ms OR NEW.close_reason IS NOT OLD.close_reason
           OR NEW.covered_until_offset_ms IS NOT OLD.covered_until_offset_ms
           OR NEW.last_sequence IS NOT OLD.last_sequence))
        THEN RAISE(ABORT,'generation identity or cursor is immutable/backward') END;
END;

-- Durable compressed source evidence: half-open [start,end), integer ms.
-- Unknown/privacy/unavailable never carry a subject/title/payload.
-- 'estimated' only for justified bounded inference; never bridge a hard gap.
CREATE TABLE intervals (
    interval_id INTEGER PRIMARY KEY,
    stream_id INTEGER NOT NULL,
    generation_id TEXT NOT NULL,
    start_offset_ms INTEGER NOT NULL CHECK(start_offset_ms>=0),
    end_offset_ms INTEGER NOT NULL CHECK(end_offset_ms>start_offset_ms),
    start_utc_ms INTEGER NOT NULL CHECK(start_utc_ms BETWEEN 0 AND 253402300799999),
    end_utc_ms INTEGER NOT NULL CHECK(end_utc_ms BETWEEN 0 AND 253402300799999 AND end_utc_ms>start_utc_ms),
    coverage TEXT NOT NULL CHECK(coverage IN ('observed','estimated','unknown','redacted','unavailable')),
    state_key TEXT CHECK(length(state_key) BETWEEN 1 AND 128),
    subject_key TEXT CHECK(length(subject_key) BETWEEN 1 AND 512),
    payload_version INTEGER NOT NULL DEFAULT 1 CHECK(payload_version>=1),
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(payload_json) AND
          json_type(payload_json)='object' AND length(CAST(payload_json AS BLOB))<=8192),
    reason TEXT CHECK(length(reason) BETWEEN 1 AND 128),
    CHECK(end_utc_ms-start_utc_ms=end_offset_ms-start_offset_ms),
    CHECK((coverage IN ('observed','estimated') AND state_key IS NOT NULL) OR
          (coverage IN ('unknown','redacted','unavailable') AND state_key IS NULL AND
           subject_key IS NULL AND payload_json='{}' AND reason IS NOT NULL)),
    CHECK(coverage<>'estimated' OR reason IS NOT NULL),
    FOREIGN KEY(generation_id,stream_id) REFERENCES generations(generation_id,stream_id) ON DELETE CASCADE,
    UNIQUE(generation_id,start_offset_ms)
) STRICT;
CREATE INDEX idx_intervals_stream_end_start ON intervals(stream_id,end_utc_ms,start_utc_ms);
-- Avoid a second full time index unless real query plans warrant it.

-- Append only, except extending the most recent compatible interval. Keep
-- cursor on generation independently of rows so privacy/retention deletes
-- don't make already committed offsets reusable.
CREATE TRIGGER interval_append_guard BEFORE INSERT ON intervals BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM generations g WHERE g.generation_id=NEW.generation_id
         AND g.stream_id=NEW.stream_id AND g.closed_offset_ms IS NULL
         AND g.covered_until_offset_ms=NEW.start_offset_ms
         AND NEW.start_utc_ms=g.anchor_utc_ms+NEW.start_offset_ms
         AND NEW.end_utc_ms=g.anchor_utc_ms+NEW.end_offset_ms
    ) THEN RAISE(ABORT,'invalid generation, noncontiguous append, or UTC mapping') END;
END;
CREATE TRIGGER interval_append_cursor AFTER INSERT ON intervals BEGIN
    UPDATE generations SET covered_until_offset_ms=NEW.end_offset_ms
        WHERE generation_id=NEW.generation_id;
END;
CREATE TRIGGER interval_extend_guard BEFORE UPDATE ON intervals BEGIN
    SELECT CASE WHEN NEW.interval_id IS NOT OLD.interval_id
        OR NEW.generation_id IS NOT OLD.generation_id OR NEW.stream_id IS NOT OLD.stream_id
        OR NEW.start_offset_ms IS NOT OLD.start_offset_ms OR NEW.start_utc_ms IS NOT OLD.start_utc_ms
        OR NEW.coverage IS NOT OLD.coverage OR NEW.state_key IS NOT OLD.state_key
        OR NEW.subject_key IS NOT OLD.subject_key OR NEW.payload_version IS NOT OLD.payload_version
        OR NEW.payload_json IS NOT OLD.payload_json OR NEW.reason IS NOT OLD.reason
        OR NEW.end_offset_ms<=OLD.end_offset_ms
        OR NOT EXISTS (SELECT 1 FROM generations g WHERE g.generation_id=NEW.generation_id
          AND g.closed_offset_ms IS NULL AND g.covered_until_offset_ms=OLD.end_offset_ms
          AND NEW.end_utc_ms=g.anchor_utc_ms+NEW.end_offset_ms)
        THEN RAISE(ABORT,'only latest matching interval may be extended') END;
END;
CREATE TRIGGER interval_extend_cursor AFTER UPDATE ON intervals BEGIN
    UPDATE generations SET covered_until_offset_ms=NEW.end_offset_ms
        WHERE generation_id=NEW.generation_id;
END;

-- Point events (lecture opened/seeked/completed; manual annotations etc.)
-- are separate from duration spans. No duration is credited by a marker.
CREATE TABLE event_markers (
    event_id TEXT PRIMARY KEY NOT NULL CHECK(length(event_id)=36),
    generation_id TEXT NOT NULL,
    stream_id INTEGER NOT NULL,
    offset_ms INTEGER NOT NULL CHECK(offset_ms>=0),
    utc_ms INTEGER NOT NULL CHECK(utc_ms BETWEEN 0 AND 253402300799999),
    event_type TEXT NOT NULL CHECK(length(event_type) BETWEEN 1 AND 128),
    payload_version INTEGER NOT NULL DEFAULT 1 CHECK(payload_version>=1),
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(payload_json) AND
          json_type(payload_json)='object' AND length(CAST(payload_json AS BLOB))<=8192),
    FOREIGN KEY(generation_id,stream_id) REFERENCES generations(generation_id,stream_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX idx_markers_stream_time ON event_markers(stream_id,utc_ms);
CREATE TRIGGER marker_guard BEFORE INSERT ON event_markers BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM generations g
      WHERE g.generation_id=NEW.generation_id AND g.stream_id=NEW.stream_id
      AND g.closed_offset_ms IS NULL AND NEW.utc_ms=g.anchor_utc_ms+NEW.offset_ms)
      THEN RAISE(ABORT,'invalid marker generation or UTC mapping') END;
END;

CREATE TRIGGER marker_immutable BEFORE UPDATE ON event_markers BEGIN
    SELECT RAISE(ABORT,'marker is immutable');
END;

-- Receipt+source evidence+high-water updated in one transaction by Core.
-- Payload digest hashes only canonical, validated, privacy-filtered batches.
CREATE TABLE ingest_receipts (
    generation_id TEXT NOT NULL REFERENCES generations(generation_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK(sequence>=1),
    batch_id TEXT NOT NULL UNIQUE CHECK(length(batch_id)=36),
    payload_digest BLOB NOT NULL CHECK(length(payload_digest)=32),
    received_utc_ms INTEGER NOT NULL CHECK(received_utc_ms>=0),
    PRIMARY KEY(generation_id,sequence)
) STRICT, WITHOUT ROWID;
CREATE INDEX idx_receipts_received ON ingest_receipts(received_utc_ms);
CREATE TRIGGER receipt_sequence_guard BEFORE INSERT ON ingest_receipts BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM generations g WHERE g.generation_id=NEW.generation_id
          AND g.closed_offset_ms IS NULL AND NEW.sequence=g.last_sequence+1
    ) THEN RAISE(ABORT,'invalid receipt sequence or closed generation') END;
END;
CREATE TRIGGER receipt_advance_cursor AFTER INSERT ON ingest_receipts BEGIN
    UPDATE generations SET last_sequence=NEW.sequence WHERE generation_id=NEW.generation_id;
END;
CREATE TRIGGER receipt_immutable BEFORE UPDATE ON ingest_receipts BEGIN
    SELECT RAISE(ABORT,'receipt is immutable');
END;

-- Corrections annotate interpretation, never mutate historical source spans.
-- NULL device_id = person-level correction. Category semantics in Phase 5.
CREATE TABLE activity_overrides (
    override_id TEXT PRIMARY KEY NOT NULL CHECK(length(override_id)=36),
    device_id TEXT REFERENCES devices(device_id) ON DELETE CASCADE,
    start_utc_ms INTEGER NOT NULL CHECK(start_utc_ms>=0),
    end_utc_ms INTEGER NOT NULL CHECK(end_utc_ms>start_utc_ms),
    category_key TEXT NOT NULL CHECK(length(category_key) BETWEEN 1 AND 128),
    created_utc_ms INTEGER NOT NULL CHECK(created_utc_ms>=0),
    note TEXT CHECK(length(note)<=1024)
) STRICT;
CREATE INDEX idx_overrides_time ON activity_overrides(end_utc_ms,start_utc_ms);

CREATE TABLE settings (
    setting_key TEXT PRIMARY KEY NOT NULL CHECK(length(setting_key) BETWEEN 1 AND 128),
    value_json TEXT NOT NULL CHECK(json_valid(value_json) AND length(CAST(value_json AS BLOB))<=16384),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms>=0)
) STRICT;
-- Configuration only; credentials go to OS credential storage.
PRAGMA user_version = 1;
COMMIT;
