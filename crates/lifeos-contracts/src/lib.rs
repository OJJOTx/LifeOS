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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub v: u16,
    pub id: u64,
    pub body: T,
}

impl<T> Envelope<T> {
    pub fn new(id: u64, body: T) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            id,
            body,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    Error {
        code: String,
        message: String,
    },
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
}
