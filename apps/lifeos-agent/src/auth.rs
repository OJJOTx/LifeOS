use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use lifeos_contracts::{IpcRole, Request, StreamKind};
use lifeos_ipc::{load_protected_token, owner_token_path, save_protected_token};
use lifeos_storage::Storage;

pub fn is_priority_ipc_request(req: &Request) -> bool {
    matches!(
        req,
        Request::Stop
            | Request::Pause { .. }
            | Request::Resume
            | Request::WallpaperPrivacy { .. }
            | Request::WallpaperDisable
            | Request::SyncRevoke { .. }
            | Request::AutomationRevoke
            | Request::FocusStop { .. }
            | Request::IpcActorRevoke { .. }
    )
}

pub fn is_request_allowed_for_role(role: IpcRole, req: &Request) -> bool {
    match role {
        IpcRole::Owner => true,
        IpcRole::DashboardReadonly => matches!(
            req,
            Request::Health { .. }
                | Request::Status
                | Request::Timeline { .. }
                | Request::PlanGet { .. }
                | Request::PlanRevisions { .. }
                | Request::Snapshot { .. }
                | Request::RulesGet
                | Request::WallpaperStatus
                | Request::WallpaperMonitors
                | Request::SyncStatus
                | Request::SyncDevices
                | Request::AutomationStatus
                | Request::AutomationOutbox
                | Request::ExternalSourcesList
                | Request::RetentionGet
                | Request::TaskList { .. }
                | Request::TaskJournal { .. }
                | Request::LectureProgressList { .. }
                | Request::BusSubscribe
                | Request::BusUnsubscribe { .. }
                | Request::BusPoll { .. }
        ),
        IpcRole::BrowserWriter => match req {
            Request::IngestBrowser { .. } | Request::RulesGet | Request::Status => true,
            Request::IngestExternalOp(op) => op.stream_kind == StreamKind::Browser,
            _ => false,
        },
        IpcRole::StudentTrackerWriter => match req {
            Request::IngestLecture { .. }
            | Request::PlanGet { .. }
            | Request::Snapshot {
                include_score: false,
                ..
            }
            | Request::TaskList { .. }
            | Request::LectureProgressList { .. }
            | Request::Status => true,
            Request::IngestExternalOp(op) => op.stream_kind == StreamKind::LecturePlayback,
            _ => false,
        },
    }
}

pub fn ensure_owner_token(
    storage: &mut Storage,
    data_dir: &Path,
    now_utc_ms: i64,
) -> Result<String, String> {
    let tok_path = owner_token_path(data_dir);
    let token = match load_protected_token(&tok_path) {
        Ok(Some(existing)) if existing.len() >= 32 => existing,
        _ => {
            let mut raw = [0u8; 32];
            getrandom::getrandom(&mut raw).map_err(|e| format!("owner token rng: {e}"))?;
            let fresh = hex::encode(raw);
            save_protected_token(&tok_path, &fresh)
                .map_err(|e| format!("save owner token: {e}"))?;
            fresh
        }
    };
    storage
        .ensure_owner_ipc_actor(&token, now_utc_ms)
        .map_err(|e| format!("register owner ipc actor: {e}"))?;
    Ok(token)
}

struct Bucket {
    tokens: f64,
    last_refill: Instant,
}

/// Bounded per-actor token bucket rate limiter.
/// Owner priority control commands bypass telemetry throttling.
pub struct ActorRateLimiter {
    buckets: HashMap<String, Bucket>,
}

impl ActorRateLimiter {
    pub fn new() -> Self {
        Self {
            buckets: HashMap::new(),
        }
    }

    pub fn allow(&mut self, actor_id: &str, role: IpcRole, req: &Request) -> bool {
        if role == IpcRole::Owner && is_priority_ipc_request(req) {
            return true;
        }
        let (cap, refill_per_sec) = match role {
            IpcRole::Owner => (200.0, 100.0),
            IpcRole::BrowserWriter | IpcRole::StudentTrackerWriter => (120.0, 60.0),
            IpcRole::DashboardReadonly => (60.0, 30.0),
        };
        let now = Instant::now();
        if self.buckets.len() > 256 && !self.buckets.contains_key(actor_id) {
            self.buckets.clear();
        }
        let b = self.buckets.entry(actor_id.to_string()).or_insert(Bucket {
            tokens: cap,
            last_refill: now,
        });
        let elapsed = now.duration_since(b.last_refill).as_secs_f64();
        b.tokens = (b.tokens + elapsed * refill_per_sec).min(cap);
        b.last_refill = now;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lifeos_contracts::{Coverage, ExternalIngestOp, PayloadMap};
    use uuid::Uuid;

    fn dummy_ext_op(kind: StreamKind) -> Request {
        Request::IngestExternalOp(ExternalIngestOp {
            source_id: "src-1".to_string(),
            stream_kind: kind,
            epoch: "ep-1".to_string(),
            seq: 1,
            op_id: Uuid::new_v4(),
            canonical_digest: "0".repeat(64),
            source_version: "1.0.0".to_string(),
            source_timestamp_utc_ms: 1_000,
            source_mono_ms: None,
            coverage: Coverage::Observed,
            state_key: Some("focused_tab".to_string()),
            subject_key: None,
            payload_version: 2,
            payload: PayloadMap::new(),
            reason: None,
        })
    }

    #[test]
    fn ipc_role_scopes_enforce_least_privilege() {
        // Browser writer can submit browser ops & read rules, NOT lecture ops, stop, backup, delete, or plan edits
        assert!(is_request_allowed_for_role(
            IpcRole::BrowserWriter,
            &dummy_ext_op(StreamKind::Browser)
        ));
        assert!(is_request_allowed_for_role(
            IpcRole::BrowserWriter,
            &Request::RulesGet
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::BrowserWriter,
            &dummy_ext_op(StreamKind::LecturePlayback)
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::BrowserWriter,
            &Request::Stop
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::BrowserWriter,
            &Request::Backup {
                path: "x.bak".to_string()
            }
        ));

        // Student tracker writer can submit lecture ops & read narrow non-score snapshot/tasks, NOT browser ops or owner mutations
        assert!(is_request_allowed_for_role(
            IpcRole::StudentTrackerWriter,
            &dummy_ext_op(StreamKind::LecturePlayback)
        ));
        assert!(is_request_allowed_for_role(
            IpcRole::StudentTrackerWriter,
            &Request::Snapshot {
                local_date: None,
                include_score: false,
            }
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::StudentTrackerWriter,
            &Request::Snapshot {
                local_date: None,
                include_score: true,
            }
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::StudentTrackerWriter,
            &dummy_ext_op(StreamKind::Browser)
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::StudentTrackerWriter,
            &Request::DeleteRange {
                from_utc_ms: 0,
                to_utc_ms: 1000,
                kind: None,
                reason: "nope".to_string(),
            }
        ));

        // Dashboard readonly cannot mutate or stop
        assert!(is_request_allowed_for_role(
            IpcRole::DashboardReadonly,
            &Request::Status
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::DashboardReadonly,
            &Request::Pause { minutes: Some(5) }
        ));
        assert!(!is_request_allowed_for_role(
            IpcRole::DashboardReadonly,
            &Request::Stop
        ));

        // Owner allowed everything
        assert!(is_request_allowed_for_role(IpcRole::Owner, &Request::Stop));
    }
}
