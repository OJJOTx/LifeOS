use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Duration;

use lifeos_contracts::{
    Ack, Batch, ClockBasis, CloseReason, Coverage, DailyPlanSpec, FusionIntervalRow, HealthReport,
    IngestError, MAX_TIMELINE_LIMIT, MIN_SQLITE_VERSION_NUMBER, ManualRecord, OverrideRecord,
    PlanOutcomeSpec, Platform, StreamHealth, StreamKind, TimelinePage, TimelineRow,
    WallpaperOwnershipRecord,
};
use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

pub mod algebra;
pub mod v3_store;

const MIGRATION_001: &str = include_str!("../migrations/001_initial.sql");
const MIGRATION_002: &str = include_str!("../migrations/002_v1_plans_and_rules.sql");
const MIGRATION_003: &str = include_str!("../migrations/003_v2_sync_and_automation.sql");
const MIGRATION_004: &str = include_str!("../migrations/004_v3_repair_tasks_actors_fences.sql");
const SCHEMA_VERSION: i32 = 4;

pub struct Storage {
    conn: Connection,
    db_path: Option<std::path::PathBuf>,
}

impl Storage {
    pub fn open(path: &Path) -> Result<Self, IngestError> {
        ensure_sqlite_version()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| IngestError::Storage(format!("create db dir failed: {e}")))?;
        }
        let conn = Connection::open(path).map_err(map_sqlite_err)?;
        configure_writer_connection(&conn, true)?;
        apply_migrations(&conn, Some(path))?;
        Ok(Self {
            conn,
            db_path: Some(path.to_path_buf()),
        })
    }

    pub fn open_in_memory() -> Result<Self, IngestError> {
        ensure_sqlite_version()?;
        let conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_writer_connection(&conn, false)?;
        apply_migrations(&conn, None)?;
        Ok(Self {
            conn,
            db_path: None,
        })
    }

    pub fn open_readonly(path: &Path) -> Result<Connection, IngestError> {
        ensure_sqlite_version()?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags).map_err(map_sqlite_err)?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA query_only = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(map_sqlite_err)?;
        Ok(conn)
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn sqlite_version() -> &'static str {
        rusqlite::version()
    }

    pub fn sqlite_version_number() -> i32 {
        rusqlite::version_number()
    }

    pub fn sqlite_source_id(&self) -> Result<String, IngestError> {
        self.conn
            .query_row("SELECT sqlite_source_id()", [], |r| r.get(0))
            .map_err(map_sqlite_err)
    }

    pub fn ensure_device(
        &mut self,
        device_id: Uuid,
        platform: Platform,
        label: &str,
        enrolled_utc_ms: i64,
    ) -> Result<(), IngestError> {
        let id_str = device_id.to_string();
        let existing: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT platform, label FROM devices WHERE device_id = ?1",
                params![&id_str],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        match existing {
            Some((existing_platform, existing_label)) => {
                if existing_platform != platform.as_str() {
                    return Err(IngestError::Invalid {
                        code: "DEVICE_PLATFORM_MISMATCH",
                        detail: "existing device has different platform".to_string(),
                    });
                }
                if existing_label != label {
                    self.conn
                        .execute(
                            "UPDATE devices SET label = ?1 WHERE device_id = ?2",
                            params![label, &id_str],
                        )
                        .map_err(map_sqlite_err)?;
                }
            }
            None => {
                self.conn
                    .execute(
                        "INSERT INTO devices (device_id, platform, label, enrolled_utc_ms)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![&id_str, platform.as_str(), label, enrolled_utc_ms],
                    )
                    .map_err(map_sqlite_err)?;
            }
        }
        Ok(())
    }

    pub fn ensure_stream(
        &mut self,
        device_id: Uuid,
        stream_key: &str,
        kind: StreamKind,
    ) -> Result<i64, IngestError> {
        let dev_str = device_id.to_string();
        let existing: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT stream_id, kind FROM streams WHERE device_id = ?1 AND stream_key = ?2",
                params![&dev_str, stream_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        match existing {
            Some((stream_id, existing_kind)) => {
                if existing_kind != kind.as_str() {
                    return Err(IngestError::Invalid {
                        code: "STREAM_KIND_MISMATCH",
                        detail: format!(
                            "stream '{}' exists with kind '{}', requested '{}'",
                            stream_key,
                            existing_kind,
                            kind.as_str()
                        ),
                    });
                }
                Ok(stream_id)
            }
            None => self
                .conn
                .query_row(
                    "INSERT INTO streams (device_id, stream_key, kind)
                     VALUES (?1, ?2, ?3)
                     RETURNING stream_id",
                    params![&dev_str, stream_key, kind.as_str()],
                    |r| r.get(0),
                )
                .map_err(map_sqlite_err),
        }
    }

    pub fn open_generation(
        &mut self,
        stream_id: i64,
        boot_key: &str,
        session_key: &str,
        clock_basis: ClockBasis,
        anchor_utc_ms: i64,
    ) -> Result<Uuid, IngestError> {
        let gen_id = Uuid::new_v4();
        self.open_generation_with_id(
            gen_id,
            stream_id,
            boot_key,
            session_key,
            clock_basis,
            anchor_utc_ms,
        )?;
        Ok(gen_id)
    }

    pub fn open_generation_with_id(
        &mut self,
        generation_id: Uuid,
        stream_id: i64,
        boot_key: &str,
        session_key: &str,
        clock_basis: ClockBasis,
        anchor_utc_ms: i64,
    ) -> Result<(), IngestError> {
        self.conn
            .execute(
                "INSERT INTO generations
                 (generation_id, stream_id, boot_key, session_key, clock_basis, anchor_utc_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    generation_id.to_string(),
                    stream_id,
                    boot_key,
                    session_key,
                    clock_basis.as_str(),
                    anchor_utc_ms
                ],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn close_generation(
        &mut self,
        generation_id: Uuid,
        reason: CloseReason,
        closed_offset_ms: Option<i64>,
    ) -> Result<bool, IngestError> {
        let gen_str = generation_id.to_string();
        let changed = match closed_offset_ms {
            Some(off) => self
                .conn
                .execute(
                    "UPDATE generations
                     SET closed_offset_ms = ?1, close_reason = ?2
                     WHERE generation_id = ?3 AND closed_offset_ms IS NULL",
                    params![off, reason.as_str(), &gen_str],
                )
                .map_err(map_sqlite_err)?,
            None => self
                .conn
                .execute(
                    "UPDATE generations
                     SET closed_offset_ms = max(
                             covered_until_offset_ms,
                             coalesce((SELECT max(offset_ms) FROM event_markers m
                                       WHERE m.generation_id = generations.generation_id), 0)
                         ),
                         close_reason = ?1
                     WHERE generation_id = ?2 AND closed_offset_ms IS NULL",
                    params![reason.as_str(), &gen_str],
                )
                .map_err(map_sqlite_err)?,
        };
        Ok(changed > 0)
    }

    pub fn close_all_open_generations(
        &mut self,
        reason: CloseReason,
    ) -> Result<usize, IngestError> {
        let changed = self
            .conn
            .execute(
                "UPDATE generations
                 SET closed_offset_ms = max(
                         covered_until_offset_ms,
                         coalesce((SELECT max(offset_ms) FROM event_markers m
                                   WHERE m.generation_id = generations.generation_id), 0)
                     ),
                     close_reason = ?1
                 WHERE closed_offset_ms IS NULL",
                params![reason.as_str()],
            )
            .map_err(map_sqlite_err)?;
        Ok(changed)
    }

    pub fn ingest(&mut self, batch: &Batch, now_utc_ms: i64) -> Result<Ack, IngestError> {
        let mut noop = || {};
        self.ingest_with_hook(batch, now_utc_ms, &mut noop)
    }

    #[doc(hidden)]
    pub fn ingest_with_hook(
        &mut self,
        batch: &Batch,
        now_utc_ms: i64,
        before_commit: &mut dyn FnMut(),
    ) -> Result<Ack, IngestError> {
        let digest = batch.digest()?;
        let gen_str = batch.generation_id.to_string();
        let batch_str = batch.batch_id.to_string();

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        struct GenRow {
            stream_id: i64,
            anchor_utc_ms: i64,
            covered_until: i64,
            last_sequence: u64,
            closed_offset_ms: Option<i64>,
            stream_enabled: i64,
            device_enabled: i64,
        }

        let gen_row: Option<GenRow> = tx
            .query_row(
                "SELECT g.stream_id, g.anchor_utc_ms, g.covered_until_offset_ms,
                        g.last_sequence, g.closed_offset_ms,
                        s.enabled, d.enabled
                 FROM generations g
                 JOIN streams s ON s.stream_id = g.stream_id
                 JOIN devices d ON d.device_id = s.device_id
                 WHERE g.generation_id = ?1",
                params![&gen_str],
                |r| {
                    Ok(GenRow {
                        stream_id: r.get(0)?,
                        anchor_utc_ms: r.get(1)?,
                        covered_until: r.get(2)?,
                        last_sequence: r.get::<_, i64>(3)? as u64,
                        closed_offset_ms: r.get(4)?,
                        stream_enabled: r.get(5)?,
                        device_enabled: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let GenRow {
            stream_id,
            anchor_utc_ms,
            covered_until,
            last_sequence,
            closed_offset_ms,
            stream_enabled,
            device_enabled,
        } = gen_row.ok_or(IngestError::UnknownGeneration)?;

        if stream_enabled == 0 || device_enabled == 0 {
            return Err(IngestError::DisabledSource);
        }

        let existing_receipt: Option<(String, Vec<u8>)> = tx
            .query_row(
                "SELECT batch_id, payload_digest
                 FROM ingest_receipts
                 WHERE generation_id = ?1 AND sequence = ?2",
                params![&gen_str, batch.sequence as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some((rec_batch_id, rec_digest)) = existing_receipt {
            if rec_batch_id == batch_str && rec_digest.as_slice() == digest.as_slice() {
                let committed_offset = batch
                    .spans
                    .last()
                    .map(|s| s.end_offset_ms)
                    .unwrap_or(covered_until);
                tx.commit().map_err(map_sqlite_err)?;
                return Ok(Ack {
                    generation_id: batch.generation_id,
                    sequence: batch.sequence,
                    batch_id: batch.batch_id,
                    committed_offset_ms: committed_offset,
                    duplicate: true,
                });
            }
            return Err(IngestError::Conflict);
        }

        if batch.sequence <= last_sequence {
            return Err(IngestError::StaleSequence);
        }
        if batch.sequence != last_sequence + 1 {
            return Err(IngestError::OutOfOrder {
                expected: last_sequence + 1,
            });
        }
        if closed_offset_ms.is_some() {
            return Err(IngestError::GenerationClosed);
        }

        let stream_kind_str: String = tx
            .query_row(
                "SELECT kind FROM streams WHERE stream_id = ?1",
                params![stream_id],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;

        let mut cursor = covered_until;
        for span in &batch.spans {
            if span.start_offset_ms != cursor {
                return Err(IngestError::Invalid {
                    code: "NONCONTIGUOUS_APPEND",
                    detail: format!(
                        "expected start_offset_ms {}, got {}",
                        cursor, span.start_offset_ms
                    ),
                });
            }
            let span_start_utc =
                anchor_utc_ms
                    .checked_add(span.start_offset_ms)
                    .ok_or_else(|| IngestError::Invalid {
                        code: "UTC_OVERFLOW",
                        detail: "anchor_utc_ms + start_offset_ms overflow".to_string(),
                    })?;
            let span_end_utc = anchor_utc_ms
                .checked_add(span.end_offset_ms)
                .ok_or_else(|| IngestError::Invalid {
                    code: "UTC_OVERFLOW",
                    detail: "anchor_utc_ms + end_offset_ms overflow".to_string(),
                })?;
            let fenced: Option<String> = tx
                .query_row(
                    "SELECT fence_id FROM deletion_fences
                     WHERE (stream_kind IS NULL OR stream_kind = ?1)
                       AND to_utc_ms > ?2 AND from_utc_ms < ?3
                     LIMIT 1",
                    params![&stream_kind_str, span_start_utc, span_end_utc],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sqlite_err)?;
            if fenced.is_some() {
                return Err(IngestError::Invalid {
                    code: "DELETION_FENCED",
                    detail: "span overlaps a deleted/fenced time range".to_string(),
                });
            }

            let payload_json = span.canonical_payload_json()?;
            struct PrevInterval {
                interval_id: i64,
                coverage: String,
                state_key: Option<String>,
                subject_key: Option<String>,
                payload_version: u32,
                payload_json: String,
                reason: Option<String>,
            }

            let prev: Option<PrevInterval> = tx
                .query_row(
                    "SELECT interval_id, coverage, state_key, subject_key,
                            payload_version, payload_json, reason
                     FROM intervals
                     WHERE generation_id = ?1 AND end_offset_ms = ?2
                     ORDER BY start_offset_ms DESC LIMIT 1",
                    params![&gen_str, cursor],
                    |r| {
                        Ok(PrevInterval {
                            interval_id: r.get(0)?,
                            coverage: r.get(1)?,
                            state_key: r.get(2)?,
                            subject_key: r.get(3)?,
                            payload_version: r.get(4)?,
                            payload_json: r.get(5)?,
                            reason: r.get(6)?,
                        })
                    },
                )
                .optional()
                .map_err(map_sqlite_err)?;

            let can_extend = matches!(
                prev,
                Some(ref p)
                    if p.coverage == span.coverage.as_str()
                        && p.state_key == span.state_key
                        && p.subject_key == span.subject_key
                        && p.payload_version == span.payload_version
                        && p.payload_json == payload_json
                        && p.reason == span.reason
            );

            let end_utc_ms = anchor_utc_ms
                .checked_add(span.end_offset_ms)
                .ok_or_else(|| IngestError::Invalid {
                    code: "UTC_OVERFLOW",
                    detail: "anchor_utc_ms + end_offset_ms overflow".to_string(),
                })?;

            if can_extend {
                let interval_id = prev.expect("checked Some").interval_id;
                tx.execute(
                    "UPDATE intervals
                     SET end_offset_ms = ?1, end_utc_ms = ?2
                     WHERE interval_id = ?3",
                    params![span.end_offset_ms, end_utc_ms, interval_id],
                )
                .map_err(map_sqlite_err)?;
            } else {
                let start_utc_ms =
                    anchor_utc_ms
                        .checked_add(span.start_offset_ms)
                        .ok_or_else(|| IngestError::Invalid {
                            code: "UTC_OVERFLOW",
                            detail: "anchor_utc_ms + start_offset_ms overflow".to_string(),
                        })?;
                tx.execute(
                    "INSERT INTO intervals
                     (stream_id, generation_id, start_offset_ms, end_offset_ms,
                      start_utc_ms, end_utc_ms, coverage, state_key, subject_key,
                      payload_version, payload_json, reason)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        stream_id,
                        &gen_str,
                        span.start_offset_ms,
                        span.end_offset_ms,
                        start_utc_ms,
                        end_utc_ms,
                        span.coverage.as_str(),
                        &span.state_key,
                        &span.subject_key,
                        span.payload_version,
                        &payload_json,
                        &span.reason
                    ],
                )
                .map_err(map_sqlite_err)?;
            }
            cursor = span.end_offset_ms;
        }

        for marker in &batch.markers {
            if marker.offset_ms < 0 || marker.offset_ms > cursor {
                return Err(IngestError::Invalid {
                    code: "MARKER_OUTSIDE_COVERAGE",
                    detail: format!(
                        "marker offset {} outside generation coverage 0..={}",
                        marker.offset_ms, cursor
                    ),
                });
            }
            let utc_ms = anchor_utc_ms.checked_add(marker.offset_ms).ok_or_else(|| {
                IngestError::Invalid {
                    code: "UTC_OVERFLOW",
                    detail: "marker utc overflow".to_string(),
                }
            })?;
            let payload_json = marker.canonical_payload_json()?;
            tx.execute(
                "INSERT INTO event_markers
                 (event_id, generation_id, stream_id, offset_ms, utc_ms,
                  event_type, payload_version, payload_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    marker.event_id.to_string(),
                    &gen_str,
                    stream_id,
                    marker.offset_ms,
                    utc_ms,
                    &marker.event_type,
                    marker.payload_version,
                    &payload_json
                ],
            )
            .map_err(map_sqlite_err)?;
        }

        tx.execute(
            "INSERT INTO ingest_receipts
             (generation_id, sequence, batch_id, payload_digest, received_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &gen_str,
                batch.sequence as i64,
                &batch_str,
                digest.as_slice(),
                now_utc_ms
            ],
        )
        .map_err(map_sqlite_err)?;

        before_commit();
        tx.commit().map_err(map_sqlite_err)?;

        Ok(Ack {
            generation_id: batch.generation_id,
            sequence: batch.sequence,
            batch_id: batch.batch_id,
            committed_offset_ms: cursor,
            duplicate: false,
        })
    }

    pub fn timeline(
        &self,
        from_utc_ms: i64,
        to_utc_ms: i64,
        kind: Option<StreamKind>,
        limit: u32,
        after_interval_id: Option<i64>,
    ) -> Result<TimelinePage, IngestError> {
        timeline_on_conn(
            &self.conn,
            from_utc_ms,
            to_utc_ms,
            kind,
            limit,
            after_interval_id,
        )
    }

    pub fn health(&self, integrity_check: bool) -> Result<HealthReport, IngestError> {
        let user_version: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(map_sqlite_err)?;
        let source_id = self.sqlite_source_id()?;
        let db_size_bytes = match self.db_path {
            Some(ref p) => std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
            None => 0,
        };
        let last_commit_utc_ms: Option<i64> = self
            .conn
            .query_row(
                "SELECT max(received_utc_ms) FROM ingest_receipts",
                [],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;

        let integrity_ok = if integrity_check {
            let integrity: String = self
                .conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .map_err(map_sqlite_err)?;
            let fk_violation: Option<String> = self
                .conn
                .query_row("PRAGMA foreign_key_check", [], |r| r.get(0))
                .optional()
                .map_err(map_sqlite_err)?;
            Some(integrity == "ok" && fk_violation.is_none())
        } else {
            None
        };

        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.stream_id, s.stream_key, s.kind,
                        g.generation_id, g.covered_until_offset_ms, g.last_sequence,
                        (SELECT count(*) FROM intervals i WHERE i.stream_id = s.stream_id)
                 FROM streams s
                 LEFT JOIN generations g
                   ON g.stream_id = s.stream_id AND g.closed_offset_ms IS NULL
                 ORDER BY s.stream_id ASC",
            )
            .map_err(map_sqlite_err)?;

        let streams = stmt
            .query_map([], |r| {
                let kind_str: String = r.get(2)?;
                let gen_str: Option<String> = r.get(3)?;
                let covered: Option<i64> = r.get(4)?;
                let last_seq: Option<i64> = r.get(5)?;
                let count: i64 = r.get(6)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    kind_str,
                    gen_str,
                    covered,
                    last_seq,
                    count,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut out = Vec::with_capacity(streams.len());
        for (stream_id, stream_key, kind_str, gen_str, covered, last_seq, interval_count) in streams
        {
            let kind = StreamKind::from_db_str(&kind_str).ok_or_else(|| {
                IngestError::Storage(format!("unknown stream kind in DB: {kind_str}"))
            })?;
            let open_generation_id = gen_str
                .as_deref()
                .map(Uuid::parse_str)
                .transpose()
                .map_err(|e| IngestError::Storage(format!("invalid generation UUID: {e}")))?;
            out.push(StreamHealth {
                stream_id,
                stream_key,
                kind,
                open_generation_id,
                covered_until_offset_ms: covered,
                last_sequence: last_seq.map(|v| v as u64),
                interval_count,
            });
        }

        Ok(HealthReport {
            sqlite_version: Self::sqlite_version().to_string(),
            sqlite_version_number: Self::sqlite_version_number(),
            sqlite_source_id: source_id,
            schema_user_version: user_version,
            db_size_bytes,
            last_commit_utc_ms,
            integrity_ok,
            streams: out,
        })
    }

    pub fn backup_to(&self, dest_path: &Path) -> Result<bool, IngestError> {
        backup_connection_to(&self.conn, dest_path)
    }

    pub fn export_jsonl(
        &self,
        from_utc_ms: i64,
        to_utc_ms: i64,
        dest_path: &Path,
    ) -> Result<(usize, usize), IngestError> {
        if to_utc_ms <= from_utc_ms {
            return Err(IngestError::Invalid {
                code: "INVALID_RANGE",
                detail: "to_utc_ms must be > from_utc_ms".to_string(),
            });
        }
        if let Some(parent) = dest_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| IngestError::Storage(format!("create export dir failed: {e}")))?;
        }

        #[derive(Serialize)]
        struct ExportInterval<'a> {
            record_type: &'static str,
            interval_id: i64,
            stream_key: &'a str,
            kind: &'a str,
            generation_id: &'a str,
            start_utc_ms: i64,
            end_utc_ms: i64,
            coverage: &'a str,
            state_key: Option<&'a str>,
            subject_key: Option<&'a str>,
            payload_version: u32,
            payload_json: &'a str,
            reason: Option<&'a str>,
        }

        #[derive(Serialize)]
        struct ExportMarker<'a> {
            record_type: &'static str,
            event_id: &'a str,
            stream_key: &'a str,
            kind: &'a str,
            generation_id: &'a str,
            utc_ms: i64,
            event_type: &'a str,
            payload_version: u32,
            payload_json: &'a str,
        }

        let file = File::create(dest_path)
            .map_err(|e| IngestError::Storage(format!("create export file failed: {e}")))?;
        let mut writer = BufWriter::new(file);

        let mut interval_stmt = self
            .conn
            .prepare(
                "SELECT i.interval_id, s.stream_key, s.kind, i.generation_id,
                        max(i.start_utc_ms, ?1) AS clipped_start,
                        min(i.end_utc_ms, ?2) AS clipped_end,
                        i.coverage, i.state_key, i.subject_key, i.payload_version,
                        i.payload_json, i.reason
                 FROM intervals i
                 JOIN streams s ON s.stream_id = i.stream_id
                 WHERE i.end_utc_ms > ?1 AND i.start_utc_ms < ?2
                 ORDER BY clipped_start ASC, i.interval_id ASC",
            )
            .map_err(map_sqlite_err)?;

        let mut intervals_exported = 0usize;
        let mut rows = interval_stmt
            .query(params![from_utc_ms, to_utc_ms])
            .map_err(map_sqlite_err)?;
        while let Some(r) = rows.next().map_err(map_sqlite_err)? {
            let interval_id: i64 = r.get(0).map_err(map_sqlite_err)?;
            let stream_key: String = r.get(1).map_err(map_sqlite_err)?;
            let kind: String = r.get(2).map_err(map_sqlite_err)?;
            let generation_id: String = r.get(3).map_err(map_sqlite_err)?;
            let start_utc_ms: i64 = r.get(4).map_err(map_sqlite_err)?;
            let end_utc_ms: i64 = r.get(5).map_err(map_sqlite_err)?;
            let coverage: String = r.get(6).map_err(map_sqlite_err)?;
            let state_key: Option<String> = r.get(7).map_err(map_sqlite_err)?;
            let subject_key: Option<String> = r.get(8).map_err(map_sqlite_err)?;
            let payload_version: u32 = r.get(9).map_err(map_sqlite_err)?;
            let payload_json: String = r.get(10).map_err(map_sqlite_err)?;
            let reason: Option<String> = r.get(11).map_err(map_sqlite_err)?;

            let rec = ExportInterval {
                record_type: "interval",
                interval_id,
                stream_key: &stream_key,
                kind: &kind,
                generation_id: &generation_id,
                start_utc_ms,
                end_utc_ms,
                coverage: &coverage,
                state_key: state_key.as_deref(),
                subject_key: subject_key.as_deref(),
                payload_version,
                payload_json: &payload_json,
                reason: reason.as_deref(),
            };
            serde_json::to_writer(&mut writer, &rec)
                .map_err(|e| IngestError::Storage(format!("serialize export interval: {e}")))?;
            writer
                .write_all(b"\n")
                .map_err(|e| IngestError::Storage(format!("write export newline: {e}")))?;
            intervals_exported += 1;
        }

        let mut marker_stmt = self
            .conn
            .prepare(
                "SELECT m.event_id, s.stream_key, s.kind, m.generation_id, m.utc_ms,
                        m.event_type, m.payload_version, m.payload_json
                 FROM event_markers m
                 JOIN streams s ON s.stream_id = m.stream_id
                 WHERE m.utc_ms >= ?1 AND m.utc_ms < ?2
                 ORDER BY m.utc_ms ASC, m.event_id ASC",
            )
            .map_err(map_sqlite_err)?;

        let mut markers_exported = 0usize;
        let mut mrows = marker_stmt
            .query(params![from_utc_ms, to_utc_ms])
            .map_err(map_sqlite_err)?;
        while let Some(r) = mrows.next().map_err(map_sqlite_err)? {
            let event_id: String = r.get(0).map_err(map_sqlite_err)?;
            let stream_key: String = r.get(1).map_err(map_sqlite_err)?;
            let kind: String = r.get(2).map_err(map_sqlite_err)?;
            let generation_id: String = r.get(3).map_err(map_sqlite_err)?;
            let utc_ms: i64 = r.get(4).map_err(map_sqlite_err)?;
            let event_type: String = r.get(5).map_err(map_sqlite_err)?;
            let payload_version: u32 = r.get(6).map_err(map_sqlite_err)?;
            let payload_json: String = r.get(7).map_err(map_sqlite_err)?;

            let rec = ExportMarker {
                record_type: "marker",
                event_id: &event_id,
                stream_key: &stream_key,
                kind: &kind,
                generation_id: &generation_id,
                utc_ms,
                event_type: &event_type,
                payload_version,
                payload_json: &payload_json,
            };
            serde_json::to_writer(&mut writer, &rec)
                .map_err(|e| IngestError::Storage(format!("serialize export marker: {e}")))?;
            writer
                .write_all(b"\n")
                .map_err(|e| IngestError::Storage(format!("write export newline: {e}")))?;
            markers_exported += 1;
        }

        writer
            .flush()
            .map_err(|e| IngestError::Storage(format!("flush export file: {e}")))?;
        Ok((intervals_exported, markers_exported))
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, IngestError> {
        self.conn
            .query_row(
                "SELECT value_json FROM settings WHERE setting_key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)
    }

    pub fn set_setting(
        &mut self,
        key: &str,
        value_json: &str,
        now_utc_ms: i64,
    ) -> Result<(), IngestError> {
        self.conn
            .execute(
                "INSERT INTO settings (setting_key, value_json, updated_utc_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(setting_key) DO UPDATE SET
                   value_json = excluded.value_json,
                   updated_utc_ms = excluded.updated_utc_ms",
                params![key, value_json, now_utc_ms],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn get_latest_rules(&self) -> Result<Option<(u64, String)>, IngestError> {
        self.conn
            .query_row(
                "SELECT revision, rules_json FROM rule_revisions ORDER BY revision DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)
    }

    pub fn save_rules(
        &mut self,
        expected_revision: Option<u64>,
        rules_json: &str,
        now_utc_ms: i64,
    ) -> Result<u64, IngestError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let current: Option<u64> = tx
            .query_row("SELECT max(revision) FROM rule_revisions", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .map_err(map_sqlite_err)?
            .map(|v| v as u64);

        if let Some(exp) = expected_revision
            && current != Some(exp)
        {
            return Err(IngestError::Conflict);
        }
        let next_rev = current.unwrap_or(0) + 1;
        tx.execute(
            "INSERT INTO rule_revisions (revision, rules_json, updated_utc_ms) VALUES (?1, ?2, ?3)",
            params![next_rev as i64, rules_json, now_utc_ms],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(next_rev)
    }

    pub fn get_plan(&self, local_date: &str) -> Result<Option<DailyPlanSpec>, IngestError> {
        let row: Option<(String, u64, String, i64)> = self
            .conn
            .query_row(
                "SELECT plan_id, revision, plan_json, finalized
                 FROM daily_plans WHERE local_date = ?1",
                params![local_date],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let Some((plan_id_str, revision, plan_json, finalized)) = row else {
            return Ok(None);
        };
        let mut plan: DailyPlanSpec = serde_json::from_str(&plan_json).map_err(|e| {
            IngestError::Storage(format!("corrupt daily_plan json for {local_date}: {e}"))
        })?;
        plan.revision = revision;
        plan.finalized = finalized != 0;

        let mut stmt = self
            .conn
            .prepare(
                "SELECT task_id, source_app, weight, progress, public_alias,
                        alias_approved, status_text, source_revision
                 FROM plan_outcomes WHERE plan_id = ?1 ORDER BY task_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let outcomes = stmt
            .query_map(params![&plan_id_str], |r| {
                Ok(PlanOutcomeSpec {
                    task_id: r.get(0)?,
                    source_app: r.get(1)?,
                    weight: r.get(2)?,
                    progress: r.get(3)?,
                    public_alias: r.get(4)?,
                    alias_approved: r.get::<_, i64>(5)? != 0,
                    status_text: r.get(6)?,
                    source_revision: r.get::<_, i64>(7)? as u64,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        plan.outcomes = outcomes;
        Ok(Some(plan))
    }

    pub fn upsert_plan(
        &mut self,
        expected_revision: Option<u64>,
        plan: &DailyPlanSpec,
        now_utc_ms: i64,
    ) -> Result<DailyPlanSpec, IngestError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        let existing: Option<(String, u64, i64)> = tx
            .query_row(
                "SELECT plan_id, revision, finalized FROM daily_plans WHERE local_date = ?1",
                params![&plan.local_date],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64, r.get(2)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let (plan_id_str, next_rev) = match existing {
            Some((pid, cur_rev, finalized)) => {
                if expected_revision != Some(cur_rev) {
                    return Err(IngestError::Conflict);
                }
                if finalized != 0 {
                    return Err(IngestError::Invalid {
                        code: "PLAN_FINALIZED",
                        detail: "cannot edit finalized plan without explicit unfinalize"
                            .to_string(),
                    });
                }
                (pid, cur_rev + 1)
            }
            None => {
                if let Some(exp) = expected_revision
                    && exp != 0
                {
                    return Err(IngestError::Conflict);
                }
                (plan.plan_id.to_string(), 1)
            }
        };

        let mut stored = plan.clone();
        stored.plan_id = Uuid::parse_str(&plan_id_str)
            .map_err(|e| IngestError::Storage(format!("invalid plan_id in db: {e}")))?;
        stored.revision = next_rev;
        let json = serde_json::to_string(&stored)
            .map_err(|e| IngestError::Storage(format!("serialize plan: {e}")))?;

        tx.execute(
            "INSERT INTO daily_plans (plan_id, local_date, timezone, revision, plan_json, finalized, updated_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(local_date) DO UPDATE SET
               timezone = excluded.timezone,
               revision = excluded.revision,
               plan_json = excluded.plan_json,
               finalized = excluded.finalized,
               updated_utc_ms = excluded.updated_utc_ms",
            params![
                &plan_id_str,
                &stored.local_date,
                &stored.timezone,
                next_rev as i64,
                &json,
                i64::from(stored.finalized),
                now_utc_ms
            ],
        )
        .map_err(map_sqlite_err)?;

        tx.execute(
            "DELETE FROM plan_outcomes WHERE plan_id = ?1",
            params![&plan_id_str],
        )
        .map_err(map_sqlite_err)?;
        for o in &stored.outcomes {
            tx.execute(
                "INSERT INTO plan_outcomes
                 (outcome_id, plan_id, task_id, source_app, weight, progress,
                  public_alias, alias_approved, status_text, source_revision, updated_utc_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    Uuid::new_v4().to_string(),
                    &plan_id_str,
                    &o.task_id,
                    &o.source_app,
                    o.weight,
                    o.progress,
                    &o.public_alias,
                    i64::from(o.alias_approved),
                    &o.status_text,
                    o.source_revision as i64,
                    now_utc_ms
                ],
            )
            .map_err(map_sqlite_err)?;
        }

        tx.execute(
            "INSERT INTO daily_plan_revisions
             (plan_id, local_date, revision, effective_utc_ms, finalized, plan_json, provenance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'owner_edit')",
            params![
                &plan_id_str,
                &stored.local_date,
                next_rev as i64,
                now_utc_ms.max(0),
                i64::from(stored.finalized),
                &json,
            ],
        )
        .map_err(map_sqlite_err)?;

        tx.commit().map_err(map_sqlite_err)?;
        Ok(stored)
    }

    pub fn finalize_plan(
        &mut self,
        local_date: &str,
        expected_revision: u64,
        now_utc_ms: i64,
    ) -> Result<DailyPlanSpec, IngestError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let row: Option<(String, u64)> = tx
            .query_row(
                "SELECT plan_id, revision FROM daily_plans WHERE local_date = ?1",
                params![local_date],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        let Some((_pid, cur_rev)) = row else {
            return Err(IngestError::Invalid {
                code: "PLAN_NOT_FOUND",
                detail: format!("no plan for {local_date}"),
            });
        };
        if cur_rev != expected_revision {
            return Err(IngestError::Conflict);
        }
        let next_rev = cur_rev + 1;
        tx.execute(
            "UPDATE daily_plans SET finalized = 1, revision = ?1, updated_utc_ms = ?2
             WHERE local_date = ?3",
            params![next_rev as i64, now_utc_ms, local_date],
        )
        .map_err(map_sqlite_err)?;
        let cur_json: String = tx
            .query_row(
                "SELECT plan_json FROM daily_plans WHERE local_date = ?1",
                params![local_date],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO daily_plan_revisions
             (plan_id, local_date, revision, effective_utc_ms, finalized, plan_json, provenance)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, 'owner_finalize')",
            params![
                &_pid,
                local_date,
                next_rev as i64,
                now_utc_ms.max(0),
                &cur_json
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        self.get_plan(local_date)?
            .ok_or_else(|| IngestError::Storage("plan vanished after finalize".to_string()))
    }

    pub fn list_overrides(
        &self,
        from_utc_ms: i64,
        to_utc_ms: i64,
    ) -> Result<Vec<OverrideRecord>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT override_id, device_id, start_utc_ms, end_utc_ms,
                        category_key, project_key, created_utc_ms, note
                 FROM activity_overrides
                 WHERE end_utc_ms > ?1 AND start_utc_ms < ?2
                 ORDER BY created_utc_ms ASC, override_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![from_utc_ms, to_utc_ms], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for (oid, did, start_utc_ms, end_utc_ms, category_key, project_key, created_utc_ms, note) in
            rows
        {
            let override_id = Uuid::parse_str(&oid)
                .map_err(|e| IngestError::Storage(format!("invalid override_id: {e}")))?;
            let device_id = did
                .as_deref()
                .map(Uuid::parse_str)
                .transpose()
                .map_err(|e| IngestError::Storage(format!("invalid device_id: {e}")))?;
            out.push(OverrideRecord {
                override_id,
                device_id,
                start_utc_ms,
                end_utc_ms,
                category_key,
                project_key,
                created_utc_ms,
                note,
            });
        }
        Ok(out)
    }

    pub fn add_override(&mut self, rec: &OverrideRecord) -> Result<(), IngestError> {
        self.conn
            .execute(
                "INSERT INTO activity_overrides
                 (override_id, device_id, start_utc_ms, end_utc_ms, category_key,
                  project_key, created_utc_ms, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    rec.override_id.to_string(),
                    rec.device_id.map(|d| d.to_string()),
                    rec.start_utc_ms,
                    rec.end_utc_ms,
                    &rec.category_key,
                    &rec.project_key,
                    rec.created_utc_ms,
                    &rec.note
                ],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn list_manual_records(
        &self,
        from_utc_ms: i64,
        to_utc_ms: i64,
    ) -> Result<Vec<ManualRecord>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT record_id, start_utc_ms, end_utc_ms, category_key, project_key,
                        alignment, confirmed, created_utc_ms, note
                 FROM manual_records
                 WHERE end_utc_ms > ?1 AND start_utc_ms < ?2
                 ORDER BY start_utc_ms ASC, record_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![from_utc_ms, to_utc_ms], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)? != 0,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for (
            rid,
            start_utc_ms,
            end_utc_ms,
            category_key,
            project_key,
            alignment,
            confirmed,
            created_utc_ms,
            note,
        ) in rows
        {
            let record_id = Uuid::parse_str(&rid)
                .map_err(|e| IngestError::Storage(format!("invalid record_id: {e}")))?;
            out.push(ManualRecord {
                record_id,
                start_utc_ms,
                end_utc_ms,
                category_key,
                project_key,
                alignment,
                confirmed,
                created_utc_ms,
                note,
            });
        }
        Ok(out)
    }

    pub fn add_manual_record(&mut self, rec: &ManualRecord) -> Result<(), IngestError> {
        self.conn
            .execute(
                "INSERT INTO manual_records
                 (record_id, start_utc_ms, end_utc_ms, category_key, project_key,
                  alignment, confirmed, created_utc_ms, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    rec.record_id.to_string(),
                    rec.start_utc_ms,
                    rec.end_utc_ms,
                    &rec.category_key,
                    &rec.project_key,
                    &rec.alignment,
                    i64::from(rec.confirmed),
                    rec.created_utc_ms,
                    &rec.note
                ],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn list_wallpaper_ownership(&self) -> Result<Vec<WallpaperOwnershipRecord>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT monitor_id, original_path, last_applied_path, owned, updated_utc_ms,
                        pending_path, restore_error
                 FROM wallpaper_ownership ORDER BY monitor_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(WallpaperOwnershipRecord {
                    monitor_id: r.get(0)?,
                    original_path: r.get(1)?,
                    last_applied_path: r.get(2)?,
                    owned: r.get::<_, i64>(3)? != 0,
                    updated_utc_ms: r.get(4)?,
                    pending_path: r.get(5)?,
                    restore_error: r.get(6)?,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn upsert_wallpaper_ownership(
        &mut self,
        rec: &WallpaperOwnershipRecord,
    ) -> Result<(), IngestError> {
        self.conn
            .execute(
                "INSERT INTO wallpaper_ownership
                 (monitor_id, original_path, last_applied_path, owned, updated_utc_ms, pending_path, restore_error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(monitor_id) DO UPDATE SET
                   original_path = excluded.original_path,
                   last_applied_path = excluded.last_applied_path,
                   owned = excluded.owned,
                   updated_utc_ms = excluded.updated_utc_ms,
                   pending_path = excluded.pending_path,
                   restore_error = excluded.restore_error",
                params![
                    &rec.monitor_id,
                    &rec.original_path,
                    &rec.last_applied_path,
                    i64::from(rec.owned),
                    rec.updated_utc_ms,
                    &rec.pending_path,
                    &rec.restore_error
                ],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn clear_wallpaper_ownership(&mut self) -> Result<(), IngestError> {
        self.conn
            .execute("DELETE FROM wallpaper_ownership", [])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn load_intervals_for_fusion(
        &self,
        from_utc_ms: i64,
        to_utc_ms: i64,
    ) -> Result<Vec<FusionIntervalRow>, IngestError> {
        if to_utc_ms <= from_utc_ms {
            return Err(IngestError::Invalid {
                code: "INVALID_RANGE",
                detail: "to_utc_ms must be > from_utc_ms".to_string(),
            });
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT i.interval_id, d.device_id, d.platform, s.stream_key, s.kind,
                        i.generation_id, i.start_utc_ms, i.end_utc_ms,
                        i.coverage, i.state_key, i.subject_key, i.payload_json, i.reason
                 FROM intervals i
                 JOIN streams s ON s.stream_id = i.stream_id
                 JOIN devices d ON d.device_id = s.device_id
                 WHERE i.end_utc_ms > ?1 AND i.start_utc_ms < ?2
                 ORDER BY i.start_utc_ms ASC, i.interval_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![from_utc_ms, to_utc_ms], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, Option<String>>(12)?,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for (
            interval_id,
            dev_str,
            plat_str,
            stream_key,
            kind_str,
            gen_str,
            start_utc_ms,
            end_utc_ms,
            cov_str,
            state_key,
            subject_key,
            payload_json,
            reason,
        ) in rows
        {
            let device_id = Uuid::parse_str(&dev_str)
                .map_err(|e| IngestError::Storage(format!("invalid device UUID: {e}")))?;
            let platform = Platform::from_db_str(&plat_str)
                .ok_or_else(|| IngestError::Storage(format!("unknown platform: {plat_str}")))?;
            let kind = StreamKind::from_db_str(&kind_str)
                .ok_or_else(|| IngestError::Storage(format!("unknown stream kind: {kind_str}")))?;
            let generation_id = Uuid::parse_str(&gen_str)
                .map_err(|e| IngestError::Storage(format!("invalid generation UUID: {e}")))?;
            let coverage = Coverage::from_db_str(&cov_str)
                .ok_or_else(|| IngestError::Storage(format!("unknown coverage: {cov_str}")))?;
            out.push(FusionIntervalRow {
                interval_id,
                device_id,
                platform,
                stream_key,
                kind,
                generation_id,
                start_utc_ms,
                end_utc_ms,
                coverage,
                state_key,
                subject_key,
                payload_json,
                reason,
            });
        }
        Ok(out)
    }
}

pub fn timeline_on_conn(
    conn: &Connection,
    from_utc_ms: i64,
    to_utc_ms: i64,
    kind: Option<StreamKind>,
    limit: u32,
    after_interval_id: Option<i64>,
) -> Result<TimelinePage, IngestError> {
    if to_utc_ms <= from_utc_ms {
        return Err(IngestError::Invalid {
            code: "INVALID_RANGE",
            detail: "to_utc_ms must be > from_utc_ms".to_string(),
        });
    }
    let effective_limit = limit.clamp(1, MAX_TIMELINE_LIMIT) as usize;
    let fetch_limit = (effective_limit + 1) as i64;
    let kind_filter = kind.map(|k| k.as_str().to_string());

    let after_start_utc: Option<i64> = match after_interval_id {
        Some(id) => conn
            .query_row(
                "SELECT start_utc_ms FROM intervals WHERE interval_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?,
        None => None,
    };

    let sql = "SELECT i.interval_id, s.stream_key, s.kind, i.generation_id,
                      max(i.start_utc_ms, ?1) AS clipped_start,
                      min(i.end_utc_ms, ?2) AS clipped_end,
                      i.coverage, i.state_key, i.subject_key, i.reason
               FROM intervals i
               JOIN streams s ON s.stream_id = i.stream_id
               WHERE i.end_utc_ms > ?1 AND i.start_utc_ms < ?2
                 AND (?3 IS NULL OR s.kind = ?3)
                 AND (?4 IS NULL OR ?5 IS NULL
                      OR (i.start_utc_ms > ?4)
                      OR (i.start_utc_ms = ?4 AND i.interval_id > ?5))
               ORDER BY i.start_utc_ms ASC, i.interval_id ASC
               LIMIT ?6";

    let mut stmt = conn.prepare(sql).map_err(map_sqlite_err)?;
    let raw_rows = stmt
        .query_map(
            params![
                from_utc_ms,
                to_utc_ms,
                kind_filter,
                after_start_utc,
                after_interval_id,
                fetch_limit
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            },
        )
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    let has_more = raw_rows.len() > effective_limit;
    let take_count = raw_rows.len().min(effective_limit);
    let mut rows = Vec::with_capacity(take_count);
    for (
        interval_id,
        stream_key,
        kind_str,
        gen_str,
        start_utc_ms,
        end_utc_ms,
        cov_str,
        state_key,
        subject_key,
        reason,
    ) in raw_rows.into_iter().take(take_count)
    {
        let kind = StreamKind::from_db_str(&kind_str)
            .ok_or_else(|| IngestError::Storage(format!("unknown stream kind: {kind_str}")))?;
        let coverage = Coverage::from_db_str(&cov_str)
            .ok_or_else(|| IngestError::Storage(format!("unknown coverage: {cov_str}")))?;
        let generation_id = Uuid::parse_str(&gen_str)
            .map_err(|e| IngestError::Storage(format!("invalid generation UUID: {e}")))?;
        rows.push(TimelineRow {
            interval_id,
            stream_key,
            kind,
            generation_id,
            start_utc_ms,
            end_utc_ms,
            coverage,
            state_key,
            subject_key,
            reason,
        });
    }

    let next_after_interval_id = if has_more {
        rows.last().map(|r| r.interval_id)
    } else {
        None
    };

    Ok(TimelinePage {
        rows,
        has_more,
        next_after_interval_id,
    })
}

fn ensure_sqlite_version() -> Result<(), IngestError> {
    let ver = rusqlite::version_number();
    if ver < MIN_SQLITE_VERSION_NUMBER {
        return Err(IngestError::Storage(format!(
            "SQLite version {} ({}) is below minimum required {}",
            rusqlite::version(),
            ver,
            MIN_SQLITE_VERSION_NUMBER
        )));
    }
    Ok(())
}

fn configure_writer_connection(conn: &Connection, enable_wal: bool) -> Result<(), IngestError> {
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")
        .map_err(map_sqlite_err)?;
    if enable_wal {
        let mode: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
            .map_err(map_sqlite_err)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(IngestError::Storage(format!(
                "expected WAL journal_mode, got '{mode}'"
            )));
        }
    }
    conn.execute_batch("PRAGMA synchronous = FULL;")
        .map_err(map_sqlite_err)?;
    Ok(())
}

fn apply_migrations(conn: &Connection, db_path: Option<&Path>) -> Result<(), IngestError> {
    let user_version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(map_sqlite_err)?;

    match user_version {
        0 => {
            conn.execute_batch(MIGRATION_001).map_err(map_sqlite_err)?;
            conn.execute_batch(MIGRATION_002).map_err(map_sqlite_err)?;
            conn.execute_batch(MIGRATION_003).map_err(map_sqlite_err)?;
            conn.execute_batch(MIGRATION_004).map_err(map_sqlite_err)?;
        }
        1 => {
            if let Some(path) = db_path {
                backup_before_migration(conn, path, 1)?;
            }
            conn.execute_batch(MIGRATION_002).map_err(map_sqlite_err)?;
            conn.execute_batch(MIGRATION_003).map_err(map_sqlite_err)?;
            conn.execute_batch(MIGRATION_004).map_err(map_sqlite_err)?;
        }
        2 => {
            if let Some(path) = db_path {
                backup_before_migration(conn, path, 2)?;
            }
            conn.execute_batch(MIGRATION_003).map_err(map_sqlite_err)?;
            conn.execute_batch(MIGRATION_004).map_err(map_sqlite_err)?;
        }
        3 => {
            if let Some(path) = db_path {
                backup_before_migration(conn, path, 3)?;
            }
            conn.execute_batch(MIGRATION_004).map_err(map_sqlite_err)?;
        }
        v if v == SCHEMA_VERSION => return Ok(()),
        v => {
            return Err(IngestError::Storage(format!(
                "unsupported database schema user_version {v} (supported: {SCHEMA_VERSION})"
            )));
        }
    }
    let post_ver: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(map_sqlite_err)?;
    if post_ver != SCHEMA_VERSION {
        return Err(IngestError::Storage(format!(
            "expected user_version {} after migrations, got {}",
            SCHEMA_VERSION, post_ver
        )));
    }
    Ok(())
}

fn backup_before_migration(
    conn: &Connection,
    db_path: &Path,
    from_version: i32,
) -> Result<(), IngestError> {
    let file_name = db_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("lifeos.db");
    let backup_name = format!("{file_name}.pre_v{from_version}.bak");
    let backup_path = db_path.with_file_name(backup_name);
    let ok = backup_connection_to(conn, &backup_path)?;
    if !ok {
        return Err(IngestError::Storage(
            "pre-migration backup failed integrity check".to_string(),
        ));
    }
    Ok(())
}

pub fn backup_connection_to(src: &Connection, dest_path: &Path) -> Result<bool, IngestError> {
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| IngestError::Storage(format!("create backup dir failed: {e}")))?;
    }
    if dest_path.exists() {
        std::fs::remove_file(dest_path)
            .map_err(|e| IngestError::Storage(format!("replace existing backup failed: {e}")))?;
    }
    let mut dst = Connection::open(dest_path).map_err(map_sqlite_err)?;
    {
        let backup = Backup::new(src, &mut dst).map_err(map_sqlite_err)?;
        backup
            .run_to_completion(100, Duration::from_millis(5), None)
            .map_err(map_sqlite_err)?;
    }
    dst.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(map_sqlite_err)?;
    let integrity: String = dst
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(map_sqlite_err)?;
    let fk_violation: Option<String> = dst
        .query_row("PRAGMA foreign_key_check", [], |r| r.get(0))
        .optional()
        .map_err(map_sqlite_err)?;
    Ok(integrity == "ok" && fk_violation.is_none())
}

fn map_sqlite_err(err: rusqlite::Error) -> IngestError {
    if let rusqlite::Error::SqliteFailure(_, Some(ref msg)) = err
        && (msg.contains("ABORT")
            || msg.contains("constraint")
            || msg.contains("noncontiguous")
            || msg.contains("immutable")
            || msg.contains("invalid")
            || msg.contains("extended"))
    {
        return IngestError::Invalid {
            code: "SQL_CONSTRAINT",
            detail: msg.clone(),
        };
    }
    IngestError::Storage(err.to_string())
}
