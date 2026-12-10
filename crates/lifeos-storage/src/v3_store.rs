use lifeos_contracts::{
    Coverage, DeleteRangeResult, ExternalIngestAck, ExternalIngestOp, ExternalSourceStatus,
    IngestError, IpcActorInfo, IpcRole, LectureProgressRecord, PlanRevisionInfo, StreamKind,
    TaskJournalEntry, TaskSpec, TaskStatus, canonical_digest_hex,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{Storage, algebra, map_sqlite_err};

pub const EXTERNAL_LIVE_MAX_AGE_MS: i64 = 30_000;
pub const EXTERNAL_RECEIPT_KEEP_PER_SOURCE: i64 = 2_000;

fn sha256_hex(input: &[u8]) -> String {
    hex::encode(Sha256::digest(input))
}

fn generate_random_token() -> Result<String, IngestError> {
    let mut buf = [0u8; 32];
    getrandom::getrandom(&mut buf)
        .map_err(|e| IngestError::Storage(format!("rng failed generating ipc token: {e}")))?;
    Ok(hex::encode(buf))
}

pub fn external_op_canonical_value(op: &ExternalIngestOp) -> serde_json::Value {
    serde_json::json!({
        "source_id": op.source_id,
        "stream_kind": op.stream_kind.as_str(),
        "epoch": op.epoch,
        "seq": op.seq,
        "op_id": op.op_id.hyphenated().to_string(),
        "source_version": op.source_version,
        "source_timestamp_utc_ms": op.source_timestamp_utc_ms,
        "source_mono_ms": op.source_mono_ms,
        "coverage": op.coverage.as_str(),
        "state_key": op.state_key,
        "subject_key": op.subject_key,
        "payload_version": op.payload_version,
        "payload": op.payload,
        "reason": op.reason,
    })
}

pub fn compute_external_op_digest(op: &ExternalIngestOp) -> Result<String, IngestError> {
    canonical_digest_hex(&external_op_canonical_value(op))
}

impl Storage {
    pub fn ensure_owner_ipc_actor(
        &mut self,
        token: &str,
        now_utc_ms: i64,
    ) -> Result<IpcActorInfo, IngestError> {
        let token_hash = sha256_hex(token.as_bytes());
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let existing: Option<IpcActorInfo> = tx
            .query_row(
                "SELECT actor_id, role, label, active, created_utc_ms, revoked_utc_ms, last_seen_utc_ms
                 FROM ipc_actors WHERE actor_id = 'owner'",
                [],
                |r| {
                    let role_s: String = r.get(1)?;
                    Ok(IpcActorInfo {
                        actor_id: r.get(0)?,
                        role: IpcRole::from_db_str(&role_s).unwrap_or(IpcRole::Owner),
                        label: r.get(2)?,
                        active: r.get::<_, i64>(3)? != 0,
                        created_utc_ms: r.get(4)?,
                        revoked_utc_ms: r.get(5)?,
                        last_seen_utc_ms: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let info = if let Some(mut cur) = existing {
            tx.execute(
                "UPDATE ipc_actors SET token_hash = ?1, active = 1, revoked_utc_ms = NULL WHERE actor_id = 'owner'",
                params![token_hash],
            )
            .map_err(map_sqlite_err)?;
            cur.active = true;
            cur.revoked_utc_ms = None;
            cur
        } else {
            tx.execute(
                "INSERT INTO ipc_actors (actor_id, role, label, token_hash, active, created_utc_ms)
                 VALUES ('owner', 'owner', 'Local Owner CLI', ?1, 1, ?2)",
                params![token_hash, now_utc_ms.max(0)],
            )
            .map_err(map_sqlite_err)?;
            IpcActorInfo {
                actor_id: "owner".to_string(),
                role: IpcRole::Owner,
                label: "Local Owner CLI".to_string(),
                active: true,
                created_utc_ms: now_utc_ms.max(0),
                revoked_utc_ms: None,
                last_seen_utc_ms: None,
            }
        };
        tx.commit().map_err(map_sqlite_err)?;
        Ok(info)
    }

    pub fn enroll_ipc_actor(
        &mut self,
        role: IpcRole,
        label: &str,
        now_utc_ms: i64,
    ) -> Result<(IpcActorInfo, String), IngestError> {
        let trimmed = label.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 128 {
            return Err(IngestError::Invalid {
                code: "INVALID_LABEL",
                detail: "actor label must be 1..=128 chars".to_string(),
            });
        }
        let actor_id = format!("{}-{}", role.as_str(), Uuid::new_v4().simple());
        let token = generate_random_token()?;
        let token_hash = sha256_hex(token.as_bytes());
        self.conn
            .execute(
                "INSERT INTO ipc_actors (actor_id, role, label, token_hash, active, created_utc_ms)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5)",
                params![
                    actor_id,
                    role.as_str(),
                    trimmed,
                    token_hash,
                    now_utc_ms.max(0)
                ],
            )
            .map_err(map_sqlite_err)?;
        Ok((
            IpcActorInfo {
                actor_id,
                role,
                label: trimmed.to_string(),
                active: true,
                created_utc_ms: now_utc_ms.max(0),
                revoked_utc_ms: None,
                last_seen_utc_ms: None,
            },
            token,
        ))
    }

    pub fn verify_ipc_token(
        &mut self,
        token: &str,
        now_utc_ms: i64,
    ) -> Result<Option<IpcActorInfo>, IngestError> {
        if token.is_empty() {
            return Ok(None);
        }
        let token_hash = sha256_hex(token.as_bytes());
        let found: Option<IpcActorInfo> = self
            .conn
            .query_row(
                "SELECT actor_id, role, label, active, created_utc_ms, revoked_utc_ms, last_seen_utc_ms
                 FROM ipc_actors WHERE token_hash = ?1",
                params![token_hash],
                |r| {
                    let role_s: String = r.get(1)?;
                    Ok(IpcActorInfo {
                        actor_id: r.get(0)?,
                        role: IpcRole::from_db_str(&role_s).unwrap_or(IpcRole::DashboardReadonly),
                        label: r.get(2)?,
                        active: r.get::<_, i64>(3)? != 0,
                        created_utc_ms: r.get(4)?,
                        revoked_utc_ms: r.get(5)?,
                        last_seen_utc_ms: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;
        let Some(mut actor) = found else {
            return Ok(None);
        };
        if !actor.active {
            return Ok(None);
        }
        let _ = self.conn.execute(
            "UPDATE ipc_actors SET last_seen_utc_ms = ?1 WHERE actor_id = ?2",
            params![now_utc_ms.max(0), &actor.actor_id],
        );
        actor.last_seen_utc_ms = Some(now_utc_ms.max(0));
        Ok(Some(actor))
    }

    pub fn list_ipc_actors(&self) -> Result<Vec<IpcActorInfo>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT actor_id, role, label, active, created_utc_ms, revoked_utc_ms, last_seen_utc_ms
                 FROM ipc_actors ORDER BY created_utc_ms ASC, actor_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                let role_s: String = r.get(1)?;
                Ok(IpcActorInfo {
                    actor_id: r.get(0)?,
                    role: IpcRole::from_db_str(&role_s).unwrap_or(IpcRole::DashboardReadonly),
                    label: r.get(2)?,
                    active: r.get::<_, i64>(3)? != 0,
                    created_utc_ms: r.get(4)?,
                    revoked_utc_ms: r.get(5)?,
                    last_seen_utc_ms: r.get(6)?,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn revoke_ipc_actor(
        &mut self,
        actor_id: &str,
        now_utc_ms: i64,
    ) -> Result<bool, IngestError> {
        if actor_id == "owner" {
            return Err(IngestError::Invalid {
                code: "CANNOT_REVOKE_OWNER",
                detail: "cannot revoke built-in owner actor".to_string(),
            });
        }
        let changed = self
            .conn
            .execute(
                "UPDATE ipc_actors SET active = 0, revoked_utc_ms = ?1
                 WHERE actor_id = ?2 AND active = 1",
                params![now_utc_ms.max(0), actor_id],
            )
            .map_err(map_sqlite_err)?;
        Ok(changed > 0)
    }

    /// Durable typed external producer ingest with exact commit ACK, idempotent replay,
    /// epoch fencing, deletion-fence resurrection guard, and server-assigned live/backfill origin.
    pub fn record_external_op(
        &mut self,
        actor_id: &str,
        op: &ExternalIngestOp,
        now_utc_ms: i64,
    ) -> Result<ExternalIngestAck, IngestError> {
        if !matches!(
            op.stream_kind,
            StreamKind::Browser | StreamKind::LecturePlayback
        ) {
            return Err(IngestError::Invalid {
                code: "INVALID_EXTERNAL_STREAM",
                detail: "external ingest supports browser and lecture_playback only".to_string(),
            });
        }
        if op.source_id.is_empty()
            || op.source_id.len() > 128
            || op.epoch.is_empty()
            || op.epoch.len() > 128
            || op.source_version.is_empty()
            || op.source_version.len() > 64
        {
            return Err(IngestError::Invalid {
                code: "INVALID_EXTERNAL_IDENTITY",
                detail: "source_id, epoch, and source_version must be bounded non-empty strings"
                    .to_string(),
            });
        }
        if op.seq < 1 {
            return Err(IngestError::Invalid {
                code: "INVALID_SEQUENCE",
                detail: "seq must be >= 1".to_string(),
            });
        }
        if op.source_timestamp_utc_ms < 0 || op.source_timestamp_utc_ms > now_utc_ms + 120_000 {
            return Err(IngestError::Invalid {
                code: "INVALID_TIMESTAMP",
                detail: "source_timestamp_utc_ms out of bounds".to_string(),
            });
        }
        // Validate coverage invariants identical to Span rules
        match op.coverage {
            Coverage::Observed => {
                if op.state_key.is_none() {
                    return Err(IngestError::Invalid {
                        code: "INVALID_COVERAGE",
                        detail: "observed external op requires state_key".to_string(),
                    });
                }
            }
            Coverage::Estimated => {
                if op.state_key.is_none() || op.reason.is_none() {
                    return Err(IngestError::Invalid {
                        code: "INVALID_COVERAGE",
                        detail: "estimated external op requires state_key and reason".to_string(),
                    });
                }
            }
            Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable => {
                if op.state_key.is_some()
                    || op.subject_key.is_some()
                    || !op.payload.is_empty()
                    || op.reason.is_none()
                {
                    return Err(IngestError::Invalid {
                        code: "INVALID_COVERAGE",
                        detail:
                            "gap external op must omit state/subject/payload and include reason"
                                .to_string(),
                    });
                }
            }
        }

        let computed_digest = compute_external_op_digest(op)?;
        if !op.canonical_digest.eq_ignore_ascii_case(&computed_digest) {
            return Err(IngestError::Invalid {
                code: "DIGEST_MISMATCH",
                detail: format!(
                    "canonical_digest mismatch: expected {computed_digest}, got {}",
                    op.canonical_digest
                ),
            });
        }

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        // Check deletion resurrection fence
        let fenced: Option<String> = tx
            .query_row(
                "SELECT fence_id FROM deletion_fences
                 WHERE (stream_kind IS NULL OR stream_kind = ?1)
                   AND from_utc_ms <= ?2 AND to_utc_ms > ?2
                 LIMIT 1",
                params![op.stream_kind.as_str(), op.source_timestamp_utc_ms],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if fenced.is_some() {
            return Err(IngestError::Invalid {
                code: "DELETION_FENCED",
                detail: "operation timestamp falls inside a deleted/fenced range".to_string(),
            });
        }

        // Check retired epoch fence
        let retired_epoch: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM external_retired_epochs WHERE source_id = ?1 AND epoch = ?2",
                params![&op.source_id, &op.epoch],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if retired_epoch.is_some() {
            return Err(IngestError::GenerationClosed);
        }

        // Check exact receipt match for idempotent retry
        let op_id_str = op.op_id.hyphenated().to_string();
        let existing_receipt: Option<(String, String, String, i64)> = tx
            .query_row(
                "SELECT op_id, canonical_digest, origin, committed_utc_ms
                 FROM external_op_receipts
                 WHERE source_id = ?1 AND epoch = ?2 AND seq = ?3",
                params![&op.source_id, &op.epoch, op.seq as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some((old_op_id, old_digest, old_origin, old_committed)) = existing_receipt {
            if old_op_id == op_id_str && old_digest == computed_digest {
                tx.commit().map_err(map_sqlite_err)?;
                return Ok(ExternalIngestAck {
                    source_id: op.source_id.clone(),
                    epoch: op.epoch.clone(),
                    seq: op.seq,
                    op_id: op.op_id,
                    canonical_digest: computed_digest,
                    committed_utc_ms: old_committed,
                    duplicate: true,
                    origin: old_origin,
                });
            }
            return Err(IngestError::Conflict);
        }

        // Load or create external_sources cursor & bind actor_id
        let existing_source: Option<(String, String, String, u64, i64)> = tx
            .query_row(
                "SELECT actor_id, stream_kind, epoch, cursor, retired
                 FROM external_sources WHERE source_id = ?1",
                params![&op.source_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, i64>(3)? as u64,
                        r.get(4)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;

        match existing_source {
            Some((bound_actor, bound_kind, cur_epoch, cur_cursor, retired)) => {
                if bound_actor != actor_id || bound_kind != op.stream_kind.as_str() {
                    return Err(IngestError::Invalid {
                        code: "SOURCE_BINDING_MISMATCH",
                        detail: "source_id is bound to a different actor or stream kind"
                            .to_string(),
                    });
                }
                if retired != 0 {
                    return Err(IngestError::DisabledSource);
                }
                if cur_epoch == op.epoch {
                    if op.seq <= cur_cursor {
                        return Err(IngestError::StaleSequence);
                    }
                    if op.seq != cur_cursor + 1 {
                        return Err(IngestError::OutOfOrder {
                            expected: cur_cursor + 1,
                        });
                    }
                } else {
                    // Epoch rotation: must start at seq == 1 and retire previous epoch
                    if op.seq != 1 {
                        return Err(IngestError::OutOfOrder { expected: 1 });
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO external_retired_epochs (source_id, epoch, retired_utc_ms)
                         VALUES (?1, ?2, ?3)",
                        params![&op.source_id, &cur_epoch, now_utc_ms.max(0)],
                    )
                    .map_err(map_sqlite_err)?;
                }
            }
            None => {
                if op.seq != 1 {
                    return Err(IngestError::OutOfOrder { expected: 1 });
                }
            }
        }

        // Reject duplicate op_id across different seq
        let reused_op: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM external_op_receipts WHERE op_id = ?1",
                params![&op_id_str],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if reused_op.is_some() {
            return Err(IngestError::Conflict);
        }

        let origin =
            if now_utc_ms.saturating_sub(op.source_timestamp_utc_ms) > EXTERNAL_LIVE_MAX_AGE_MS {
                "backfill".to_string()
            } else {
                "live".to_string()
            };

        tx.execute(
            "INSERT INTO external_sources
             (source_id, actor_id, stream_kind, epoch, cursor, retired, source_version,
              last_observed_utc_ms, last_committed_utc_ms, updated_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?8)
             ON CONFLICT(source_id) DO UPDATE SET
               epoch = excluded.epoch,
               cursor = excluded.cursor,
               source_version = excluded.source_version,
               last_observed_utc_ms = excluded.last_observed_utc_ms,
               last_committed_utc_ms = excluded.last_committed_utc_ms,
               updated_utc_ms = excluded.updated_utc_ms",
            params![
                &op.source_id,
                actor_id,
                op.stream_kind.as_str(),
                &op.epoch,
                op.seq as i64,
                &op.source_version,
                op.source_timestamp_utc_ms,
                now_utc_ms.max(0),
            ],
        )
        .map_err(map_sqlite_err)?;

        tx.execute(
            "INSERT INTO external_op_receipts
             (source_id, epoch, seq, op_id, canonical_digest, origin, committed_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                &op.source_id,
                &op.epoch,
                op.seq as i64,
                &op_id_str,
                &computed_digest,
                &origin,
                now_utc_ms.max(0),
            ],
        )
        .map_err(map_sqlite_err)?;

        // Bounded receipt GC preserving high-water cursor & retired epoch fences
        tx.execute(
            "DELETE FROM external_op_receipts
             WHERE source_id = ?1 AND epoch = ?2 AND seq <= (?3 - ?4)",
            params![
                &op.source_id,
                &op.epoch,
                op.seq as i64,
                EXTERNAL_RECEIPT_KEEP_PER_SOURCE,
            ],
        )
        .map_err(map_sqlite_err)?;

        tx.commit().map_err(map_sqlite_err)?;
        Ok(ExternalIngestAck {
            source_id: op.source_id.clone(),
            epoch: op.epoch.clone(),
            seq: op.seq,
            op_id: op.op_id,
            canonical_digest: computed_digest,
            committed_utc_ms: now_utc_ms.max(0),
            duplicate: false,
            origin,
        })
    }

    pub fn list_external_sources(
        &self,
        now_utc_ms: i64,
        stale_after_ms: i64,
    ) -> Result<Vec<ExternalSourceStatus>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT source_id, actor_id, stream_kind, epoch, cursor, retired,
                        source_version, last_observed_utc_ms, last_committed_utc_ms
                 FROM external_sources ORDER BY stream_kind ASC, source_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                let kind_s: String = r.get(2)?;
                let retired = r.get::<_, i64>(5)? != 0;
                let last_obs: Option<i64> = r.get(7)?;
                let last_com: Option<i64> = r.get(8)?;
                let freshness = if retired {
                    "retired".to_string()
                } else if let Some(ts) = last_com {
                    if now_utc_ms.saturating_sub(ts) <= stale_after_ms {
                        "live".to_string()
                    } else {
                        "stale".to_string()
                    }
                } else {
                    "unavailable".to_string()
                };
                Ok(ExternalSourceStatus {
                    source_id: r.get(0)?,
                    actor_id: r.get(1)?,
                    stream_kind: StreamKind::from_db_str(&kind_s).unwrap_or(StreamKind::Browser),
                    epoch: r.get(3)?,
                    cursor: r.get::<_, i64>(4)? as u64,
                    retired,
                    source_version: r.get(6)?,
                    last_observed_utc_ms: last_obs,
                    last_committed_utc_ms: last_com,
                    freshness,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    /// Delete intervals and markers within `[from_utc_ms, to_utc_ms)`, splitting any partially
    /// overlapping intervals cleanly and inserting a resurrection fence in `deletion_fences`.
    pub fn delete_range(
        &mut self,
        from_utc_ms: i64,
        to_utc_ms: i64,
        kind: Option<StreamKind>,
        reason: &str,
        now_utc_ms: i64,
    ) -> Result<DeleteRangeResult, IngestError> {
        if from_utc_ms < 0 || to_utc_ms <= from_utc_ms {
            return Err(IngestError::Invalid {
                code: "INVALID_RANGE",
                detail: "0 <= from_utc_ms < to_utc_ms required".to_string(),
            });
        }
        let reason_trimmed = reason.trim();
        if reason_trimmed.is_empty() || reason_trimmed.chars().count() > 128 {
            return Err(IngestError::Invalid {
                code: "INVALID_REASON",
                detail: "deletion reason must be 1..=128 chars".to_string(),
            });
        }
        let kind_str = kind.map(|k| k.as_str().to_string());
        let fence_id = Uuid::new_v4();

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        #[allow(clippy::type_complexity)]
        let overlapping: Vec<(
            i64,
            i64,
            String,
            i64,
            i64,
            i64,
            i64,
            i64,
            String,
            Option<String>,
            Option<String>,
            u32,
            String,
            Option<String>,
        )> = {
            let mut stmt = tx
                .prepare(
                    "SELECT i.interval_id, i.stream_id, i.generation_id, g.anchor_utc_ms,
                            i.start_offset_ms, i.end_offset_ms, i.start_utc_ms, i.end_utc_ms,
                            i.coverage, i.state_key, i.subject_key, i.payload_version,
                            i.payload_json, i.reason
                     FROM intervals i
                     JOIN streams s ON s.stream_id = i.stream_id
                     JOIN generations g ON g.generation_id = i.generation_id
                     WHERE i.end_utc_ms > ?1 AND i.start_utc_ms < ?2
                       AND (?3 IS NULL OR s.kind = ?3)",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![from_utc_ms, to_utc_ms, &kind_str], |r| {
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
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                    ))
                })
                .map_err(map_sqlite_err)?;
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sqlite_err)?
        };

        let mut deleted_intervals = 0usize;
        let mut split_intervals = 0usize;

        tx.execute(
            "INSERT OR REPLACE INTO deletion_split_tx (active) VALUES (1)",
            [],
        )
        .map_err(map_sqlite_err)?;

        for (
            interval_id,
            stream_id,
            gen_id,
            anchor_utc_ms,
            start_off,
            end_off,
            start_utc,
            end_utc,
            coverage,
            state_key,
            subject_key,
            payload_version,
            payload_json,
            row_reason,
        ) in overlapping
        {
            if start_utc >= from_utc_ms && end_utc <= to_utc_ms {
                tx.execute(
                    "DELETE FROM intervals WHERE interval_id = ?1",
                    params![interval_id],
                )
                .map_err(map_sqlite_err)?;
                deleted_intervals += 1;
            } else if start_utc < from_utc_ms && end_utc > to_utc_ms {
                // Split into left [start_utc, from_utc_ms) and right [to_utc_ms, end_utc)
                let left_end_off = (from_utc_ms - anchor_utc_ms).max(start_off + 1);
                let right_start_off = (to_utc_ms - anchor_utc_ms).min(end_off - 1);
                tx.execute(
                    "UPDATE intervals SET end_offset_ms = ?1, end_utc_ms = ?2 WHERE interval_id = ?3",
                    params![left_end_off, from_utc_ms, interval_id],
                )
                .map_err(map_sqlite_err)?;
                if right_start_off < end_off && to_utc_ms < end_utc {
                    tx.execute(
                        "INSERT INTO intervals
                         (stream_id, generation_id, start_offset_ms, end_offset_ms,
                          start_utc_ms, end_utc_ms, coverage, state_key, subject_key,
                          payload_version, payload_json, reason)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                        params![
                            stream_id,
                            &gen_id,
                            right_start_off,
                            end_off,
                            to_utc_ms,
                            end_utc,
                            &coverage,
                            &state_key,
                            &subject_key,
                            payload_version,
                            &payload_json,
                            &row_reason,
                        ],
                    )
                    .map_err(map_sqlite_err)?;
                }
                split_intervals += 1;
            } else if start_utc < from_utc_ms && end_utc <= to_utc_ms {
                // Trim right edge
                let new_end_off = (from_utc_ms - anchor_utc_ms).max(start_off + 1);
                tx.execute(
                    "UPDATE intervals SET end_offset_ms = ?1, end_utc_ms = ?2 WHERE interval_id = ?3",
                    params![new_end_off, from_utc_ms, interval_id],
                )
                .map_err(map_sqlite_err)?;
                split_intervals += 1;
            } else if start_utc >= from_utc_ms && end_utc > to_utc_ms {
                // Trim left edge
                let new_start_off = (to_utc_ms - anchor_utc_ms).min(end_off - 1);
                tx.execute(
                    "UPDATE intervals SET start_offset_ms = ?1, start_utc_ms = ?2 WHERE interval_id = ?3",
                    params![new_start_off, to_utc_ms, interval_id],
                )
                .map_err(map_sqlite_err)?;
                split_intervals += 1;
            }
        }

        tx.execute("DELETE FROM deletion_split_tx", [])
            .map_err(map_sqlite_err)?;

        let deleted_markers = tx
            .execute(
                "DELETE FROM event_markers
                 WHERE utc_ms >= ?1 AND utc_ms < ?2
                   AND (?3 IS NULL OR stream_id IN (SELECT stream_id FROM streams WHERE kind = ?3))",
                params![from_utc_ms, to_utc_ms, &kind_str],
            )
            .map_err(map_sqlite_err)?;

        tx.execute(
            "INSERT INTO deletion_fences (fence_id, stream_kind, from_utc_ms, to_utc_ms, created_utc_ms, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                fence_id.hyphenated().to_string(),
                &kind_str,
                from_utc_ms,
                to_utc_ms,
                now_utc_ms.max(0),
                reason_trimmed,
            ],
        )
        .map_err(map_sqlite_err)?;

        tx.commit().map_err(map_sqlite_err)?;
        Ok(DeleteRangeResult {
            fence_id,
            deleted_intervals,
            split_intervals,
            deleted_markers,
        })
    }

    pub fn is_timestamp_fenced(&self, kind: StreamKind, utc_ms: i64) -> Result<bool, IngestError> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM deletion_fences
                 WHERE (stream_kind IS NULL OR stream_kind = ?1)
                   AND from_utc_ms <= ?2 AND to_utc_ms > ?2
                 LIMIT 1",
                params![kind.as_str(), utc_ms],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        Ok(found.is_some())
    }

    pub fn get_retention_days(&self) -> Result<Option<u32>, IngestError> {
        let raw = self.get_setting("retention.detail_days")?;
        Ok(raw.and_then(|s| serde_json::from_str::<Option<u32>>(&s).ok().flatten()))
    }

    pub fn set_retention_days(
        &mut self,
        detail_days: Option<u32>,
        now_utc_ms: i64,
    ) -> Result<Option<DeleteRangeResult>, IngestError> {
        let json =
            serde_json::to_string(&detail_days).map_err(|e| IngestError::Storage(e.to_string()))?;
        self.set_setting("retention.detail_days", &json, now_utc_ms)?;
        if let Some(days) = detail_days
            && days >= 1
        {
            let cutoff = now_utc_ms.saturating_sub((days as i64) * 86_400_000);
            if cutoff > 0 {
                let res = self.delete_range(0, cutoff, None, "retention_policy", now_utc_ms)?;
                return Ok(Some(res));
            }
        }
        Ok(None)
    }

    // ---- Stage D: LifeOS-native Task Domain ----

    #[allow(clippy::too_many_arguments)]
    pub fn create_task(
        &mut self,
        title: &str,
        public_alias: Option<&str>,
        alias_approved: bool,
        planned_date: Option<&str>,
        due_utc_ms: Option<i64>,
        subject_key: Option<&str>,
        project_key: Option<&str>,
        lecture_ref: Option<&str>,
        media_ref: Option<&str>,
        auto_complete_policy: Option<&str>,
        now_utc_ms: i64,
    ) -> Result<TaskSpec, IngestError> {
        let trimmed = title.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 256 {
            return Err(IngestError::Invalid {
                code: "INVALID_TASK_TITLE",
                detail: "task title must be 1..=256 chars".to_string(),
            });
        }
        if let Some(d) = planned_date
            && d.len() != 10
        {
            return Err(IngestError::Invalid {
                code: "INVALID_DATE",
                detail: "planned_date must be YYYY-MM-DD".to_string(),
            });
        }
        let task_id = format!("task-{}", Uuid::new_v4().simple());
        let ts = now_utc_ms.max(0);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO tasks
             (task_id, title, public_alias, alias_approved, status, revision, planned_date,
              due_utc_ms, subject_key, project_key, lecture_ref, media_ref, auto_complete_policy,
              created_utc_ms, updated_utc_ms)
             VALUES (?1, ?2, ?3, ?4, 'todo', 1, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
            params![
                &task_id,
                trimmed,
                public_alias,
                i64::from(alias_approved),
                planned_date,
                due_utc_ms,
                subject_key,
                project_key,
                lecture_ref,
                media_ref,
                auto_complete_policy,
                ts,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO task_status_journal
             (task_id, prev_status, new_status, revision, provenance, note, changed_utc_ms)
             VALUES (?1, NULL, 'todo', 1, 'owner_create', NULL, ?2)",
            params![&task_id, ts],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;

        Ok(TaskSpec {
            task_id,
            title: trimmed.to_string(),
            public_alias: public_alias.map(str::to_string),
            alias_approved,
            status: TaskStatus::Todo,
            revision: 1,
            planned_date: planned_date.map(str::to_string),
            due_utc_ms,
            subject_key: subject_key.map(str::to_string),
            project_key: project_key.map(str::to_string),
            lecture_ref: lecture_ref.map(str::to_string),
            media_ref: media_ref.map(str::to_string),
            auto_complete_policy: auto_complete_policy.map(str::to_string),
            created_utc_ms: ts,
            updated_utc_ms: ts,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_task(
        &mut self,
        task_id: &str,
        expected_revision: u64,
        title: Option<&str>,
        public_alias: Option<Option<&str>>,
        alias_approved: Option<bool>,
        status: Option<TaskStatus>,
        planned_date: Option<Option<&str>>,
        due_utc_ms: Option<Option<i64>>,
        subject_key: Option<Option<&str>>,
        project_key: Option<Option<&str>>,
        lecture_ref: Option<Option<&str>>,
        media_ref: Option<Option<&str>>,
        auto_complete_policy: Option<Option<&str>>,
        provenance: &str,
        note: Option<&str>,
        now_utc_ms: i64,
    ) -> Result<TaskSpec, IngestError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let current = query_task_by_id(&tx, task_id)?.ok_or_else(|| IngestError::Invalid {
            code: "TASK_NOT_FOUND",
            detail: format!("task '{task_id}' not found"),
        })?;
        if current.revision != expected_revision {
            return Err(IngestError::Conflict);
        }
        let next_title = match title {
            Some(t) => {
                let tr = t.trim();
                if tr.is_empty() || tr.chars().count() > 256 {
                    return Err(IngestError::Invalid {
                        code: "INVALID_TASK_TITLE",
                        detail: "task title must be 1..=256 chars".to_string(),
                    });
                }
                tr.to_string()
            }
            None => current.title.clone(),
        };
        let next_alias = match public_alias {
            Some(v) => v.map(str::to_string),
            None => current.public_alias.clone(),
        };
        let next_alias_approved = alias_approved.unwrap_or(current.alias_approved);
        let next_status = status.unwrap_or(current.status);
        let next_planned = match planned_date {
            Some(Some(d)) => {
                if d.len() != 10 {
                    return Err(IngestError::Invalid {
                        code: "INVALID_DATE",
                        detail: "planned_date must be YYYY-MM-DD".to_string(),
                    });
                }
                Some(d.to_string())
            }
            Some(None) => None,
            None => current.planned_date.clone(),
        };
        let next_due = due_utc_ms.unwrap_or(current.due_utc_ms);
        let next_subject = match subject_key {
            Some(v) => v.map(str::to_string),
            None => current.subject_key.clone(),
        };
        let next_project = match project_key {
            Some(v) => v.map(str::to_string),
            None => current.project_key.clone(),
        };
        let next_lecture = match lecture_ref {
            Some(v) => v.map(str::to_string),
            None => current.lecture_ref.clone(),
        };
        let next_media = match media_ref {
            Some(v) => v.map(str::to_string),
            None => current.media_ref.clone(),
        };
        let next_policy = match auto_complete_policy {
            Some(v) => v.map(str::to_string),
            None => current.auto_complete_policy.clone(),
        };

        let next_rev = current.revision + 1;
        let ts = now_utc_ms.max(0);
        tx.execute(
            "UPDATE tasks
             SET title = ?1, public_alias = ?2, alias_approved = ?3, status = ?4,
                 revision = ?5, planned_date = ?6, due_utc_ms = ?7, subject_key = ?8,
                 project_key = ?9, lecture_ref = ?10, media_ref = ?11,
                 auto_complete_policy = ?12, updated_utc_ms = ?13
             WHERE task_id = ?14",
            params![
                &next_title,
                &next_alias,
                i64::from(next_alias_approved),
                next_status.as_str(),
                next_rev as i64,
                &next_planned,
                next_due,
                &next_subject,
                &next_project,
                &next_lecture,
                &next_media,
                &next_policy,
                ts,
                task_id,
            ],
        )
        .map_err(map_sqlite_err)?;

        if next_status != current.status {
            tx.execute(
                "INSERT INTO task_status_journal
                 (task_id, prev_status, new_status, revision, provenance, note, changed_utc_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    task_id,
                    current.status.as_str(),
                    next_status.as_str(),
                    next_rev as i64,
                    provenance,
                    note,
                    ts,
                ],
            )
            .map_err(map_sqlite_err)?;
        }

        tx.commit().map_err(map_sqlite_err)?;
        Ok(TaskSpec {
            task_id: current.task_id,
            title: next_title,
            public_alias: next_alias,
            alias_approved: next_alias_approved,
            status: next_status,
            revision: next_rev,
            planned_date: next_planned,
            due_utc_ms: next_due,
            subject_key: next_subject,
            project_key: next_project,
            lecture_ref: next_lecture,
            media_ref: next_media,
            auto_complete_policy: next_policy,
            created_utc_ms: current.created_utc_ms,
            updated_utc_ms: ts,
        })
    }

    pub fn list_tasks(
        &self,
        planned_date: Option<&str>,
        status: Option<TaskStatus>,
        lecture_ref: Option<&str>,
    ) -> Result<Vec<TaskSpec>, IngestError> {
        let status_s = status.map(|s| s.as_str().to_string());
        let mut stmt = self
            .conn
            .prepare(
                "SELECT task_id, title, public_alias, alias_approved, status, revision,
                        planned_date, due_utc_ms, subject_key, project_key, lecture_ref,
                        media_ref, auto_complete_policy, created_utc_ms, updated_utc_ms
                 FROM tasks
                 WHERE (?1 IS NULL OR planned_date = ?1)
                   AND (?2 IS NULL OR status = ?2)
                   AND (?3 IS NULL OR lecture_ref = ?3)
                 ORDER BY created_utc_ms ASC, task_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![planned_date, status_s, lecture_ref], row_to_task)
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn list_task_journal(&self, task_id: &str) -> Result<Vec<TaskJournalEntry>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT journal_id, task_id, prev_status, new_status, revision, provenance, note, changed_utc_ms
                 FROM task_status_journal
                 WHERE task_id = ?1
                 ORDER BY journal_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![task_id], |r| {
                let prev_s: Option<String> = r.get(2)?;
                let new_s: String = r.get(3)?;
                Ok(TaskJournalEntry {
                    journal_id: r.get(0)?,
                    task_id: r.get(1)?,
                    prev_status: prev_s.as_deref().and_then(TaskStatus::from_db_str),
                    new_status: TaskStatus::from_db_str(&new_s).unwrap_or(TaskStatus::Todo),
                    revision: r.get::<_, i64>(4)? as u64,
                    provenance: r.get(5)?,
                    note: r.get(6)?,
                    changed_utc_ms: r.get(7)?,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn list_plan_revisions(
        &self,
        local_date: &str,
    ) -> Result<Vec<PlanRevisionInfo>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT plan_id, local_date, revision, effective_utc_ms, finalized, provenance
                 FROM daily_plan_revisions
                 WHERE local_date = ?1
                 ORDER BY revision ASC",
            )
            .map_err(map_sqlite_err)?;
        let raw = stmt
            .query_map(params![local_date], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)? != 0,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        let mut out = Vec::with_capacity(raw.len());
        for (pid, ld, rev, eff, fin, prov) in raw {
            let plan_id = Uuid::parse_str(&pid)
                .map_err(|e| IngestError::Storage(format!("invalid plan_id: {e}")))?;
            out.push(PlanRevisionInfo {
                plan_id,
                local_date: ld,
                revision: rev,
                effective_utc_ms: eff,
                finalized: fin,
                provenance: prov,
            });
        }
        Ok(out)
    }

    // ---- Stage C: Verified Lecture Progress Catalog ----

    #[allow(clippy::too_many_arguments)]
    pub fn merge_lecture_progress(
        &mut self,
        media_id: &str,
        lecture_id: &str,
        source_id: &str,
        course_key: Option<&str>,
        media_mode: &str,
        duration_ms: Option<i64>,
        resume_position_ms: i64,
        verified_wall_delta_ms: i64,
        new_coverage_intervals: &[(i64, i64)],
        completion_status: Option<&str>,
        completion_provenance: Option<&str>,
        source_revision: u64,
        now_utc_ms: i64,
    ) -> Result<LectureProgressRecord, IngestError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        let existing: Option<LectureProgressRecord> = tx
            .query_row(
                "SELECT media_id, lecture_id, source_id, course_key, media_mode, duration_ms,
                        resume_position_ms, verified_wall_ms, unique_coverage_ms,
                        coverage_intervals_json, completion_status, completion_provenance,
                        source_revision, updated_utc_ms
                 FROM lecture_progress WHERE media_id = ?1",
                params![media_id],
                row_to_lecture_progress,
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let mut intervals = existing
            .as_ref()
            .map(|e| e.coverage_intervals.clone())
            .unwrap_or_default();
        let eff_dur = duration_ms.or_else(|| existing.as_ref().and_then(|e| e.duration_ms));
        for &(s, e) in new_coverage_intervals {
            let s_clamped = s.max(0);
            let e_clamped = match eff_dur {
                Some(d) if d > 0 => e.min(d),
                _ => e,
            };
            if e_clamped > s_clamped {
                intervals.push((s_clamped, e_clamped));
            }
        }
        let merged = algebra::union(&intervals);
        let unique_cov_ms: i64 = merged.iter().map(|(s, e)| e - s).sum();
        let prev_wall = existing.as_ref().map_or(0, |e| e.verified_wall_ms);
        let next_wall = prev_wall.saturating_add(verified_wall_delta_ms.max(0));
        let next_rev = existing
            .as_ref()
            .map_or(source_revision, |e| e.source_revision.max(source_revision));
        let next_status = completion_status
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|e| e.completion_status.clone()))
            .unwrap_or_else(|| "in_progress".to_string());
        let next_prov = completion_provenance
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|e| e.completion_provenance.clone()))
            .unwrap_or_else(|| "none".to_string());
        let intervals_json = serde_json::to_string(&merged)
            .map_err(|e| IngestError::Storage(format!("serialize coverage intervals: {e}")))?;

        let mode = match media_mode {
            "video" | "audio" | "audio_slides" | "pdf" => media_mode,
            _ => "unknown",
        };
        let ts = now_utc_ms.max(0);
        tx.execute(
            "INSERT INTO lecture_progress
             (media_id, lecture_id, source_id, course_key, media_mode, duration_ms,
              resume_position_ms, verified_wall_ms, unique_coverage_ms, coverage_intervals_json,
              completion_status, completion_provenance, source_revision, updated_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(media_id) DO UPDATE SET
               lecture_id = excluded.lecture_id,
               source_id = excluded.source_id,
               course_key = COALESCE(excluded.course_key, lecture_progress.course_key),
               media_mode = excluded.media_mode,
               duration_ms = COALESCE(excluded.duration_ms, lecture_progress.duration_ms),
               resume_position_ms = excluded.resume_position_ms,
               verified_wall_ms = excluded.verified_wall_ms,
               unique_coverage_ms = excluded.unique_coverage_ms,
               coverage_intervals_json = excluded.coverage_intervals_json,
               completion_status = excluded.completion_status,
               completion_provenance = excluded.completion_provenance,
               source_revision = excluded.source_revision,
               updated_utc_ms = excluded.updated_utc_ms",
            params![
                media_id,
                lecture_id,
                source_id,
                course_key,
                mode,
                eff_dur,
                resume_position_ms.max(0),
                next_wall,
                unique_cov_ms,
                &intervals_json,
                &next_status,
                &next_prov,
                next_rev as i64,
                ts,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;

        Ok(LectureProgressRecord {
            media_id: media_id.to_string(),
            lecture_id: lecture_id.to_string(),
            source_id: source_id.to_string(),
            course_key: course_key
                .map(str::to_string)
                .or_else(|| existing.and_then(|e| e.course_key)),
            media_mode: mode.to_string(),
            duration_ms: eff_dur,
            resume_position_ms: resume_position_ms.max(0),
            verified_wall_ms: next_wall,
            unique_coverage_ms: unique_cov_ms,
            coverage_intervals: merged,
            completion_status: next_status,
            completion_provenance: next_prov,
            source_revision: next_rev,
            updated_utc_ms: ts,
        })
    }

    pub fn list_lecture_progress(
        &self,
        lecture_id: Option<&str>,
    ) -> Result<Vec<LectureProgressRecord>, IngestError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT media_id, lecture_id, source_id, course_key, media_mode, duration_ms,
                        resume_position_ms, verified_wall_ms, unique_coverage_ms,
                        coverage_intervals_json, completion_status, completion_provenance,
                        source_revision, updated_utc_ms
                 FROM lecture_progress
                 WHERE (?1 IS NULL OR lecture_id = ?1)
                 ORDER BY updated_utc_ms DESC, media_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![lecture_id], row_to_lecture_progress)
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }
}

fn query_task_by_id(conn: &Connection, task_id: &str) -> Result<Option<TaskSpec>, IngestError> {
    conn.query_row(
        "SELECT task_id, title, public_alias, alias_approved, status, revision,
                planned_date, due_utc_ms, subject_key, project_key, lecture_ref,
                media_ref, auto_complete_policy, created_utc_ms, updated_utc_ms
         FROM tasks WHERE task_id = ?1",
        params![task_id],
        row_to_task,
    )
    .optional()
    .map_err(map_sqlite_err)
}

fn row_to_task(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSpec> {
    let status_s: String = r.get(4)?;
    Ok(TaskSpec {
        task_id: r.get(0)?,
        title: r.get(1)?,
        public_alias: r.get(2)?,
        alias_approved: r.get::<_, i64>(3)? != 0,
        status: TaskStatus::from_db_str(&status_s).unwrap_or(TaskStatus::Todo),
        revision: r.get::<_, i64>(5)? as u64,
        planned_date: r.get(6)?,
        due_utc_ms: r.get(7)?,
        subject_key: r.get(8)?,
        project_key: r.get(9)?,
        lecture_ref: r.get(10)?,
        media_ref: r.get(11)?,
        auto_complete_policy: r.get(12)?,
        created_utc_ms: r.get(13)?,
        updated_utc_ms: r.get(14)?,
    })
}

fn row_to_lecture_progress(r: &rusqlite::Row<'_>) -> rusqlite::Result<LectureProgressRecord> {
    let cov_raw: String = r.get(9)?;
    let coverage_intervals: Vec<(i64, i64)> = serde_json::from_str(&cov_raw).unwrap_or_default();
    Ok(LectureProgressRecord {
        media_id: r.get(0)?,
        lecture_id: r.get(1)?,
        source_id: r.get(2)?,
        course_key: r.get(3)?,
        media_mode: r.get(4)?,
        duration_ms: r.get(5)?,
        resume_position_ms: r.get(6)?,
        verified_wall_ms: r.get(7)?,
        unique_coverage_ms: r.get(8)?,
        coverage_intervals,
        completion_status: r.get(10)?,
        completion_provenance: r.get(11)?,
        source_revision: r.get::<_, i64>(12)? as u64,
        updated_utc_ms: r.get(13)?,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use lifeos_contracts::{Batch, ClockBasis, DailyPlanSpec, PROTOCOL_VERSION, Platform, Span};

    use super::*;

    fn make_external_op(
        source_id: &str,
        epoch: &str,
        seq: u64,
        ts: i64,
        domain: &str,
    ) -> ExternalIngestOp {
        let mut payload = BTreeMap::new();
        payload.insert("domain".to_string(), serde_json::json!(domain));
        let mut op = ExternalIngestOp {
            source_id: source_id.to_string(),
            stream_kind: StreamKind::Browser,
            epoch: epoch.to_string(),
            seq,
            op_id: Uuid::new_v4(),
            canonical_digest: String::new(),
            source_version: "browser-ext/0.2.0".to_string(),
            source_timestamp_utc_ms: ts,
            source_mono_ms: Some(seq as i64 * 1000),
            coverage: Coverage::Observed,
            state_key: Some("focused_tab".to_string()),
            subject_key: None,
            payload_version: 2,
            payload,
            reason: None,
        };
        op.canonical_digest = compute_external_op_digest(&op).unwrap();
        op
    }

    #[test]
    fn ipc_actor_enroll_verify_and_revoke() {
        let mut storage = Storage::open_in_memory().unwrap();
        let (actor, token) = storage
            .enroll_ipc_actor(IpcRole::BrowserWriter, "Chrome Profile A", 1_000)
            .unwrap();
        assert_eq!(actor.role, IpcRole::BrowserWriter);
        assert!(actor.active);

        let verified = storage.verify_ipc_token(&token, 2_000).unwrap().unwrap();
        assert_eq!(verified.actor_id, actor.actor_id);
        assert_eq!(verified.last_seen_utc_ms, Some(2_000));

        assert!(
            storage
                .verify_ipc_token("wrong-token", 2_500)
                .unwrap()
                .is_none()
        );

        assert!(storage.revoke_ipc_actor(&actor.actor_id, 3_000).unwrap());
        assert!(storage.verify_ipc_token(&token, 3_500).unwrap().is_none());
    }

    #[test]
    fn external_op_ingest_idempotent_conflict_epoch_fence_and_backfill() {
        let mut storage = Storage::open_in_memory().unwrap();
        let (actor, _) = storage
            .enroll_ipc_actor(IpcRole::BrowserWriter, "Edge", 1_000)
            .unwrap();

        let op1 = make_external_op("chrome:prof-1", "ep-1", 1, 100_000, "docs.rs");
        let ack1 = storage
            .record_external_op(&actor.actor_id, &op1, 105_000)
            .unwrap();
        assert!(!ack1.duplicate);
        assert_eq!(ack1.origin, "live");

        // Exact retry returns duplicate = true idempotently
        let ack1_dup = storage
            .record_external_op(&actor.actor_id, &op1, 106_000)
            .unwrap();
        assert!(ack1_dup.duplicate);
        assert_eq!(ack1_dup.op_id, op1.op_id);

        // Conflicting op at same seq rejected
        let conflict = make_external_op("chrome:prof-1", "ep-1", 1, 100_000, "evil.example");
        assert_eq!(
            storage
                .record_external_op(&actor.actor_id, &conflict, 107_000)
                .unwrap_err(),
            IngestError::Conflict
        );

        // Out-of-order seq rejected
        let ooo = make_external_op("chrome:prof-1", "ep-1", 3, 108_000, "docs.rs");
        assert_eq!(
            storage
                .record_external_op(&actor.actor_id, &ooo, 108_500)
                .unwrap_err(),
            IngestError::OutOfOrder { expected: 2 }
        );

        // Delayed op (>30s old) assigned origin = "backfill" server-side
        let backfill = make_external_op("chrome:prof-1", "ep-1", 2, 101_000, "github.com");
        let ack2 = storage
            .record_external_op(&actor.actor_id, &backfill, 200_000)
            .unwrap();
        assert_eq!(ack2.origin, "backfill");

        // Epoch rotation retires ep-1; subsequent writes to ep-1 rejected as GenerationClosed
        let ep2_op1 = make_external_op("chrome:prof-1", "ep-2", 1, 201_000, "docs.rs");
        storage
            .record_external_op(&actor.actor_id, &ep2_op1, 202_000)
            .unwrap();

        let stale_ep1 = make_external_op("chrome:prof-1", "ep-1", 3, 203_000, "docs.rs");
        assert_eq!(
            storage
                .record_external_op(&actor.actor_id, &stale_ep1, 204_000)
                .unwrap_err(),
            IngestError::GenerationClosed
        );
    }

    #[test]
    fn delete_range_splits_partial_interval_and_fences_resurrection() {
        let mut storage = Storage::open_in_memory().unwrap();
        let dev = Uuid::new_v4();
        storage
            .ensure_device(dev, Platform::Windows, "PC", 1_000)
            .unwrap();
        let stream_id = storage
            .ensure_stream(dev, "windows.foreground", StreamKind::Foreground)
            .unwrap();
        let gen_id = storage
            .open_generation(stream_id, "boot-1", "sess-1", ClockBasis::Monotonic, 10_000)
            .unwrap();

        // Single 10s interval [10_000, 20_000)
        let batch = Batch {
            protocol_version: PROTOCOL_VERSION,
            generation_id: gen_id,
            sequence: 1,
            batch_id: Uuid::new_v4(),
            spans: vec![Span {
                start_offset_ms: 0,
                end_offset_ms: 10_000,
                coverage: Coverage::Observed,
                state_key: Some("focused".to_string()),
                subject_key: Some("code.exe".to_string()),
                payload_version: 1,
                payload: BTreeMap::new(),
                reason: None,
            }],
            markers: vec![],
        };
        storage.ingest(&batch, 20_000).unwrap();

        // Delete middle [13_000, 17_000) -> splits into [10_000, 13_000) and [17_000, 20_000)
        let res = storage
            .delete_range(
                13_000,
                17_000,
                Some(StreamKind::Foreground),
                "owner_privacy",
                25_000,
            )
            .unwrap();
        assert_eq!(res.deleted_intervals, 0);
        assert_eq!(res.split_intervals, 1);

        let page = storage
            .timeline(10_000, 20_000, Some(StreamKind::Foreground), 50, None)
            .unwrap();
        assert_eq!(page.rows.len(), 2);
        assert_eq!(
            (page.rows[0].start_utc_ms, page.rows[0].end_utc_ms),
            (10_000, 13_000)
        );
        assert_eq!(
            (page.rows[1].start_utc_ms, page.rows[1].end_utc_ms),
            (17_000, 20_000)
        );

        // Resurrection attempt into fenced range is rejected
        assert!(
            storage
                .is_timestamp_fenced(StreamKind::Foreground, 15_000)
                .unwrap()
        );
        let gen2 =
            storage.open_generation(stream_id, "boot-1", "sess-2", ClockBasis::Monotonic, 14_000);
        // Close gen_id first so we can open gen2 and test batch fencing
        storage
            .close_generation(gen_id, lifeos_contracts::CloseReason::Normal, None)
            .unwrap();
        let _ = gen2;
        let gen2_id = storage
            .open_generation(stream_id, "boot-1", "sess-2", ClockBasis::Monotonic, 14_000)
            .unwrap();
        let res_batch = Batch {
            protocol_version: PROTOCOL_VERSION,
            generation_id: gen2_id,
            sequence: 1,
            batch_id: Uuid::new_v4(),
            spans: vec![Span {
                start_offset_ms: 0,
                end_offset_ms: 1_000,
                coverage: Coverage::Observed,
                state_key: Some("focused".to_string()),
                subject_key: Some("code.exe".to_string()),
                payload_version: 1,
                payload: BTreeMap::new(),
                reason: None,
            }],
            markers: vec![],
        };
        let err = storage.ingest(&res_batch, 26_000).unwrap_err();
        assert_eq!(err.code(), "DELETION_FENCED");
    }

    #[test]
    fn tasks_cas_journal_plan_revisions_and_lecture_coverage() {
        let mut storage = Storage::open_in_memory().unwrap();
        let t = storage
            .create_task(
                "Finish Biochemistry Lecture 1",
                Some("Bio L1"),
                true,
                Some("2026-12-10"),
                None,
                Some("biochem"),
                Some("med"),
                Some("lec-uuid-1"),
                Some("med-uuid-1"),
                Some("verified_coverage_90"),
                1_000,
            )
            .unwrap();
        assert_eq!(t.revision, 1);

        // CAS conflict with stale revision
        assert_eq!(
            storage
                .update_task(
                    &t.task_id,
                    99,
                    None,
                    None,
                    None,
                    Some(TaskStatus::Done),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    "owner_edit",
                    None,
                    2_000
                )
                .unwrap_err(),
            IngestError::Conflict
        );

        let t2 = storage
            .update_task(
                &t.task_id,
                1,
                None,
                None,
                None,
                Some(TaskStatus::Done),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                "owner_complete",
                Some("completed"),
                2_000,
            )
            .unwrap();
        assert_eq!(t2.revision, 2);
        assert_eq!(t2.status, TaskStatus::Done);
        let journal = storage.list_task_journal(&t.task_id).unwrap();
        assert_eq!(journal.len(), 2);
        assert_eq!(journal[1].provenance, "owner_complete");

        // Immutable plan revisions preserved across edits and finalize
        let spec = DailyPlanSpec {
            plan_id: Uuid::new_v4(),
            local_date: "2026-12-10".to_string(),
            timezone: "Africa/Cairo".to_string(),
            revision: 1,
            windows: vec![(0, 3_600_000)],
            breaks: vec![],
            target_ms: 3_600_000,
            allowed_categories: vec!["study".to_string()],
            allowed_projects: vec![],
            blocked_categories: vec![],
            include_confirmed_self_report: false,
            rest_day: false,
            finalized: false,
            outcomes: vec![],
            weights: BTreeMap::new(),
            coverage_gate: 0.8,
            policy_version: "1".to_string(),
        };
        let p1 = storage.upsert_plan(None, &spec, 1_000).unwrap();
        let p2 = storage.upsert_plan(Some(p1.revision), &p1, 2_000).unwrap();
        let _p3 = storage
            .finalize_plan("2026-12-10", p2.revision, 3_000)
            .unwrap();
        let revs = storage.list_plan_revisions("2026-12-10").unwrap();
        assert_eq!(revs.len(), 3);
        assert_eq!(revs[0].revision, 1);
        assert_eq!(revs[1].revision, 2);
        assert_eq!(revs[2].revision, 3);
        assert!(revs[2].finalized);

        // Lecture coverage: 2x speed 60m content in 30m wall, rewatch doesn't inflate unique coverage
        let lp1 = storage
            .merge_lecture_progress(
                "med-uuid-1",
                "lec-uuid-1",
                "st-1",
                Some("biochem"),
                "video",
                Some(3_600_000),
                1_800_000,
                900_000,
                &[(0, 1_800_000)],
                None,
                None,
                1,
                10_000,
            )
            .unwrap();
        assert_eq!(lp1.verified_wall_ms, 900_000);
        assert_eq!(lp1.unique_coverage_ms, 1_800_000);

        let lp2 = storage
            .merge_lecture_progress(
                "med-uuid-1",
                "lec-uuid-1",
                "st-1",
                Some("biochem"),
                "video",
                Some(3_600_000),
                3_600_000,
                900_000,
                &[(1_200_000, 3_600_000)], // overlaps 1.2M..1.8M
                Some("completed_verified"),
                Some("verified_coverage_90"),
                2,
                20_000,
            )
            .unwrap();
        assert_eq!(lp2.verified_wall_ms, 1_800_000); // 30m wall
        assert_eq!(lp2.unique_coverage_ms, 3_600_000); // 60m unique content
        assert_eq!(lp2.completion_status, "completed_verified");
    }
}
