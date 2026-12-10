use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_FRAME_BYTES: usize = 262_144;
pub const MAX_BATCH_ITEMS: usize = 512;
pub const MAX_PAYLOAD_BYTES: usize = 8_192;
pub const MAX_TIMELINE_LIMIT: u32 = 5_000;
pub const MIN_SQLITE_VERSION_NUMBER: i32 = 3_051_003;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Windows,
    Android,
    Other,
}

impl Platform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Android => "android",
            Self::Other => "other",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "windows" => Some(Self::Windows),
            "android" => Some(Self::Android),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Foreground,
    Presence,
    Power,
    DesktopSession,
    Browser,
    LecturePlayback,
    AndroidApp,
    ManualActivity,
}

impl StreamKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Foreground => "foreground",
            Self::Presence => "presence",
            Self::Power => "power",
            Self::DesktopSession => "desktop_session",
            Self::Browser => "browser",
            Self::LecturePlayback => "lecture_playback",
            Self::AndroidApp => "android_app",
            Self::ManualActivity => "manual_activity",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "foreground" => Some(Self::Foreground),
            "presence" => Some(Self::Presence),
            "power" => Some(Self::Power),
            "desktop_session" => Some(Self::DesktopSession),
            "browser" => Some(Self::Browser),
            "lecture_playback" => Some(Self::LecturePlayback),
            "android_app" => Some(Self::AndroidApp),
            "manual_activity" => Some(Self::ManualActivity),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockBasis {
    Monotonic,
    ReportedUtc,
}

impl ClockBasis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Monotonic => "monotonic",
            Self::ReportedUtc => "reported_utc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Normal,
    Lock,
    Suspend,
    Disconnect,
    Pause,
    Privacy,
    ClockJump,
    Restart,
    Gap,
    Retired,
}

impl CloseReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Lock => "lock",
            Self::Suspend => "suspend",
            Self::Disconnect => "disconnect",
            Self::Pause => "pause",
            Self::Privacy => "privacy",
            Self::ClockJump => "clock_jump",
            Self::Restart => "restart",
            Self::Gap => "gap",
            Self::Retired => "retired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
    Observed,
    Estimated,
    Unknown,
    Redacted,
    Unavailable,
}

impl Coverage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::Estimated => "estimated",
            Self::Unknown => "unknown",
            Self::Redacted => "redacted",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "observed" => Some(Self::Observed),
            "estimated" => Some(Self::Estimated),
            "unknown" => Some(Self::Unknown),
            "redacted" => Some(Self::Redacted),
            "unavailable" => Some(Self::Unavailable),
            _ => None,
        }
    }
}

pub type PayloadMap = BTreeMap<String, serde_json::Value>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start_offset_ms: i64,
    pub end_offset_ms: i64,
    pub coverage: Coverage,
    pub state_key: Option<String>,
    pub subject_key: Option<String>,
    pub payload_version: u32,
    #[serde(default)]
    pub payload: PayloadMap,
    pub reason: Option<String>,
}

impl Span {
    pub fn validate(&self) -> Result<(), IngestError> {
        if self.start_offset_ms < 0 || self.end_offset_ms <= self.start_offset_ms {
            return Err(IngestError::Invalid {
                code: "INVALID_SPAN_BOUNDS",
                detail: "span offsets must satisfy 0 <= start < end".to_string(),
            });
        }
        if self.payload_version < 1 {
            return Err(IngestError::Invalid {
                code: "INVALID_PAYLOAD_VERSION",
                detail: "payload_version must be >= 1".to_string(),
            });
        }
        if let Some(ref s) = self.state_key
            && (s.is_empty() || s.chars().count() > 128)
        {
            return Err(IngestError::Invalid {
                code: "INVALID_KEY_LENGTH",
                detail: "state_key length must be 1..=128".to_string(),
            });
        }
        if let Some(ref s) = self.subject_key
            && (s.is_empty() || s.chars().count() > 512)
        {
            return Err(IngestError::Invalid {
                code: "INVALID_KEY_LENGTH",
                detail: "subject_key length must be 1..=512".to_string(),
            });
        }
        if let Some(ref r) = self.reason
            && (r.is_empty() || r.chars().count() > 128)
        {
            return Err(IngestError::Invalid {
                code: "INVALID_KEY_LENGTH",
                detail: "reason length must be 1..=128".to_string(),
            });
        }

        match self.coverage {
            Coverage::Observed => {
                if self.state_key.is_none() {
                    return Err(IngestError::Invalid {
                        code: "INVALID_COVERAGE",
                        detail: "observed span requires state_key".to_string(),
                    });
                }
            }
            Coverage::Estimated => {
                if self.state_key.is_none() || self.reason.is_none() {
                    return Err(IngestError::Invalid {
                        code: "INVALID_COVERAGE",
                        detail: "estimated span requires state_key and reason".to_string(),
                    });
                }
            }
            Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable => {
                if self.state_key.is_some()
                    || self.subject_key.is_some()
                    || !self.payload.is_empty()
                    || self.reason.is_none()
                {
                    return Err(IngestError::Invalid {
                        code: "INVALID_COVERAGE",
                        detail: "gap span must omit state/subject/payload and include reason"
                            .to_string(),
                    });
                }
            }
        }

        validate_payload_map(&self.payload)?;
        Ok(())
    }

    pub fn canonical_payload_json(&self) -> Result<String, IngestError> {
        validate_payload_map(&self.payload)?;
        serde_json::to_string(&self.payload).map_err(|e| IngestError::Invalid {
            code: "PAYLOAD_SERIALIZE_ERROR",
            detail: e.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub event_id: Uuid,
    pub offset_ms: i64,
    pub event_type: String,
    pub payload_version: u32,
    #[serde(default)]
    pub payload: PayloadMap,
}

impl Marker {
    pub fn validate(&self) -> Result<(), IngestError> {
        if self.offset_ms < 0 {
            return Err(IngestError::Invalid {
                code: "INVALID_MARKER",
                detail: "marker offset_ms must be >= 0".to_string(),
            });
        }
        if self.event_type.is_empty() || self.event_type.chars().count() > 128 {
            return Err(IngestError::Invalid {
                code: "INVALID_MARKER",
                detail: "marker event_type length must be 1..=128".to_string(),
            });
        }
        if self.payload_version < 1 {
            return Err(IngestError::Invalid {
                code: "INVALID_PAYLOAD_VERSION",
                detail: "marker payload_version must be >= 1".to_string(),
            });
        }
        validate_payload_map(&self.payload)?;
        Ok(())
    }

    pub fn canonical_payload_json(&self) -> Result<String, IngestError> {
        validate_payload_map(&self.payload)?;
        serde_json::to_string(&self.payload).map_err(|e| IngestError::Invalid {
            code: "PAYLOAD_SERIALIZE_ERROR",
            detail: e.to_string(),
        })
    }
}

fn validate_payload_map(map: &PayloadMap) -> Result<(), IngestError> {
    for val in map.values() {
        reject_floats(val)?;
    }
    let bytes = serde_json::to_vec(map).map_err(|e| IngestError::Invalid {
        code: "PAYLOAD_SERIALIZE_ERROR",
        detail: e.to_string(),
    })?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(IngestError::Invalid {
            code: "PAYLOAD_TOO_LARGE",
            detail: format!("payload exceeds {} bytes", MAX_PAYLOAD_BYTES),
        });
    }
    Ok(())
}

fn reject_floats(v: &serde_json::Value) -> Result<(), IngestError> {
    match v {
        serde_json::Value::Number(n) => {
            if n.as_i64().is_none() && n.as_u64().is_none() {
                return Err(IngestError::Invalid {
                    code: "FLOAT_NOT_ALLOWED",
                    detail: "floating-point values are prohibited in canonical payloads"
                        .to_string(),
                });
            }
            Ok(())
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                reject_floats(item)?;
            }
            Ok(())
        }
        serde_json::Value::Object(obj) => {
            for item in obj.values() {
                reject_floats(item)?;
            }
            Ok(())
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::String(_) => {
            Ok(())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub protocol_version: u16,
    pub generation_id: Uuid,
    pub sequence: u64,
    pub batch_id: Uuid,
    pub spans: Vec<Span>,
    pub markers: Vec<Marker>,
}

impl Batch {
    pub fn validate(&self) -> Result<(), IngestError> {
        if self.protocol_version != PROTOCOL_VERSION {
            return Err(IngestError::Invalid {
                code: "INVALID_PROTOCOL_VERSION",
                detail: format!("unsupported protocol_version {}", self.protocol_version),
            });
        }
        if self.sequence < 1 {
            return Err(IngestError::Invalid {
                code: "INVALID_SEQUENCE",
                detail: "sequence must be >= 1".to_string(),
            });
        }
        if self.spans.len() + self.markers.len() > MAX_BATCH_ITEMS {
            return Err(IngestError::Invalid {
                code: "BATCH_TOO_LARGE",
                detail: format!("batch exceeds {} items", MAX_BATCH_ITEMS),
            });
        }

        let mut prev_end: Option<i64> = None;
        for span in &self.spans {
            span.validate()?;
            if let Some(expected_start) = prev_end
                && span.start_offset_ms != expected_start
            {
                return Err(IngestError::Invalid {
                    code: "NONCONTIGUOUS_SPANS",
                    detail: "spans within a batch must be contiguous and ordered".to_string(),
                });
            }
            prev_end = Some(span.end_offset_ms);
        }

        for marker in &self.markers {
            marker.validate()?;
        }
        Ok(())
    }

    pub fn digest(&self) -> Result<[u8; 32], IngestError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| IngestError::Invalid {
            code: "CANONICALIZE_ERROR",
            detail: e.to_string(),
        })?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        Ok(hasher.finalize().into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ack {
    pub generation_id: Uuid,
    pub sequence: u64,
    pub batch_id: Uuid,
    pub committed_offset_ms: i64,
    pub duplicate: bool,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum IngestError {
    #[error("invalid batch ({code}): {detail}")]
    Invalid { code: &'static str, detail: String },
    #[error("sequence conflict for generation")]
    Conflict,
    #[error("out-of-order sequence; expected {expected}")]
    OutOfOrder { expected: u64 },
    #[error("stale sequence already committed")]
    StaleSequence,
    #[error("generation is closed")]
    GenerationClosed,
    #[error("unknown generation")]
    UnknownGeneration,
    #[error("device or stream is disabled")]
    DisabledSource,
    #[error("storage error: {0}")]
    Storage(String),
}

impl IngestError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid { code, .. } => code,
            Self::Conflict => "SEQUENCE_CONFLICT",
            Self::OutOfOrder { .. } => "OUT_OF_ORDER",
            Self::StaleSequence => "STALE_SEQUENCE",
            Self::GenerationClosed => "GENERATION_CLOSED",
            Self::UnknownGeneration => "UNKNOWN_GENERATION",
            Self::DisabledSource => "DISABLED_SOURCE",
            Self::Storage(_) => "STORAGE_ERROR",
        }
    }
}

pub fn canonical_json_string(value: &serde_json::Value) -> Result<String, IngestError> {
    reject_floats(value)?;
    let normalized = sort_json_keys(value);
    serde_json::to_string(&normalized).map_err(|e| IngestError::Invalid {
        code: "CANONICALIZE_ERROR",
        detail: e.to_string(),
    })
}

pub fn canonical_digest_hex(value: &serde_json::Value) -> Result<String, IngestError> {
    let raw = canonical_json_string(value)?;
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    Ok(hex::encode(hasher.finalize()))
}

fn sort_json_keys(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(sort_json_keys).collect())
        }
        serde_json::Value::Object(obj) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in obj {
                sorted.insert(k.clone(), sort_json_keys(v));
            }
            let mut out = serde_json::Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            serde_json::Value::Object(out)
        }
        _ => value.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub v: u16,
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    pub body: T,
}

impl<T> Envelope<T> {
    pub fn new(id: u64, body: T) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            id,
            auth_token: None,
            body,
        }
    }

    pub fn with_auth_token(mut self, token: Option<String>) -> Self {
        self.auth_token = token;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpcRole {
    Owner,
    DashboardReadonly,
    BrowserWriter,
    StudentTrackerWriter,
}

impl IpcRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::DashboardReadonly => "dashboard_readonly",
            Self::BrowserWriter => "browser_writer",
            Self::StudentTrackerWriter => "student_tracker_writer",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "owner" => Some(Self::Owner),
            "dashboard_readonly" => Some(Self::DashboardReadonly),
            "browser_writer" => Some(Self::BrowserWriter),
            "student_tracker_writer" => Some(Self::StudentTrackerWriter),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcActorInfo {
    pub actor_id: String,
    pub role: IpcRole,
    pub label: String,
    pub active: bool,
    pub created_utc_ms: i64,
    pub revoked_utc_ms: Option<i64>,
    pub last_seen_utc_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalIngestOp {
    pub source_id: String,
    pub stream_kind: StreamKind,
    pub epoch: String,
    pub seq: u64,
    pub op_id: Uuid,
    pub canonical_digest: String,
    pub source_version: String,
    pub source_timestamp_utc_ms: i64,
    #[serde(default)]
    pub source_mono_ms: Option<i64>,
    pub coverage: Coverage,
    #[serde(default)]
    pub state_key: Option<String>,
    #[serde(default)]
    pub subject_key: Option<String>,
    #[serde(default)]
    pub payload_version: u32,
    #[serde(default)]
    pub payload: PayloadMap,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalIngestAck {
    pub source_id: String,
    pub epoch: String,
    pub seq: u64,
    pub op_id: Uuid,
    pub canonical_digest: String,
    pub committed_utc_ms: i64,
    pub duplicate: bool,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSourceStatus {
    pub source_id: String,
    pub actor_id: String,
    pub stream_kind: StreamKind,
    pub epoch: String,
    pub cursor: u64,
    pub retired: bool,
    pub source_version: String,
    pub last_observed_utc_ms: Option<i64>,
    pub last_committed_utc_ms: Option<i64>,
    pub freshness: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteRangeResult {
    pub fence_id: Uuid,
    pub deleted_intervals: usize,
    pub split_intervals: usize,
    pub deleted_markers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionPolicy {
    pub detail_days: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Todo,
    InProgress,
    Done,
    Archived,
}

impl TaskStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "todo" => Some(Self::Todo),
            "in_progress" => Some(Self::InProgress),
            "done" => Some(Self::Done),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    pub task_id: String,
    pub title: String,
    #[serde(default)]
    pub public_alias: Option<String>,
    #[serde(default)]
    pub alias_approved: bool,
    pub status: TaskStatus,
    pub revision: u64,
    #[serde(default)]
    pub planned_date: Option<String>,
    #[serde(default)]
    pub due_utc_ms: Option<i64>,
    #[serde(default)]
    pub subject_key: Option<String>,
    #[serde(default)]
    pub project_key: Option<String>,
    #[serde(default)]
    pub lecture_ref: Option<String>,
    #[serde(default)]
    pub media_ref: Option<String>,
    #[serde(default)]
    pub auto_complete_policy: Option<String>,
    pub created_utc_ms: i64,
    pub updated_utc_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskJournalEntry {
    pub journal_id: i64,
    pub task_id: String,
    pub prev_status: Option<TaskStatus>,
    pub new_status: TaskStatus,
    pub revision: u64,
    pub provenance: String,
    pub note: Option<String>,
    pub changed_utc_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LectureProgressRecord {
    pub media_id: String,
    pub lecture_id: String,
    pub source_id: String,
    #[serde(default)]
    pub course_key: Option<String>,
    pub media_mode: String,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    pub resume_position_ms: i64,
    pub verified_wall_ms: i64,
    pub unique_coverage_ms: i64,
    #[serde(default)]
    pub coverage_intervals: Vec<(i64, i64)>,
    pub completion_status: String,
    pub completion_provenance: String,
    pub source_revision: u64,
    pub updated_utc_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRevisionInfo {
    pub plan_id: Uuid,
    pub local_date: String,
    pub revision: u64,
    pub effective_utc_ms: i64,
    pub finalized: bool,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
pub enum BusEventDto {
    SnapshotPublished {
        seq: u64,
        as_of_ms: i64,
    },
    PlanUpdated {
        local_date: String,
        revision: u64,
    },
    RulesUpdated {
        revision: u64,
    },
    CapturePaused {
        paused: bool,
    },
    ActivityChanged {
        app: Option<String>,
        category: String,
        utc_ms: i64,
    },
    LectureEvent {
        lecture_id: String,
        media_id: String,
        state: String,
        utc_ms: i64,
    },
    TaskChanged {
        task_id: String,
        status: TaskStatus,
        revision: u64,
        utc_ms: i64,
    },
    DeviceHealthChanged {
        device_id: String,
        status: String,
        utc_ms: i64,
    },
    FocusChanged {
        session_id: Option<String>,
        state: String,
        utc_ms: i64,
    },
    PrivacyChanged {
        hidden: bool,
        utc_ms: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusPollResult {
    pub engine_epoch: Uuid,
    pub events: Vec<BusEventDto>,
    pub resync_required: bool,
    pub latest_snapshot: Option<DailySnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Health {
        #[serde(default)]
        integrity_check: bool,
    },
    Status,
    Pause {
        minutes: Option<u32>,
    },
    Resume,
    Stop,
    Timeline {
        from_utc_ms: i64,
        to_utc_ms: i64,
        kind: Option<StreamKind>,
        limit: u32,
        after_interval_id: Option<i64>,
    },
    Backup {
        path: String,
    },
    Export {
        from_utc_ms: i64,
        to_utc_ms: i64,
        path: String,
    },
    IngestBrowser {
        browser_family: String,
        profile_id: String,
        window_focused: bool,
        coverage: Coverage,
        domain: Option<String>,
        route_key: Option<String>,
        rule_version: u64,
        media_playing: bool,
        progress_observed: bool,
        page_visible: bool,
        reason: Option<String>,
        timestamp_utc_ms: i64,
    },
    IngestLecture {
        surface_app: String,
        subject_key: String,
        state: String,
        course: Option<String>,
        visible: bool,
        progress_observed: bool,
        position_ms: Option<i64>,
        length_ms: Option<i64>,
        timestamp_utc_ms: i64,
    },
    PlanSet {
        local_date: String,
        expected_revision: Option<u64>,
        plan: DailyPlanSpec,
    },
    PlanGet {
        local_date: String,
    },
    PlanFinalize {
        local_date: String,
        expected_revision: u64,
    },
    Snapshot {
        local_date: Option<String>,
        #[serde(default)]
        include_score: bool,
    },
    RulesGet,
    RulesSet {
        expected_revision: Option<u64>,
        rules_json: String,
    },
    OverrideAdd {
        start_utc_ms: i64,
        end_utc_ms: i64,
        device_only: bool,
        category: String,
        project: Option<String>,
        note: Option<String>,
    },
    ManualAdd {
        start_utc_ms: i64,
        end_utc_ms: i64,
        category: String,
        project: Option<String>,
        alignment: String,
        confirmed: bool,
        note: Option<String>,
    },
    WallpaperStatus,
    WallpaperPreview {
        path: String,
        theme: WallpaperTheme,
        allow_aliases: bool,
        show_score: bool,
        local_date: Option<String>,
    },
    WallpaperEnable {
        theme: WallpaperTheme,
        allow_aliases: bool,
        show_score: bool,
        #[serde(default)]
        monitor_id: Option<String>,
    },
    WallpaperDisable,
    WallpaperPrivacy {
        hidden: bool,
    },
    SyncStatus,
    SyncEnable {
        bind_addr: String,
    },
    SyncDisable,
    SyncDevices,
    SyncRevoke {
        peer_id: Uuid,
        purge: bool,
    },
    PairCreate,
    PairList,
    PairApprove {
        invite_id: String,
        csr_fingerprint: String,
        scopes: Vec<String>,
    },
    PairCancel {
        invite_id: String,
    },
    AutomationStatus,
    AutomationConsent,
    AutomationRevoke,
    AutomationOutbox,
    AutomationDryRun {
        event_type: String,
        session_id: Option<String>,
        confidence: Option<String>,
        sustained_seconds: Option<i64>,
        quiet: bool,
        private: bool,
        conflict: bool,
    },
    FocusStart {
        session_id: String,
        duration_sec: i64,
        lecture_id: Option<String>,
    },
    FocusStop {
        session_id: String,
    },
    FocusEnableRemoteControl {
        ack_safety_gate: bool,
    },
    FocusDisableRemoteControl,
    IpcActorEnroll {
        role: IpcRole,
        label: String,
    },
    IpcActorList,
    IpcActorRevoke {
        actor_id: String,
    },
    IngestExternalOp(ExternalIngestOp),
    ExternalSourcesList,
    DeleteRange {
        from_utc_ms: i64,
        to_utc_ms: i64,
        kind: Option<StreamKind>,
        reason: String,
    },
    RetentionGet,
    RetentionSet {
        detail_days: Option<u32>,
    },
    TaskCreate {
        title: String,
        #[serde(default)]
        public_alias: Option<String>,
        #[serde(default)]
        alias_approved: bool,
        #[serde(default)]
        planned_date: Option<String>,
        #[serde(default)]
        due_utc_ms: Option<i64>,
        #[serde(default)]
        subject_key: Option<String>,
        #[serde(default)]
        project_key: Option<String>,
        #[serde(default)]
        lecture_ref: Option<String>,
        #[serde(default)]
        media_ref: Option<String>,
        #[serde(default)]
        auto_complete_policy: Option<String>,
    },
    TaskUpdate {
        task_id: String,
        expected_revision: u64,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        public_alias: Option<Option<String>>,
        #[serde(default)]
        alias_approved: Option<bool>,
        #[serde(default)]
        status: Option<TaskStatus>,
        #[serde(default)]
        planned_date: Option<Option<String>>,
        #[serde(default)]
        due_utc_ms: Option<Option<i64>>,
        #[serde(default)]
        subject_key: Option<Option<String>>,
        #[serde(default)]
        project_key: Option<Option<String>>,
        #[serde(default)]
        lecture_ref: Option<Option<String>>,
        #[serde(default)]
        media_ref: Option<Option<String>>,
        #[serde(default)]
        auto_complete_policy: Option<Option<String>>,
        #[serde(default)]
        provenance: Option<String>,
        #[serde(default)]
        note: Option<String>,
    },
    TaskList {
        #[serde(default)]
        planned_date: Option<String>,
        #[serde(default)]
        status: Option<TaskStatus>,
        #[serde(default)]
        lecture_ref: Option<String>,
    },
    TaskJournal {
        task_id: String,
    },
    PlanRevisions {
        local_date: String,
    },
    LectureProgressList {
        #[serde(default)]
        lecture_id: Option<String>,
    },
    BusSubscribe,
    BusUnsubscribe {
        subscriber_id: u64,
    },
    BusPoll {
        subscriber_id: u64,
    },
    WallpaperMonitors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperTheme {
    #[default]
    Midnight,
    Paper,
}

impl WallpaperTheme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Midnight => "midnight",
            Self::Paper => "paper",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanOutcomeSpec {
    pub task_id: String,
    pub source_app: String,
    pub weight: f64,
    pub progress: Option<f64>,
    pub public_alias: Option<String>,
    pub alias_approved: bool,
    pub status_text: String,
    pub source_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyPlanSpec {
    pub plan_id: Uuid,
    pub local_date: String,
    pub timezone: String,
    pub revision: u64,
    pub windows: Vec<(i64, i64)>,
    pub breaks: Vec<(i64, i64)>,
    pub target_ms: i64,
    pub allowed_categories: Vec<String>,
    pub allowed_projects: Vec<String>,
    pub blocked_categories: Vec<String>,
    pub include_confirmed_self_report: bool,
    pub rest_day: bool,
    pub finalized: bool,
    pub outcomes: Vec<PlanOutcomeSpec>,
    pub weights: BTreeMap<String, f64>,
    pub coverage_gate: f64,
    pub policy_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotStudy {
    pub aligned_ms: Option<i64>,
    pub target_ms: Option<i64>,
    pub coverage: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_total_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotOutcomes {
    pub completed: Option<u64>,
    pub planned: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFocus {
    pub state: String,
    pub phone_actual: String,
    pub phone_confirmed_fresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotHealth {
    pub desktop: String,
    pub browser: String,
    pub student_tracker: String,
    pub android: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotTask {
    pub task_id: String,
    pub status: String,
    pub public_alias: Option<String>,
    pub alias_approved: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotScore {
    pub status: String,
    pub value: Option<f64>,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotPrivacy {
    pub projection: String,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailySnapshot {
    pub schema_version: u32,
    pub engine_epoch: Uuid,
    pub snapshot_seq: u64,
    pub local_date: String,
    pub zone: String,
    pub as_of_ms: i64,
    pub plan_status: String,
    pub plan_revision: u64,
    pub rule_version: u64,
    pub study: SnapshotStudy,
    pub outcomes: SnapshotOutcomes,
    pub focus: SnapshotFocus,
    pub health: SnapshotHealth,
    pub wallpaper_tasks: Vec<SnapshotTask>,
    pub score: SnapshotScore,
    pub privacy: SnapshotPrivacy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FusionIntervalRow {
    pub interval_id: i64,
    pub device_id: Uuid,
    pub platform: Platform,
    pub stream_key: String,
    pub kind: StreamKind,
    pub generation_id: Uuid,
    pub start_utc_ms: i64,
    pub end_utc_ms: i64,
    pub coverage: Coverage,
    pub state_key: Option<String>,
    pub subject_key: Option<String>,
    pub payload_json: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideRecord {
    pub override_id: Uuid,
    pub device_id: Option<Uuid>,
    pub start_utc_ms: i64,
    pub end_utc_ms: i64,
    pub category_key: String,
    pub project_key: Option<String>,
    pub created_utc_ms: i64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualRecord {
    pub record_id: Uuid,
    pub start_utc_ms: i64,
    pub end_utc_ms: i64,
    pub category_key: String,
    pub project_key: Option<String>,
    pub alignment: String,
    pub confirmed: bool,
    pub created_utc_ms: i64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperOwnershipRecord {
    pub monitor_id: String,
    pub original_path: String,
    pub last_applied_path: Option<String>,
    pub owned: bool,
    pub updated_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperStatusInfo {
    pub enabled: bool,
    pub privacy_hidden: bool,
    pub theme: WallpaperTheme,
    pub allow_aliases: bool,
    pub show_score: bool,
    pub owned_monitors: Vec<WallpaperOwnershipRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamHealth {
    pub stream_id: i64,
    pub stream_key: String,
    pub kind: StreamKind,
    pub open_generation_id: Option<Uuid>,
    pub covered_until_offset_ms: Option<i64>,
    pub last_sequence: Option<u64>,
    pub interval_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub sqlite_version: String,
    pub sqlite_version_number: i32,
    pub sqlite_source_id: String,
    pub schema_user_version: i32,
    pub db_size_bytes: u64,
    pub last_commit_utc_ms: Option<i64>,
    pub integrity_ok: Option<bool>,
    pub streams: Vec<StreamHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamStatus {
    pub stream_key: String,
    pub kind: StreamKind,
    pub open_generation_id: Option<Uuid>,
    pub coverage: Option<Coverage>,
    pub current_state: Option<String>,
    pub current_subject: Option<String>,
    pub covered_until_offset_ms: Option<i64>,
    pub last_commit_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_observed_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub running: bool,
    pub pid: u32,
    pub paused: bool,
    pub paused_until_utc_ms: Option<i64>,
    pub queue_drops: u64,
    pub ingest_failures: u64,
    pub last_commit_utc_ms: Option<i64>,
    pub streams: Vec<StreamStatus>,
    #[serde(default)]
    pub gap_recoveries: u64,
    #[serde(default)]
    pub external_sources: Vec<ExternalSourceStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineRow {
    pub interval_id: i64,
    pub stream_key: String,
    pub kind: StreamKind,
    pub generation_id: Uuid,
    pub start_utc_ms: i64,
    pub end_utc_ms: i64,
    pub coverage: Coverage,
    pub state_key: Option<String>,
    pub subject_key: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelinePage {
    pub rows: Vec<TimelineRow>,
    pub has_more: bool,
    pub next_after_interval_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Health(HealthReport),
    Status(AgentStatus),
    Ack {
        ok: bool,
        message: String,
    },
    Timeline(TimelinePage),
    BackupResult {
        path: String,
        integrity_ok: bool,
    },
    ExportResult {
        path: String,
        intervals_exported: usize,
        markers_exported: usize,
    },
    Plan {
        plan: Option<DailyPlanSpec>,
    },
    Snapshot(DailySnapshot),
    Rules {
        revision: u64,
        rules_json: String,
    },
    WallpaperStatus(WallpaperStatusInfo),
    WallpaperPreviewResult {
        path: String,
        width: u32,
        height: u32,
    },
    SyncStatus(SyncStatusInfo),
    SyncDevices {
        devices: Vec<PairedDeviceInfo>,
    },
    PairInvite(PairingInviteInfo),
    PairInvites {
        invites: Vec<PairingInviteInfo>,
    },
    AutomationStatus(AutomationStatusInfo),
    AutomationOutbox {
        rows: Vec<OutboxRowInfo>,
    },
    AutomationDryRun(AutomationDryRunResult),
    IpcActorEnrolled {
        actor: IpcActorInfo,
        token: String,
    },
    IpcActors {
        actors: Vec<IpcActorInfo>,
    },
    ExternalIngestAck(ExternalIngestAck),
    ExternalSources {
        sources: Vec<ExternalSourceStatus>,
    },
    DeleteRange(DeleteRangeResult),
    Retention(RetentionPolicy),
    Task(TaskSpec),
    Tasks {
        tasks: Vec<TaskSpec>,
    },
    TaskJournal {
        entries: Vec<TaskJournalEntry>,
    },
    PlanRevisions {
        revisions: Vec<PlanRevisionInfo>,
    },
    LectureProgress {
        items: Vec<LectureProgressRecord>,
    },
    BusSubscribed {
        subscriber_id: u64,
        engine_epoch: Uuid,
    },
    BusPoll(BusPollResult),
    WallpaperMonitors {
        monitors: Vec<MonitorInfo>,
    },
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub monitor_id: String,
    pub width: i32,
    pub height: i32,
    pub work: (i32, i32, i32, i32),
    pub compatible: bool,
    pub compatibility_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatusInfo {
    pub enabled: bool,
    pub bind_addr: Option<String>,
    pub server_fingerprint: Option<String>,
    pub active_devices: usize,
    pub focus_control_feature_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDeviceInfo {
    pub peer_id: Uuid,
    pub label: String,
    pub epoch: String,
    pub revision: u64,
    pub active: bool,
    pub scopes: Vec<String>,
    pub cursor: u64,
    pub cert_fingerprint: Option<String>,
    pub last_collected_utc_ms: Option<i64>,
    pub last_synced_utc_ms: Option<i64>,
    pub last_live_utc_ms: Option<i64>,
    pub phone_actual: String,
    pub phone_confirmed_fresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInviteInfo {
    pub invite_id: String,
    pub token: Option<String>,
    pub server_fingerprint: Option<String>,
    pub expires_utc_ms: i64,
    pub attempts: u32,
    pub state: String,
    pub csr_fingerprint: Option<String>,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationStatusInfo {
    pub consent: bool,
    pub halted: bool,
    pub policy_generation: u64,
    pub focus_session: Option<String>,
    pub focus_revision: u64,
    pub focus_until: Option<i64>,
    pub lecture_id: Option<String>,
    pub notice_count: u32,
    pub focus_control_feature_enabled: bool,
    pub pending_outbox: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRowInfo {
    pub id: String,
    pub event_id: String,
    pub action: String,
    pub session_id: String,
    pub revision: u64,
    pub generation: u64,
    pub expires: i64,
    pub status: String,
    pub attempts: u32,
    pub next_attempt: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationDryRunResult {
    pub would_fire: bool,
    pub reason: String,
    pub actions: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_span(start: i64, end: i64) -> Span {
        Span {
            start_offset_ms: start,
            end_offset_ms: end,
            coverage: Coverage::Observed,
            state_key: Some("focused".to_string()),
            subject_key: Some("notepad.exe".to_string()),
            payload_version: 1,
            payload: PayloadMap::new(),
            reason: None,
        }
    }

    #[test]
    fn batch_digest_is_deterministic_and_rejects_floats() {
        let g = Uuid::nil();
        let b1 = Batch {
            protocol_version: PROTOCOL_VERSION,
            generation_id: g,
            sequence: 1,
            batch_id: Uuid::nil(),
            spans: vec![sample_span(0, 10_000)],
            markers: vec![],
        };
        let d1 = b1.digest().expect("digest succeeds");
        let d2 = b1.digest().expect("digest repeats");
        assert_eq!(d1, d2);

        let mut bad_span = sample_span(0, 10_000);
        bad_span
            .payload
            .insert("rate".to_string(), serde_json::json!(1.5));
        let b_bad = Batch {
            spans: vec![bad_span],
            ..b1
        };
        let err = b_bad.validate().expect_err("float rejected");
        assert_eq!(err.code(), "FLOAT_NOT_ALLOWED");
    }

    #[test]
    fn noncontiguous_and_invalid_gap_rejected() {
        let g = Uuid::nil();
        let b_noncontig = Batch {
            protocol_version: PROTOCOL_VERSION,
            generation_id: g,
            sequence: 1,
            batch_id: Uuid::nil(),
            spans: vec![sample_span(0, 1000), sample_span(2000, 3000)],
            markers: vec![],
        };
        assert_eq!(
            b_noncontig.validate().unwrap_err().code(),
            "NONCONTIGUOUS_SPANS"
        );

        let b_gap_with_subject = Batch {
            protocol_version: PROTOCOL_VERSION,
            generation_id: g,
            sequence: 1,
            batch_id: Uuid::nil(),
            spans: vec![Span {
                start_offset_ms: 0,
                end_offset_ms: 1000,
                coverage: Coverage::Redacted,
                state_key: None,
                subject_key: Some("secret".to_string()),
                payload_version: 1,
                payload: PayloadMap::new(),
                reason: Some("privacy".to_string()),
            }],
            markers: vec![],
        };
        assert_eq!(
            b_gap_with_subject.validate().unwrap_err().code(),
            "INVALID_COVERAGE"
        );
    }

    #[test]
    fn golden_fixtures_round_trip() {
        let req_raw = include_str!("../../../tests/fixtures/contracts/request_timeline.json");
        let req_env: Envelope<Request> =
            serde_json::from_str(req_raw).expect("parse request fixture");
        assert_eq!(req_env.v, PROTOCOL_VERSION);
        let reserialized = serde_json::to_string(&req_env).unwrap();
        let reparsed: Envelope<Request> = serde_json::from_str(&reserialized).unwrap();
        assert_eq!(req_env, reparsed);

        let batch_raw = include_str!("../../../tests/fixtures/contracts/batch_v1.json");
        let batch: Batch = serde_json::from_str(batch_raw).expect("parse batch fixture");
        batch.validate().expect("golden batch valid");
        let batch_rt: Batch =
            serde_json::from_str(&serde_json::to_string(&batch).unwrap()).unwrap();
        assert_eq!(batch.digest().unwrap(), batch_rt.digest().unwrap());
    }

    #[test]
    fn response_plan_none_and_some_round_trip() {
        let empty = Envelope::new(1, Response::Plan { plan: None });
        let json_empty = serde_json::to_string(&empty).expect("serialize empty Plan");
        let parsed_empty: Envelope<Response> =
            serde_json::from_str(&json_empty).expect("deserialize empty Plan");
        assert_eq!(empty, parsed_empty);

        let spec = DailyPlanSpec {
            plan_id: Uuid::nil(),
            local_date: "2026-12-10".to_string(),
            timezone: "Africa/Cairo".to_string(),
            revision: 1,
            windows: vec![(0, 3_600_000)],
            breaks: vec![],
            target_ms: 3_600_000,
            allowed_categories: vec![],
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
        let some = Envelope::new(2, Response::Plan { plan: Some(spec) });
        let json_some = serde_json::to_string(&some).expect("serialize populated Plan");
        let parsed_some: Envelope<Response> =
            serde_json::from_str(&json_some).expect("deserialize populated Plan");
        assert_eq!(some, parsed_some);
    }

    #[test]
    fn v2_requests_and_responses_round_trip() {
        let requests = vec![
            Request::SyncStatus,
            Request::SyncEnable {
                bind_addr: "127.0.0.1:18443".to_string(),
            },
            Request::SyncDisable,
            Request::SyncDevices,
            Request::SyncRevoke {
                peer_id: Uuid::nil(),
                purge: true,
            },
            Request::PairCreate,
            Request::PairList,
            Request::PairApprove {
                invite_id: Uuid::nil().to_string(),
                csr_fingerprint: "a".repeat(64),
                scopes: vec!["usage:write".to_string(), "snapshot:read".to_string()],
            },
            Request::PairCancel {
                invite_id: Uuid::nil().to_string(),
            },
            Request::AutomationStatus,
            Request::AutomationConsent,
            Request::AutomationRevoke,
            Request::AutomationOutbox,
            Request::AutomationDryRun {
                event_type: "context.off_plan".to_string(),
                session_id: Some("s1".to_string()),
                confidence: Some("high".to_string()),
                sustained_seconds: Some(45),
                quiet: false,
                private: false,
                conflict: false,
            },
            Request::FocusStart {
                session_id: "s1".to_string(),
                duration_sec: 1500,
                lecture_id: None,
            },
            Request::FocusStop {
                session_id: "s1".to_string(),
            },
            Request::FocusEnableRemoteControl {
                ack_safety_gate: true,
            },
            Request::FocusDisableRemoteControl,
        ];
        for (idx, req) in requests.into_iter().enumerate() {
            let env = Envelope::new(idx as u64 + 1, req);
            let encoded = serde_json::to_string(&env).expect("serialize v2 request");
            let decoded: Envelope<Request> =
                serde_json::from_str(&encoded).expect("deserialize v2 request");
            assert_eq!(env, decoded);
        }

        let responses = vec![
            Response::SyncStatus(SyncStatusInfo {
                enabled: false,
                bind_addr: None,
                server_fingerprint: None,
                active_devices: 0,
                focus_control_feature_enabled: false,
            }),
            Response::SyncDevices {
                devices: vec![PairedDeviceInfo {
                    peer_id: Uuid::nil(),
                    label: "phone".to_string(),
                    epoch: Uuid::nil().to_string(),
                    revision: 1,
                    active: true,
                    scopes: vec!["usage:write".to_string()],
                    cursor: 2,
                    cert_fingerprint: Some("b".repeat(64)),
                    last_collected_utc_ms: Some(1000),
                    last_synced_utc_ms: Some(2000),
                    last_live_utc_ms: None,
                    phone_actual: "unavailable".to_string(),
                    phone_confirmed_fresh: false,
                }],
            },
            Response::PairInvite(PairingInviteInfo {
                invite_id: Uuid::nil().to_string(),
                token: Some("c".repeat(64)),
                server_fingerprint: Some("d".repeat(64)),
                expires_utc_ms: 120_000,
                attempts: 0,
                state: "open".to_string(),
                csr_fingerprint: None,
                scopes: vec![],
            }),
            Response::PairInvites { invites: vec![] },
            Response::AutomationStatus(AutomationStatusInfo {
                consent: false,
                halted: false,
                policy_generation: 0,
                focus_session: None,
                focus_revision: 0,
                focus_until: None,
                lecture_id: None,
                notice_count: 0,
                focus_control_feature_enabled: false,
                pending_outbox: 0,
            }),
            Response::AutomationOutbox {
                rows: vec![OutboxRowInfo {
                    id: "e".repeat(64),
                    event_id: "ev-1".to_string(),
                    action: "notification.show".to_string(),
                    session_id: "s1".to_string(),
                    revision: 1,
                    generation: 1,
                    expires: 130,
                    status: "pending".to_string(),
                    attempts: 0,
                    next_attempt: 100,
                }],
            },
            Response::AutomationDryRun(AutomationDryRunResult {
                would_fire: false,
                reason: "disabled".to_string(),
                actions: vec![],
            }),
        ];
        for (idx, resp) in responses.into_iter().enumerate() {
            let env = Envelope::new(idx as u64 + 100, resp);
            let encoded = serde_json::to_string(&env).expect("serialize v2 response");
            let decoded: Envelope<Response> =
                serde_json::from_str(&encoded).expect("deserialize v2 response");
            assert_eq!(env, decoded);
        }
    }

    #[test]
    fn canonical_json_and_digest_matches_cross_language_golden_vector() {
        // Golden vector shared across Rust, TypeScript (browser + Student Tracker), and Kotlin (ArrestMe).
        let v1 = serde_json::json!({
            "z": 1,
            "a": { "d": true, "b": "lifeos", "c": [3, 2, 1] },
            "m": null
        });
        let v2 = serde_json::json!({
            "m": null,
            "a": { "b": "lifeos", "c": [3, 2, 1], "d": true },
            "z": 1
        });
        let c1 = canonical_json_string(&v1).unwrap();
        let c2 = canonical_json_string(&v2).unwrap();
        assert_eq!(
            c1,
            r#"{"a":{"b":"lifeos","c":[3,2,1],"d":true},"m":null,"z":1}"#
        );
        assert_eq!(c1, c2);
        let d1 = canonical_digest_hex(&v1).unwrap();
        let d2 = canonical_digest_hex(&v2).unwrap();
        assert_eq!(d1, d2);
        assert_eq!(d1.len(), 64);

        // Floats rejected in canonical payloads
        let bad = serde_json::json!({"rate": 1.25});
        assert_eq!(
            canonical_json_string(&bad).unwrap_err().code(),
            "FLOAT_NOT_ALLOWED"
        );
    }
}
