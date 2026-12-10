use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use lifeos_contracts::{
    Batch, ClockBasis, CloseReason, Coverage, IngestError, Marker, PROTOCOL_VERSION, PayloadMap,
    Platform, Span, StreamKind,
};
use lifeos_storage::{Storage, algebra};
use rusqlite::params;
use uuid::Uuid;

const BASE_UTC_MS: i64 = 1_796_889_600_000;

fn uid(name: &str) -> Uuid {
    let full = format!("lifeos-test/{name}");
    Uuid::new_v5(&Uuid::NAMESPACE_URL, full.as_bytes())
}

fn span_observed(start: i64, end: i64, state: &str, subject: Option<&str>) -> Span {
    Span {
        start_offset_ms: start,
        end_offset_ms: end,
        coverage: Coverage::Observed,
        state_key: Some(state.to_string()),
        subject_key: subject.map(str::to_string),
        payload_version: 1,
        payload: PayloadMap::new(),
        reason: None,
    }
}

fn span_estimated(start: i64, end: i64, state: &str, subject: Option<&str>, reason: &str) -> Span {
    Span {
        start_offset_ms: start,
        end_offset_ms: end,
        coverage: Coverage::Estimated,
        state_key: Some(state.to_string()),
        subject_key: subject.map(str::to_string),
        payload_version: 1,
        payload: PayloadMap::new(),
        reason: Some(reason.to_string()),
    }
}

fn span_gap(start: i64, end: i64, coverage: Coverage, reason: &str) -> Span {
    Span {
        start_offset_ms: start,
        end_offset_ms: end,
        coverage,
        state_key: None,
        subject_key: None,
        payload_version: 1,
        payload: PayloadMap::new(),
        reason: Some(reason.to_string()),
    }
}

fn make_batch(gen_id: Uuid, seq: u64, spans: Vec<Span>, markers: Vec<Marker>, tag: &str) -> Batch {
    Batch {
        protocol_version: PROTOCOL_VERSION,
        generation_id: gen_id,
        sequence: seq,
        batch_id: uid(&format!("{gen_id}:{seq}:{tag}")),
        spans,
        markers,
    }
}

fn intervals_of(storage: &Storage, gen_id: Uuid) -> Vec<(i64, i64, String, Option<String>)> {
    let mut stmt = storage
        .connection()
        .prepare(
            "SELECT start_offset_ms, end_offset_ms, coverage, subject_key
             FROM intervals WHERE generation_id = ?1 ORDER BY start_offset_ms",
        )
        .unwrap();
    stmt.query_map(params![gen_id.to_string()], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap()
}

fn setup_basic_stream(storage: &mut Storage) -> (Uuid, i64, Uuid) {
    let pc = uid("synthetic-pc");
    storage
        .ensure_device(pc, Platform::Windows, "synthetic-pc", BASE_UTC_MS)
        .unwrap();
    let stream_id = storage
        .ensure_stream(pc, "window", StreamKind::Foreground)
        .unwrap();
    let gen_id = uid("window-A");
    storage
        .open_generation_with_id(
            gen_id,
            stream_id,
            "fixture-boot",
            "fixture-session",
            ClockBasis::Monotonic,
            BASE_UTC_MS,
        )
        .unwrap();
    (pc, stream_id, gen_id)
}

fn temp_db_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("lifeos-storage-tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{name}-{}.db", Uuid::new_v4()))
}

fn cleanup_db(path: &Path) {
    for ext in ["", "-wal", "-shm"] {
        let mut s = path.as_os_str().to_os_string();
        s.push(ext);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
}

// Check 01: schema version and foreign keys (plus bundled SQLite >= 3.51.3)
#[test]
fn check_01_schema_version_and_foreign_keys() {
    let storage = Storage::open_in_memory().unwrap();
    assert!(Storage::sqlite_version_number() >= 3_051_003);
    let user_version: i32 = storage
        .connection()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    let fk: i32 = storage
        .connection()
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(user_version, 4);
    assert_eq!(fk, 1);
}

#[test]
fn v1_upgrade_from_v0_creates_backup_and_preserves_data() {
    let db = temp_db_path("upgrade-v1-v2");
    let g = uid("upgrade-gen");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .unwrap();
        let sql_v1 = include_str!("../migrations/001_initial.sql");
        conn.execute_batch(sql_v1).unwrap();
        let dev = uid("upgrade-dev");
        conn.execute(
            "INSERT INTO devices (device_id, platform, label, enrolled_utc_ms) VALUES (?1, 'windows', 'pc', ?2)",
            params![dev.to_string(), BASE_UTC_MS],
        )
        .unwrap();
        let s: i64 = conn
            .query_row(
                "INSERT INTO streams (device_id, stream_key, kind) VALUES (?1, 'fg', 'foreground') RETURNING stream_id",
                params![dev.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO generations (generation_id, stream_id, boot_key, session_key, clock_basis, anchor_utc_ms)
             VALUES (?1, ?2, 'b', 's', 'monotonic', ?3)",
            params![g.to_string(), s, BASE_UTC_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO intervals (stream_id, generation_id, start_offset_ms, end_offset_ms, start_utc_ms, end_utc_ms, coverage, state_key, subject_key)
             VALUES (?1, ?2, 0, 5000, ?3, ?4, 'observed', 'focused', 'notepad.exe')",
            params![s, g.to_string(), BASE_UTC_MS, BASE_UTC_MS + 5000],
        )
        .unwrap();
    }

    let storage = Storage::open(&db).unwrap();
    let health = storage.health(true).unwrap();
    assert_eq!(health.schema_user_version, 4);
    assert_eq!(health.integrity_ok, Some(true));
    assert_eq!(intervals_of(&storage, g).len(), 1);
    let backup_path = db.with_file_name(format!(
        "{}.pre_v1.bak",
        db.file_name().unwrap().to_str().unwrap()
    ));
    assert!(backup_path.exists());
    drop(storage);
    let _ = std::fs::remove_file(&backup_path);
    cleanup_db(&db);
}

#[test]
fn v2_upgrade_from_v1_creates_backup_and_preserves_data() {
    let db = temp_db_path("upgrade-v2-v3");
    let g = uid("upgrade-v2-gen");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .unwrap();
        conn.execute_batch(include_str!("../migrations/001_initial.sql"))
            .unwrap();
        conn.execute_batch(include_str!("../migrations/002_v1_plans_and_rules.sql"))
            .unwrap();
        let dev = uid("upgrade-v2-dev");
        conn.execute(
            "INSERT INTO devices (device_id, platform, label, enrolled_utc_ms) VALUES (?1, 'windows', 'pc', ?2)",
            params![dev.to_string(), BASE_UTC_MS],
        )
        .unwrap();
        let s: i64 = conn
            .query_row(
                "INSERT INTO streams (device_id, stream_key, kind) VALUES (?1, 'fg', 'foreground') RETURNING stream_id",
                params![dev.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO generations (generation_id, stream_id, boot_key, session_key, clock_basis, anchor_utc_ms)
             VALUES (?1, ?2, 'b', 's', 'monotonic', ?3)",
            params![g.to_string(), s, BASE_UTC_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO intervals (stream_id, generation_id, start_offset_ms, end_offset_ms, start_utc_ms, end_utc_ms, coverage, state_key, subject_key)
             VALUES (?1, ?2, 0, 5000, ?3, ?4, 'observed', 'focused', 'app:editor')",
            params![s, g.to_string(), BASE_UTC_MS, BASE_UTC_MS + 5000],
        )
        .unwrap();
    }

    let storage = Storage::open(&db).unwrap();
    let health = storage.health(true).unwrap();
    assert_eq!(health.schema_user_version, 4);
    assert_eq!(health.integrity_ok, Some(true));
    assert_eq!(intervals_of(&storage, g).len(), 1);
    let focus_feat: i64 = storage
        .connection()
        .query_row(
            "SELECT focus_control_feature_enabled FROM automation_state WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(focus_feat, 0);
    let backup_path = db.with_file_name(format!(
        "{}.pre_v2.bak",
        db.file_name().unwrap().to_str().unwrap()
    ));
    assert!(backup_path.exists());
    drop(storage);
    let _ = std::fs::remove_file(&backup_path);
    cleanup_db(&db);
}

#[test]
fn v4_upgrade_from_v3_creates_backup_and_preserves_data() {
    let db = temp_db_path("upgrade-v3-v4");
    let g = uid("upgrade-v3-gen");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .unwrap();
        conn.execute_batch(include_str!("../migrations/001_initial.sql"))
            .unwrap();
        conn.execute_batch(include_str!("../migrations/002_v1_plans_and_rules.sql"))
            .unwrap();
        conn.execute_batch(include_str!("../migrations/003_v2_sync_and_automation.sql"))
            .unwrap();
        let dev = uid("upgrade-v3-dev");
        conn.execute(
            "INSERT INTO devices (device_id, platform, label, enrolled_utc_ms) VALUES (?1, 'windows', 'pc', ?2)",
            params![dev.to_string(), BASE_UTC_MS],
        )
        .unwrap();
        let s: i64 = conn
            .query_row(
                "INSERT INTO streams (device_id, stream_key, kind) VALUES (?1, 'fg', 'foreground') RETURNING stream_id",
                params![dev.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO generations (generation_id, stream_id, boot_key, session_key, clock_basis, anchor_utc_ms)
             VALUES (?1, ?2, 'b', 's', 'monotonic', ?3)",
            params![g.to_string(), s, BASE_UTC_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO intervals (stream_id, generation_id, start_offset_ms, end_offset_ms, start_utc_ms, end_utc_ms, coverage, state_key, subject_key)
             VALUES (?1, ?2, 0, 5000, ?3, ?4, 'observed', 'focused', 'app:editor')",
            params![s, g.to_string(), BASE_UTC_MS, BASE_UTC_MS + 5000],
        )
        .unwrap();
    }

    let storage = Storage::open(&db).unwrap();
    let health = storage.health(true).unwrap();
    assert_eq!(health.schema_user_version, 4);
    assert_eq!(health.integrity_ok, Some(true));
    assert_eq!(intervals_of(&storage, g).len(), 1);
    let backup_path = db.with_file_name(format!(
        "{}.pre_v3.bak",
        db.file_name().unwrap().to_str().unwrap()
    ));
    assert!(backup_path.exists());
    drop(storage);
    let _ = std::fs::remove_file(&backup_path);
    cleanup_db(&db);
}

// Check 02: 60 ten-second checkpoints compress to one interval
#[test]
fn check_02_sixty_checkpoints_compress_to_one_interval() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    for n in 1..=60 {
        let b = make_batch(
            g,
            n,
            vec![span_observed(
                (n as i64 - 1) * 10_000,
                n as i64 * 10_000,
                "focused",
                Some("app:editor"),
            )],
            vec![],
            "",
        );
        let ack = storage.ingest(&b, BASE_UTC_MS + n as i64).unwrap();
        assert!(!ack.duplicate);
    }
    assert_eq!(
        intervals_of(&storage, g),
        vec![(
            0,
            600_000,
            "observed".to_string(),
            Some("app:editor".to_string())
        )]
    );
}

// Check 03: replay returns duplicate; changed payload rejected
#[test]
fn check_03_replay_duplicate_and_changed_payload_conflict() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    let one = make_batch(
        g,
        1,
        vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    let first = storage.ingest(&one, BASE_UTC_MS + 1).unwrap();
    assert!(!first.duplicate);
    let dup = storage.ingest(&one, BASE_UTC_MS + 2).unwrap();
    assert!(dup.duplicate);
    assert_eq!(dup.committed_offset_ms, first.committed_offset_ms);

    let conflicting = make_batch(
        g,
        1,
        vec![span_observed(0, 10_000, "focused", Some("app:other"))],
        vec![],
        "",
    );
    assert_eq!(
        storage.ingest(&conflicting, BASE_UTC_MS + 3).unwrap_err(),
        IngestError::Conflict
    );
}

// Check 04: out-of-order sequence rejected
#[test]
fn check_04_out_of_order_sequence_rejected() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    let b2 = make_batch(
        g,
        2,
        vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    assert_eq!(
        storage.ingest(&b2, BASE_UTC_MS).unwrap_err(),
        IngestError::OutOfOrder { expected: 1 }
    );
}

// Check 05: noncontiguous append rejected
#[test]
fn check_05_noncontiguous_append_rejected() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    let b1 = make_batch(
        g,
        1,
        vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    storage.ingest(&b1, BASE_UTC_MS).unwrap();
    let b2 = make_batch(
        g,
        2,
        vec![span_observed(11_000, 20_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    assert!(matches!(
        storage.ingest(&b2, BASE_UTC_MS).unwrap_err(),
        IngestError::Invalid { .. }
    ));
}

// Check 06: privacy gap retained; payload prohibited
#[test]
fn check_06_privacy_gap_retained_and_payload_prohibited() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    let b1 = make_batch(
        g,
        1,
        vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    storage.ingest(&b1, BASE_UTC_MS).unwrap();
    let b2 = make_batch(
        g,
        2,
        vec![
            span_gap(10_000, 15_000, Coverage::Redacted, "privacy"),
            span_observed(15_000, 30_000, "focused", Some("app:editor")),
        ],
        vec![],
        "",
    );
    storage.ingest(&b2, BASE_UTC_MS).unwrap();
    assert_eq!(
        intervals_of(&storage, g),
        vec![
            (
                0,
                10_000,
                "observed".to_string(),
                Some("app:editor".to_string())
            ),
            (10_000, 15_000, "redacted".to_string(), None),
            (
                15_000,
                30_000,
                "observed".to_string(),
                Some("app:editor".to_string())
            ),
        ]
    );
    let bad_gap = make_batch(
        g,
        3,
        vec![Span {
            start_offset_ms: 30_000,
            end_offset_ms: 40_000,
            coverage: Coverage::Redacted,
            state_key: Some("focused".to_string()),
            subject_key: None,
            payload_version: 1,
            payload: PayloadMap::new(),
            reason: Some("privacy".to_string()),
        }],
        vec![],
        "",
    );
    assert!(storage.ingest(&bad_gap, BASE_UTC_MS).is_err());
}

// Check 07: failed multi-span batch rolls back evidence and cursor
#[test]
fn check_07_failed_multi_span_batch_rolls_back() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    let b1 = make_batch(
        g,
        1,
        vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    storage.ingest(&b1, BASE_UTC_MS).unwrap();

    let bad = make_batch(
        g,
        2,
        vec![
            span_observed(10_000, 20_000, "focused", Some("app:editor")),
            span_observed(21_000, 30_000, "focused", Some("app:editor")),
        ],
        vec![],
        "",
    );
    assert!(storage.ingest(&bad, BASE_UTC_MS).is_err());
    assert_eq!(intervals_of(&storage, g).last().unwrap().1, 10_000);
    let last_seq: i64 = storage
        .connection()
        .query_row(
            "SELECT last_sequence FROM generations WHERE generation_id = ?1",
            params![g.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last_seq, 1);

    let good = make_batch(
        g,
        2,
        vec![span_observed(10_000, 20_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    storage.ingest(&good, BASE_UTC_MS).unwrap();
}

// Check 08: SQL rejects overlap, UTC mismatch, historical shrink and anchor rewrite
#[test]
fn check_08_sql_guards_direct_mutations() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, s, g) = setup_basic_stream(&mut storage);
    let b1 = make_batch(
        g,
        1,
        vec![span_observed(0, 20_000, "focused", Some("app:editor"))],
        vec![],
        "",
    );
    storage.ingest(&b1, BASE_UTC_MS).unwrap();
    let g_str = g.to_string();

    // Overlap
    assert!(
        storage
            .connection()
            .execute(
                "INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,coverage,state_key)
                 VALUES (?1,?2,10000,30000,?3,?4,'observed','focused')",
                params![s, &g_str, BASE_UTC_MS + 10_000, BASE_UTC_MS + 30_000],
            )
            .is_err()
    );
    // UTC mismatch
    assert!(
        storage
            .connection()
            .execute(
                "INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,coverage,state_key)
                 VALUES (?1,?2,20000,30000,?3,?4,'observed','focused')",
                params![s, &g_str, BASE_UTC_MS + 20_001, BASE_UTC_MS + 30_001],
            )
            .is_err()
    );
    // Historical shrink
    assert!(
        storage
            .connection()
            .execute(
                "UPDATE intervals SET end_offset_ms=10000, end_utc_ms=?1 WHERE generation_id=?2 AND start_offset_ms=0",
                params![BASE_UTC_MS + 10_000, &g_str],
            )
            .is_err()
    );
    // Anchor rewrite
    assert!(
        storage
            .connection()
            .execute(
                "UPDATE generations SET anchor_utc_ms = anchor_utc_ms + 1 WHERE generation_id = ?1",
                params![&g_str],
            )
            .is_err()
    );
    // Redacted with subject
    assert!(
        storage
            .connection()
            .execute(
                "INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,coverage,state_key,subject_key,reason)
                 VALUES (?1,?2,20000,30000,?3,?4,'redacted',NULL,'app:private','privacy')",
                params![s, &g_str, BASE_UTC_MS + 20_000, BASE_UTC_MS + 30_000],
            )
            .is_err()
    );
}

// Check 09: clock jump creates a separate generation, overlapping wall time unioned
#[test]
fn check_09_clock_jump_separate_generation_and_union() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, s, g) = setup_basic_stream(&mut storage);
    storage
        .ingest(
            &make_batch(
                g,
                1,
                vec![
                    span_observed(0, 600_000, "focused", Some("app:editor")),
                    span_gap(600_000, 605_000, Coverage::Redacted, "privacy"),
                    span_observed(605_000, 630_000, "focused", Some("app:editor")),
                ],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();
    assert!(
        storage
            .close_generation(g, CloseReason::ClockJump, None)
            .unwrap()
    );
    // Duplicate replay still accepted even after close
    let dup = storage
        .ingest(
            &make_batch(
                g,
                1,
                vec![
                    span_observed(0, 600_000, "focused", Some("app:editor")),
                    span_gap(600_000, 605_000, Coverage::Redacted, "privacy"),
                    span_observed(605_000, 630_000, "focused", Some("app:editor")),
                ],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();
    assert!(dup.duplicate);
    // New batch on closed generation rejected
    assert_eq!(
        storage
            .ingest(
                &make_batch(
                    g,
                    2,
                    vec![span_observed(
                        630_000,
                        640_000,
                        "focused",
                        Some("app:editor")
                    )],
                    vec![],
                    ""
                ),
                BASE_UTC_MS
            )
            .unwrap_err(),
        IngestError::GenerationClosed
    );

    // Another open generation while one is already open would fail
    let h = uid("window-B");
    storage
        .open_generation_with_id(
            h,
            s,
            "fixture-boot",
            "fixture-session",
            ClockBasis::Monotonic,
            BASE_UTC_MS + 620_000,
        )
        .unwrap();
    assert!(
        storage
            .open_generation(
                s,
                "fixture-boot",
                "fixture-session",
                ClockBasis::Monotonic,
                BASE_UTC_MS + 625_000
            )
            .is_err()
    );

    storage
        .ingest(
            &make_batch(
                h,
                1,
                vec![span_observed(0, 20_000, "focused", Some("app:editor"))],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();

    let mut stmt = storage
        .connection()
        .prepare("SELECT start_utc_ms, end_utc_ms FROM intervals WHERE stream_id = ?1 AND coverage = 'observed'")
        .unwrap();
    let observed: Vec<(i64, i64)> = stmt
        .query_map(params![s], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(algebra::total_duration_ms(&observed), 635_000);
}

// Check 10: retention preserves durable high-water and prevents historical reinsert
#[test]
fn check_10_retention_preserves_high_water() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    storage
        .ingest(
            &make_batch(
                g,
                1,
                vec![span_observed(0, 20_000, "focused", Some("app:editor"))],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();

    storage
        .connection()
        .execute(
            "DELETE FROM ingest_receipts WHERE generation_id = ?1 AND sequence = 1",
            params![g.to_string()],
        )
        .unwrap();
    storage
        .connection()
        .execute(
            "DELETE FROM intervals WHERE generation_id = ?1",
            params![g.to_string()],
        )
        .unwrap();

    assert_eq!(
        storage
            .ingest(
                &make_batch(
                    g,
                    1,
                    vec![span_observed(0, 20_000, "focused", Some("app:editor"))],
                    vec![],
                    ""
                ),
                BASE_UTC_MS
            )
            .unwrap_err(),
        IngestError::StaleSequence
    );

    storage
        .ingest(
            &make_batch(
                g,
                2,
                vec![span_observed(20_000, 30_000, "focused", Some("app:editor"))],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();
    assert_eq!(
        intervals_of(&storage, g),
        vec![(
            20_000,
            30_000,
            "observed".to_string(),
            Some("app:editor".to_string())
        )]
    );
}

// Check 11: seek marker is idempotent and adds no playback time
#[test]
fn check_11_seek_marker_idempotent_no_extra_duration() {
    let mut storage = Storage::open_in_memory().unwrap();
    let pc = uid("pc");
    storage
        .ensure_device(pc, Platform::Windows, "pc", BASE_UTC_MS)
        .unwrap();
    let ls = storage
        .ensure_stream(pc, "lectures", StreamKind::LecturePlayback)
        .unwrap();
    let lg = storage
        .open_generation(ls, "b", "s", ClockBasis::Monotonic, BASE_UTC_MS)
        .unwrap();

    let mut payload = BTreeMap::new();
    payload.insert("lecture_id".to_string(), serde_json::json!("lecture-1"));
    payload.insert("position_ms".to_string(), serde_json::json!(600_000));
    let marker = Marker {
        event_id: uid("seek"),
        offset_ms: 120_000,
        event_type: "lecture.seek".to_string(),
        payload_version: 1,
        payload,
    };
    let b = make_batch(
        lg,
        1,
        vec![span_observed(0, 180_000, "playing", Some("lecture:1"))],
        vec![marker],
        "",
    );
    assert!(!storage.ingest(&b, BASE_UTC_MS).unwrap().duplicate);
    assert!(storage.ingest(&b, BASE_UTC_MS).unwrap().duplicate);
    let marker_count: i64 = storage
        .connection()
        .query_row("SELECT count(*) FROM event_markers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marker_count, 1);
    let rows = intervals_of(&storage, lg);
    assert_eq!(rows[0].1 - rows[0].0, 180_000);
}

// Check 12: duplicate marker in different batch rolls back span
#[test]
fn check_12_duplicate_marker_rolls_back_span() {
    let mut storage = Storage::open_in_memory().unwrap();
    let pc = uid("pc");
    storage
        .ensure_device(pc, Platform::Windows, "pc", BASE_UTC_MS)
        .unwrap();
    let ls = storage
        .ensure_stream(pc, "lectures", StreamKind::LecturePlayback)
        .unwrap();
    let lg = storage
        .open_generation(ls, "b", "s", ClockBasis::Monotonic, BASE_UTC_MS)
        .unwrap();
    let marker = Marker {
        event_id: uid("seek"),
        offset_ms: 120_000,
        event_type: "lecture.seek".to_string(),
        payload_version: 1,
        payload: PayloadMap::new(),
    };
    storage
        .ingest(
            &make_batch(
                lg,
                1,
                vec![span_observed(0, 180_000, "playing", Some("lecture:1"))],
                vec![marker.clone()],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();

    assert!(
        storage
            .ingest(
                &make_batch(
                    lg,
                    2,
                    vec![span_observed(
                        180_000,
                        190_000,
                        "playing",
                        Some("lecture:1")
                    )],
                    vec![marker],
                    ""
                ),
                BASE_UTC_MS
            )
            .is_err()
    );
    assert_eq!(intervals_of(&storage, lg)[0].1, 180_000);
    let last_seq: i64 = storage
        .connection()
        .query_row(
            "SELECT last_sequence FROM generations WHERE generation_id = ?1",
            params![lg.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last_seq, 1);
}

// Check 13: temporal intersection, exclusion and cross-device union
#[test]
fn check_13_temporal_intersection_exclusion_and_union() {
    let window = vec![(0, 1200)];
    let presence = vec![(0, 480), (600, 1200)];
    let unlocked = vec![(0, 900), (1020, 1200)];
    let browser = vec![(300, 1100)];
    let playback = vec![(0, 720)];
    let mobile = vec![(600, 1140)];

    assert_eq!(
        algebra::total_duration_ms(&algebra::intersection(&window, &presence)),
        1080
    );
    let credited_windows =
        algebra::intersection(&algebra::intersection(&window, &presence), &unlocked);
    assert_eq!(algebra::total_duration_ms(&credited_windows), 960);
    assert_eq!(
        algebra::total_duration_ms(&algebra::intersection(
            &algebra::intersection(&browser, &window),
            &unlocked
        )),
        680
    );
    assert_eq!(
        algebra::total_duration_ms(&algebra::intersection(&playback, &unlocked)),
        720
    );
    let mut combined = credited_windows.clone();
    combined.extend_from_slice(&mobile);
    assert_eq!(algebra::total_duration_ms(&combined), 1080);
    assert_eq!(
        algebra::total_duration_ms(&algebra::subtract(&credited_windows, &[(50, 100)])),
        910
    );
}

// Check 14: local-day clipping across midnight (and timeline API clipping)
#[test]
fn check_14_local_day_clipping_across_midnight() {
    // 2026-12-10 00:00:00 Africa/Cairo (UTC+2) = 2026-12-09 22:00:00Z = 1796853600000 ms
    let q0: i64 = 1_796_853_600_000;
    let q1: i64 = q0 + 86_400_000;
    let straddle = vec![(q1 - 60_000, q1 + 60_000)];
    assert_eq!(
        algebra::total_duration_ms(&algebra::intersection(&straddle, &[(q0, q1)])),
        60_000
    );
    assert_eq!(
        algebra::total_duration_ms(&algebra::intersection(&straddle, &[(q1, q1 + 86_400_000)])),
        60_000
    );

    // Also verify Storage::timeline clips the half-open DB interval cleanly
    let mut storage = Storage::open_in_memory().unwrap();
    let pc = uid("pc");
    storage
        .ensure_device(pc, Platform::Windows, "pc", q0)
        .unwrap();
    let s = storage
        .ensure_stream(pc, "window", StreamKind::Foreground)
        .unwrap();
    let g = storage
        .open_generation(s, "b", "s", ClockBasis::Monotonic, q1 - 60_000)
        .unwrap();
    storage
        .ingest(
            &make_batch(
                g,
                1,
                vec![span_observed(0, 120_000, "focused", Some("notepad.exe"))],
                vec![],
                "",
            ),
            q1,
        )
        .unwrap();
    let day1 = storage
        .timeline(q0, q1, Some(StreamKind::Foreground), 100, None)
        .unwrap();
    assert_eq!(day1.rows.len(), 1);
    assert_eq!(day1.rows[0].end_utc_ms - day1.rows[0].start_utc_ms, 60_000);
    let day2 = storage
        .timeline(q1, q1 + 86_400_000, Some(StreamKind::Foreground), 100, None)
        .unwrap();
    assert_eq!(day2.rows.len(), 1);
    assert_eq!(day2.rows[0].end_utc_ms - day2.rows[0].start_utc_ms, 60_000);
}

// Check 15: adjustable AFK threshold from unchanged idle evidence
#[test]
fn check_15_adjustable_afk_threshold_unchanged_evidence() {
    let mut storage = Storage::open_in_memory().unwrap();
    let pc = uid("pc");
    storage
        .ensure_device(pc, Platform::Windows, "pc", BASE_UTC_MS)
        .unwrap();
    let ps = storage
        .ensure_stream(pc, "presence", StreamKind::Presence)
        .unwrap();
    let pg = storage
        .open_generation(ps, "b", "s", ClockBasis::Monotonic, BASE_UTC_MS)
        .unwrap();

    storage
        .ingest(
            &make_batch(
                pg,
                1,
                vec![
                    span_estimated(0, 5_000, "input_seen", None, "sample_window"),
                    span_observed(5_000, 20_000, "no_input", None),
                ],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();
    storage
        .ingest(
            &make_batch(
                pg,
                2,
                vec![span_observed(20_000, 195_000, "no_input", None)],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();

    let rows = intervals_of(&storage, pg);
    assert_eq!(
        rows,
        vec![
            (0, 5_000, "estimated".to_string(), None),
            (5_000, 195_000, "observed".to_string(), None),
        ]
    );
    let no_input: Vec<(i64, i64)> = storage
        .connection()
        .prepare("SELECT start_offset_ms, end_offset_ms FROM intervals WHERE generation_id = ?1 AND state_key = 'no_input'")
        .unwrap()
        .query_map(params![pg.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let afk = |threshold: i64| {
        let filtered: Vec<(i64, i64)> = no_input
            .iter()
            .copied()
            .filter(|(a, b)| b - a >= threshold)
            .collect();
        algebra::total_duration_ms(&filtered)
    };
    assert_eq!(afk(180_000), 190_000);
    assert_eq!(afk(240_000), 0);
}

// Check 16: disabled device and missing foreign key rejected
#[test]
fn check_16_disabled_device_and_missing_fk_rejected() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (pc, _s, g) = setup_basic_stream(&mut storage);
    storage
        .connection()
        .execute(
            "UPDATE devices SET enabled = 0 WHERE device_id = ?1",
            params![pc.to_string()],
        )
        .unwrap();
    assert_eq!(
        storage
            .ingest(
                &make_batch(
                    g,
                    1,
                    vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
                    vec![],
                    ""
                ),
                BASE_UTC_MS
            )
            .unwrap_err(),
        IngestError::DisabledSource
    );
    assert!(
        storage
            .connection()
            .execute(
                "INSERT INTO streams (device_id, stream_key, kind) VALUES (?1, 'x', 'foreground')",
                params![uid("missing").to_string()],
            )
            .is_err()
    );
}

// Check 17: database integrity and foreign keys
#[test]
fn check_17_database_integrity_and_foreign_keys() {
    let mut storage = Storage::open_in_memory().unwrap();
    let (_pc, _s, g) = setup_basic_stream(&mut storage);
    storage
        .ingest(
            &make_batch(
                g,
                1,
                vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
                vec![],
                "",
            ),
            BASE_UTC_MS,
        )
        .unwrap();
    let health = storage.health(true).unwrap();
    assert_eq!(health.integrity_ok, Some(true));
}

// Check 18: committed sequence and duplicate receipt survive reopen
#[test]
fn check_18_committed_sequence_and_receipt_survive_reopen() {
    let db = temp_db_path("check18");
    let g = {
        let mut storage = Storage::open(&db).unwrap();
        let (_pc, _s, g) = setup_basic_stream(&mut storage);
        storage
            .ingest(
                &make_batch(
                    g,
                    1,
                    vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
                    vec![],
                    "reopen",
                ),
                BASE_UTC_MS,
            )
            .unwrap();
        g
    };

    let mut reopened = Storage::open(&db).unwrap();
    let dup = reopened
        .ingest(
            &make_batch(
                g,
                1,
                vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
                vec![],
                "reopen",
            ),
            BASE_UTC_MS,
        )
        .unwrap();
    assert!(dup.duplicate);
    drop(reopened);
    cleanup_db(&db);
}

// Check 19: SQLite online backup, count consistency, and export_jsonl
#[test]
fn check_19_sqlite_online_backup_and_export() {
    let db = temp_db_path("check19");
    let bak = temp_db_path("check19-bak");
    let export_path = temp_db_path("check19-export.jsonl");
    {
        let mut storage = Storage::open(&db).unwrap();
        let (_pc, _s, g) = setup_basic_stream(&mut storage);
        storage
            .ingest(
                &make_batch(
                    g,
                    1,
                    vec![span_observed(0, 30_000, "focused", Some("app:editor"))],
                    vec![],
                    "",
                ),
                BASE_UTC_MS,
            )
            .unwrap();
        assert!(storage.backup_to(&bak).unwrap());
        let (intervals_exp, markers_exp) = storage
            .export_jsonl(BASE_UTC_MS, BASE_UTC_MS + 30_000, &export_path)
            .unwrap();
        assert_eq!(intervals_exp, 1);
        assert_eq!(markers_exp, 0);
    }
    let restored = Storage::open(&bak).unwrap();
    let page = restored
        .timeline(BASE_UTC_MS, BASE_UTC_MS + 30_000, None, 100, None)
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    drop(restored);
    let exported = std::fs::read_to_string(&export_path).unwrap();
    assert!(!exported.contains("payload_digest"));
    assert!(exported.contains("app:editor"));
    cleanup_db(&db);
    cleanup_db(&bak);
    let _ = std::fs::remove_file(&export_path);
}

fn ensure_kill_writer_binary() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let bin_name = if cfg!(windows) {
        "kill_writer.exe"
    } else {
        "kill_writer"
    };
    let candidate = workspace_root
        .join("target")
        .join("debug")
        .join("examples")
        .join(bin_name);
    if candidate.exists() {
        return candidate;
    }

    let out = Command::new("cargo")
        .current_dir(workspace_root)
        .args([
            "build",
            "-p",
            "lifeos-storage",
            "--example",
            "kill_writer",
            "--quiet",
            "--message-format=json",
        ])
        .output()
        .expect("build kill_writer example");
    assert!(
        out.status.success(),
        "kill_writer example build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
            && val.get("reason").and_then(|r| r.as_str()) == Some("compiler-artifact")
            && val
                .get("target")
                .and_then(|t| t.get("name"))
                .and_then(|n| n.as_str())
                == Some("kill_writer")
            && let Some(exe) = val.get("executable").and_then(|e| e.as_str())
        {
            return PathBuf::from(exe);
        }
    }
    assert!(candidate.exists(), "missing {}", candidate.display());
    candidate
}

fn run_and_kill_writer(db: &Path, gen_id: Uuid, batch_id: Uuid, mode: &str, expected_msg: &str) {
    let bin = ensure_kill_writer_binary();
    let mut child = Command::new(bin)
        .arg(db)
        .arg(gen_id.to_string())
        .arg(batch_id.to_string())
        .arg(mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kill_writer");

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read child signal");
    assert_eq!(line.trim(), expected_msg);

    child.kill().expect("kill child");
    let _ = child.wait();
}

// Check 20 & 21: killed writer before commit (rollback) and after commit before ACK (idempotent retry)
#[test]
fn check_20_and_21_kill_writer_before_and_after_commit() {
    let db = temp_db_path("check20-21");
    let (g, b2_id) = {
        let mut storage = Storage::open(&db).unwrap();
        let (_pc, _s, g) = setup_basic_stream(&mut storage);
        storage
            .ingest(
                &make_batch(
                    g,
                    1,
                    vec![span_observed(0, 10_000, "focused", Some("app:editor"))],
                    vec![],
                    "",
                ),
                BASE_UTC_MS,
            )
            .unwrap();
        (g, uid("kill-batch-2"))
    };

    // Check 20: kill before commit
    run_and_kill_writer(&db, g, b2_id, "before-commit", "READY");
    {
        let storage = Storage::open(&db).unwrap();
        assert!(storage.health(true).unwrap().integrity_ok == Some(true));
        assert_eq!(
            intervals_of(&storage, g),
            vec![(
                0,
                10_000,
                "observed".to_string(),
                Some("app:editor".to_string())
            )]
        );
        let last_seq: i64 = storage
            .connection()
            .query_row(
                "SELECT last_sequence FROM generations WHERE generation_id = ?1",
                params![g.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(last_seq, 1);
    }

    // Check 21: kill after commit, before ACK
    run_and_kill_writer(&db, g, b2_id, "after-commit", "COMMITTED");
    {
        let mut storage = Storage::open(&db).unwrap();
        assert!(storage.health(true).unwrap().integrity_ok == Some(true));
        assert_eq!(
            intervals_of(&storage, g),
            vec![(
                0,
                20_000,
                "observed".to_string(),
                Some("app:editor".to_string())
            )]
        );
        let retry = make_batch(
            g,
            2,
            vec![span_observed(10_000, 20_000, "focused", Some("app:editor"))],
            vec![],
            "",
        );
        let retry_same_id = Batch {
            batch_id: b2_id,
            ..retry
        };
        let ack = storage.ingest(&retry_same_id, BASE_UTC_MS).unwrap();
        assert!(ack.duplicate);
        assert_eq!(ack.committed_offset_ms, 20_000);
    }

    cleanup_db(&db);
}
