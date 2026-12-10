use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use lifeos_contracts::{
    Coverage, ExternalIngestAck, ExternalIngestOp, MAX_FRAME_BYTES, PROTOCOL_VERSION, PayloadMap,
    Request, Response, StreamKind, canonical_digest_hex,
};
use lifeos_core::context::{RuleConfig, sanitize_browser};
use lifeos_ipc::{
    call_pipe_with_token, default_data_dir, load_protected_token, owner_token_path,
    scoped_token_path,
};
use lifeos_windows::current_user_sid_string;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const RULES_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserRuleSubset {
    pub version: u64,
    pub excluded_domains: Vec<String>,
    pub youtube_videos: BTreeMap<String, String>,
    pub github_repos: BTreeMap<String, String>,
    pub chatgpt_contexts: Vec<String>,
}

impl BrowserRuleSubset {
    pub fn from_config(cfg: &RuleConfig) -> Self {
        Self {
            version: cfg.version,
            excluded_domains: cfg.approved_resources.excluded_domains.clone(),
            youtube_videos: cfg.approved_resources.youtube_videos.clone(),
            github_repos: cfg.approved_resources.github_repos.clone(),
            chatgpt_contexts: cfg.approved_resources.chatgpt_contexts.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NativeHostMessage {
    Ping,
    GetRules,
    ExternalBrowserOp {
        source_id: String,
        #[allow(dead_code)]
        #[serde(default)]
        stream_kind: Option<String>,
        epoch: String,
        seq: u64,
        op_id: Uuid,
        canonical_digest: String,
        source_version: String,
        source_timestamp_utc_ms: i64,
        #[serde(default)]
        source_mono_ms: Option<i64>,
        coverage: Coverage,
        #[serde(default)]
        state_key: Option<String>,
        #[serde(default)]
        subject_key: Option<String>,
        #[serde(default = "default_payload_version")]
        payload_version: u32,
        #[serde(default)]
        payload: PayloadMap,
        #[serde(default)]
        reason: Option<String>,
    },
    BrowserContextEvent {
        browser_family: String,
        profile_id: String,
        window_focused: bool,
        #[serde(default)]
        incognito: bool,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        approved_context: Option<String>,
        #[serde(default)]
        media_playing: bool,
        #[serde(default)]
        progress_observed: bool,
        #[serde(default)]
        page_visible: bool,
        timestamp_utc_ms: i64,
    },
}

fn default_payload_version() -> u32 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeHostReply {
    pub ok: bool,
    pub protocol_version: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ack: Option<ExternalIngestAck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<BrowserRuleSubset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

pub fn normalize_browser_family(family: &str) -> String {
    let f = family.trim().to_ascii_lowercase();
    if f.starts_with("app:") {
        return f;
    }
    match f.as_str() {
        "chrome" | "google-chrome" => "app:chrome".to_string(),
        "edge" | "msedge" | "microsoft-edge" => "app:edge".to_string(),
        "firefox" => "app:firefox".to_string(),
        "brave" => "app:brave".to_string(),
        "vivaldi" => "app:vivaldi".to_string(),
        "opera" => "app:opera".to_string(),
        _ => "app:unknown_browser".to_string(),
    }
}

fn domain_is_excluded(domain: &str, cfg: &RuleConfig) -> bool {
    let d = domain.trim().to_ascii_lowercase();
    cfg.approved_resources.excluded_domains.iter().any(|ex| {
        let p = ex.trim().to_ascii_lowercase();
        !p.is_empty() && (d == p || d.ends_with(&format!(".{p}")))
    })
}

/// Re-verify privacy invariants on an incoming `ExternalIngestOp` against the latest owner rules
/// before forwarding to `lifeos-agent`. If an owner recently excluded a domain, redact it and
/// recompute the canonical digest so no excluded domain ever crosses IPC.
pub fn enforce_privacy_on_external_op(
    mut op: ExternalIngestOp,
    config: &RuleConfig,
) -> Result<ExternalIngestOp, String> {
    if let Some(domain) = op.payload.get("domain").and_then(serde_json::Value::as_str)
        && domain_is_excluded(domain, config)
    {
        op.coverage = Coverage::Redacted;
        op.state_key = None;
        op.subject_key = None;
        op.payload.clear();
        op.reason = Some("excluded_domain".to_string());
        let val = serde_json::json!({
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
        });
        op.canonical_digest = canonical_digest_hex(&val).map_err(|e| e.to_string())?;
    }
    Ok(op)
}

pub fn to_sanitized_ipc_request(msg: NativeHostMessage, config: &RuleConfig) -> Option<Request> {
    match msg {
        NativeHostMessage::Ping | NativeHostMessage::GetRules => None,
        NativeHostMessage::ExternalBrowserOp {
            source_id,
            epoch,
            seq,
            op_id,
            canonical_digest,
            source_version,
            source_timestamp_utc_ms,
            source_mono_ms,
            coverage,
            state_key,
            subject_key,
            payload_version,
            payload,
            reason,
            ..
        } => {
            let op = ExternalIngestOp {
                source_id,
                stream_kind: StreamKind::Browser,
                epoch,
                seq,
                op_id,
                canonical_digest,
                source_version,
                source_timestamp_utc_ms,
                source_mono_ms,
                coverage,
                state_key,
                subject_key,
                payload_version,
                payload,
                reason,
            };
            enforce_privacy_on_external_op(op, config)
                .ok()
                .map(Request::IngestExternalOp)
        }
        NativeHostMessage::BrowserContextEvent {
            browser_family,
            profile_id,
            window_focused,
            incognito,
            url,
            approved_context,
            media_playing,
            progress_observed,
            page_visible,
            timestamp_utc_ms,
        } => {
            let sanitized = sanitize_browser(
                url.as_deref().unwrap_or(""),
                incognito,
                approved_context.as_deref(),
                config,
            );
            Some(Request::IngestBrowser {
                browser_family: normalize_browser_family(&browser_family),
                profile_id,
                window_focused,
                coverage: sanitized.coverage,
                domain: sanitized.domain,
                route_key: sanitized.route_key,
                rule_version: sanitized.rule_version.unwrap_or(config.version),
                media_playing,
                progress_observed,
                page_visible,
                reason: sanitized.reason,
                timestamp_utc_ms,
            })
        }
    }
}

pub fn read_native_frame<R: Read>(r: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid native messaging length {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(Some(buf))
}

pub fn write_native_frame<W: Write, T: Serialize>(w: &mut W, value: &T) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if bytes.is_empty() || bytes.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "native messaging reply exceeds frame bounds",
        ));
    }
    w.write_all(&(bytes.len() as u32).to_le_bytes())?;
    w.write_all(&bytes)?;
    w.flush()
}

fn load_browser_ipc_token() -> Option<String> {
    let dir = default_data_dir();
    if let Ok(Some(tok)) = load_protected_token(&scoped_token_path(&dir, "browser")) {
        return Some(tok);
    }
    load_protected_token(&owner_token_path(&dir)).ok().flatten()
}

fn refresh_rules_from_agent(sid: &str, token: Option<String>, current: &mut RuleConfig) -> bool {
    if let Ok(Response::Rules {
        revision,
        rules_json,
    }) = call_pipe_with_token(sid, Request::RulesGet, token)
        && let Ok(mut parsed) = serde_json::from_str::<RuleConfig>(&rules_json)
    {
        parsed.version = revision;
        *current = parsed;
        return true;
    }
    false
}

fn handle_bytes(
    raw: &[u8],
    sid: Option<&str>,
    token: Option<String>,
    config: &mut RuleConfig,
    last_rules_fetch: &mut Instant,
) -> NativeHostReply {
    let msg: NativeHostMessage = match serde_json::from_slice(raw) {
        Ok(m) => m,
        Err(e) => {
            return NativeHostReply {
                ok: false,
                protocol_version: PROTOCOL_VERSION,
                coverage: None,
                ack: None,
                rules: None,
                code: Some("INVALID_MESSAGE".to_string()),
                message: Some(format!("parse error: {e}")),
            };
        }
    };

    if matches!(msg, NativeHostMessage::Ping) {
        return NativeHostReply {
            ok: true,
            protocol_version: PROTOCOL_VERSION,
            coverage: None,
            ack: None,
            rules: None,
            code: None,
            message: Some("pong".to_string()),
        };
    }

    if let Some(sid_str) = sid
        && (matches!(msg, NativeHostMessage::GetRules)
            || last_rules_fetch.elapsed() >= RULES_REFRESH_INTERVAL)
        && refresh_rules_from_agent(sid_str, token.clone(), config)
    {
        *last_rules_fetch = Instant::now();
    }

    if matches!(msg, NativeHostMessage::GetRules) {
        return NativeHostReply {
            ok: true,
            protocol_version: PROTOCOL_VERSION,
            coverage: None,
            ack: None,
            rules: Some(BrowserRuleSubset::from_config(config)),
            code: None,
            message: Some("rules_snapshot".to_string()),
        };
    }

    let Some(ipc_req) = to_sanitized_ipc_request(msg, config) else {
        return NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage: None,
            ack: None,
            rules: None,
            code: Some("INVALID_OP".to_string()),
            message: Some("could not construct sanitized request".to_string()),
        };
    };

    let coverage = match &ipc_req {
        Request::IngestBrowser { coverage, .. } => Some(*coverage),
        Request::IngestExternalOp(op) => Some(op.coverage),
        _ => None,
    };

    let Some(sid_str) = sid else {
        return NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            ack: None,
            rules: None,
            code: Some("SID_UNAVAILABLE".to_string()),
            message: Some("could not resolve current user SID".to_string()),
        };
    };

    match call_pipe_with_token(sid_str, ipc_req, token) {
        Ok(Response::ExternalIngestAck(ack)) => NativeHostReply {
            ok: true,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            ack: Some(ack),
            rules: None,
            code: None,
            message: Some("committed".to_string()),
        },
        Ok(Response::Ack { ok, message }) => NativeHostReply {
            ok,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            ack: None,
            rules: None,
            code: None,
            message: Some(message),
        },
        Ok(Response::Error { code, message }) => NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            ack: None,
            rules: None,
            code: Some(code),
            message: Some(message),
        },
        Ok(_) => NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            ack: None,
            rules: None,
            code: Some("UNEXPECTED_RESPONSE".to_string()),
            message: Some("unexpected agent response".to_string()),
        },
        Err(e) => NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            ack: None,
            rules: None,
            code: Some("IPC_ERROR".to_string()),
            message: Some(e.to_string()),
        },
    }
}

fn main() {
    let mut config = RuleConfig::starter();
    let sid = current_user_sid_string().ok();
    let mut last_rules_fetch = Instant::now()
        .checked_sub(RULES_REFRESH_INTERVAL)
        .unwrap_or_else(Instant::now);

    if let Some(ref sid_str) = sid
        && refresh_rules_from_agent(sid_str, load_browser_ipc_token(), &mut config)
    {
        last_rules_fetch = Instant::now();
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(stdout.lock());

    loop {
        match read_native_frame(&mut reader) {
            Ok(Some(raw)) => {
                let token = load_browser_ipc_token();
                let reply = handle_bytes(
                    &raw,
                    sid.as_deref(),
                    token,
                    &mut config,
                    &mut last_rules_fetch,
                );
                if write_native_frame(&mut writer, &reply).is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                let err_reply = NativeHostReply {
                    ok: false,
                    protocol_version: PROTOCOL_VERSION,
                    coverage: None,
                    ack: None,
                    rules: None,
                    code: Some("FRAME_ERROR".to_string()),
                    message: Some(e.to_string()),
                };
                let _ = write_native_frame(&mut writer, &err_reply);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn sanitizes_before_ipc_and_strips_secrets() {
        let cfg = RuleConfig::starter();
        let msg = NativeHostMessage::BrowserContextEvent {
            browser_family: "chrome".to_string(),
            profile_id: "prof-uuid-1".to_string(),
            window_focused: true,
            incognito: false,
            url: Some(
                "https://user:secret-pw@youtube.com/watch?v=BIO_TEST_01&token=secret".to_string(),
            ),
            approved_context: None,
            media_playing: true,
            progress_observed: true,
            page_visible: true,
            timestamp_utc_ms: 1_796_889_600_000,
        };
        let req = to_sanitized_ipc_request(msg, &cfg).expect("produces request");
        let serialized = serde_json::to_string(&req).unwrap();
        assert!(!serialized.contains("secret"));
        match req {
            Request::IngestBrowser {
                browser_family,
                coverage,
                domain,
                route_key,
                ..
            } => {
                assert_eq!(browser_family, "app:chrome");
                assert_eq!(coverage, Coverage::Observed);
                assert_eq!(domain.as_deref(), Some("youtube.com"));
                assert_eq!(route_key.as_deref(), Some("youtube.course.biochemistry"));
            }
            _ => panic!("expected IngestBrowser"),
        }
    }

    #[test]
    fn incognito_produces_neutral_redacted_request() {
        let cfg = RuleConfig::starter();
        let msg = NativeHostMessage::BrowserContextEvent {
            browser_family: "edge".to_string(),
            profile_id: "prof-uuid-2".to_string(),
            window_focused: true,
            incognito: true,
            url: Some("https://private.secret.example/page".to_string()),
            approved_context: None,
            media_playing: false,
            progress_observed: false,
            page_visible: true,
            timestamp_utc_ms: 1_796_889_600_000,
        };
        let req = to_sanitized_ipc_request(msg, &cfg).unwrap();
        let serialized = serde_json::to_string(&req).unwrap();
        assert!(!serialized.contains("private.secret.example"));
        match req {
            Request::IngestBrowser {
                coverage,
                domain,
                route_key,
                reason,
                ..
            } => {
                assert_eq!(coverage, Coverage::Redacted);
                assert_eq!(domain, None);
                assert_eq!(route_key, None);
                assert_eq!(reason.as_deref(), Some("privacy"));
            }
            _ => panic!("expected IngestBrowser"),
        }
    }

    #[test]
    fn external_browser_op_redacts_newly_excluded_domain_and_recomputes_digest() {
        let mut cfg = RuleConfig::starter();
        cfg.approved_resources
            .excluded_domains
            .push("private-portal.example".to_string());
        let mut payload = PayloadMap::new();
        payload.insert(
            "domain".to_string(),
            serde_json::json!("sub.private-portal.example"),
        );
        let op = ExternalIngestOp {
            source_id: "app:chrome:prof-1".to_string(),
            stream_kind: StreamKind::Browser,
            epoch: "ep-1".to_string(),
            seq: 1,
            op_id: Uuid::new_v4(),
            canonical_digest: "0".repeat(64),
            source_version: "browser-ext/0.2.0".to_string(),
            source_timestamp_utc_ms: 1_796_889_600_000,
            source_mono_ms: Some(1000),
            coverage: Coverage::Observed,
            state_key: Some("focused_tab".to_string()),
            subject_key: None,
            payload_version: 2,
            payload,
            reason: None,
        };
        let cleaned = enforce_privacy_on_external_op(op, &cfg).unwrap();
        assert_eq!(cleaned.coverage, Coverage::Redacted);
        assert!(cleaned.payload.is_empty());
        assert_eq!(cleaned.reason.as_deref(), Some("excluded_domain"));
        assert_eq!(cleaned.canonical_digest.len(), 64);
        assert_ne!(cleaned.canonical_digest, "0".repeat(64));
    }

    #[test]
    fn native_stdio_frame_ping_and_get_rules_round_trip() {
        let mut cfg = RuleConfig::starter();
        let mut last = Instant::now();

        let mut buf = Vec::new();
        let ping = serde_json::json!({"type": "ping"});
        write_native_frame(&mut buf, &ping).unwrap();
        let mut cur = Cursor::new(&buf);
        let raw = read_native_frame(&mut cur).unwrap().unwrap();
        let reply = handle_bytes(&raw, None, None, &mut cfg, &mut last);
        assert!(reply.ok);
        assert_eq!(reply.message.as_deref(), Some("pong"));

        let get_rules = serde_json::to_vec(&serde_json::json!({"type": "get_rules"})).unwrap();
        let rules_reply = handle_bytes(&get_rules, None, None, &mut cfg, &mut last);
        assert!(rules_reply.ok);
        assert!(rules_reply.rules.is_some());
    }
}
