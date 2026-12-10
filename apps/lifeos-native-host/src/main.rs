use std::io::{self, Read, Write};

use lifeos_contracts::{Coverage, MAX_FRAME_BYTES, PROTOCOL_VERSION, Request, Response};
use lifeos_core::context::{RuleConfig, sanitize_browser};
use lifeos_ipc::call_pipe;
use lifeos_windows::current_user_sid_string;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NativeHostMessage {
    Ping,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeHostReply {
    pub ok: bool,
    pub protocol_version: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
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

pub fn to_sanitized_ipc_request(msg: NativeHostMessage, config: &RuleConfig) -> Option<Request> {
    match msg {
        NativeHostMessage::Ping => None,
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

fn handle_bytes(raw: &[u8], sid: Option<&str>, config: &RuleConfig) -> NativeHostReply {
    let msg: NativeHostMessage = match serde_json::from_slice(raw) {
        Ok(m) => m,
        Err(e) => {
            return NativeHostReply {
                ok: false,
                protocol_version: PROTOCOL_VERSION,
                coverage: None,
                code: Some("INVALID_MESSAGE".to_string()),
                message: Some(format!("parse error: {e}")),
            };
        }
    };

    let Some(ipc_req) = to_sanitized_ipc_request(msg, config) else {
        return NativeHostReply {
            ok: true,
            protocol_version: PROTOCOL_VERSION,
            coverage: None,
            code: None,
            message: Some("pong".to_string()),
        };
    };

    let coverage = match &ipc_req {
        Request::IngestBrowser { coverage, .. } => Some(*coverage),
        _ => None,
    };

    let Some(sid_str) = sid else {
        return NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            code: Some("SID_UNAVAILABLE".to_string()),
            message: Some("could not resolve current user SID".to_string()),
        };
    };

    match call_pipe(sid_str, ipc_req) {
        Ok(Response::Ack { ok, message }) => NativeHostReply {
            ok,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            code: None,
            message: Some(message),
        },
        Ok(Response::Error { code, message }) => NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            code: Some(code),
            message: Some(message),
        },
        Ok(_) => NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            code: Some("UNEXPECTED_RESPONSE".to_string()),
            message: Some("unexpected agent response".to_string()),
        },
        Err(e) => NativeHostReply {
            ok: false,
            protocol_version: PROTOCOL_VERSION,
            coverage,
            code: Some("IPC_ERROR".to_string()),
            message: Some(e.to_string()),
        },
    }
}

fn main() {
    let config = RuleConfig::starter();
    let sid = current_user_sid_string().ok();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(stdout.lock());

    loop {
        match read_native_frame(&mut reader) {
            Ok(Some(raw)) => {
                let reply = handle_bytes(&raw, sid.as_deref(), &config);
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
            profile_id: "Default".to_string(),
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
            profile_id: "Default".to_string(),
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
    fn native_stdio_frame_round_trip() {
        let mut buf = Vec::new();
        let ping = serde_json::json!({"type": "ping"});
        write_native_frame(&mut buf, &ping).unwrap();
        let mut cur = Cursor::new(&buf);
        let raw = read_native_frame(&mut cur).unwrap().unwrap();
        let reply = handle_bytes(&raw, None, &RuleConfig::starter());
        assert!(reply.ok);
        assert_eq!(reply.message.as_deref(), Some("pong"));
    }
}
