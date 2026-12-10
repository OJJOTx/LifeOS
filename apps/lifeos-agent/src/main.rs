#![cfg_attr(windows, windows_subsystem = "windows")]

mod auth;
mod inbox;

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use auth::{
    ActorRateLimiter, ensure_owner_token, is_priority_ipc_request, is_request_allowed_for_role,
};
use chrono::DateTime;
use chrono_tz::Tz;
use inbox::{PrioritizedInbox, RecvOutcome};
use lifeos_contracts::{
    AgentStatus, AutomationDryRunResult, AutomationStatusInfo, CloseReason, Coverage,
    DailySnapshot, ExternalIngestOp, IpcActorInfo, IpcRole, ManualRecord, OutboxRowInfo,
    OverrideRecord, PayloadMap, Platform, Request, Response, RetentionPolicy, SnapshotFocus,
    SnapshotHealth, SnapshotOutcomes, SnapshotPrivacy, SnapshotScore, SnapshotStudy, SnapshotTask,
    StreamKind, StreamStatus, SyncStatusInfo, WallpaperOwnershipRecord, WallpaperStatusInfo,
    WallpaperTheme,
};
use lifeos_core::analytics::{
    self, ManualEntry, PlanInput, Slice, day_bounds, evaluate, unplanned_day,
};
use lifeos_core::automation;
use lifeos_core::bus::{BusEvent, EventBus};
use lifeos_core::context::{self, ContextOverride, ContextPlan, RuleConfig, SourceSpan};
use lifeos_core::{Clock, ClockJumpDetector, StreamRecorder, StreamState, SystemClock};
use lifeos_desktop::model::{
    ApplyOutcome, MIN_REFRESH_MS, Monitor, RefreshGate, RestoreOutcome, SnapshotController,
    WallpaperOwnership, project,
};
use lifeos_desktop::render::{atomic_png, render};
#[cfg(windows)]
use lifeos_desktop::win_wallpaper::{ComDesktopWallpaper, is_fullscreen_suppressed};
use lifeos_ipc::PipeServerHandle;
use lifeos_storage::Storage;
use lifeos_sync::pki::{is_allowed_private_bind, load_or_create_persistent_pki};
use lifeos_sync::protocol;
use lifeos_sync::tls::{HttpResponse, MtlsServerHandle, PeerAuth};
use lifeos_windows::{
    ForegroundApp, IDLE_THRESHOLD_MS, InitialSessionState, NativeEvent, PowerSupply,
    ProcessResolver, SingletonGuard, WindowsError, boot_key, computer_name,
    current_foreground_hwnd, current_session_id, current_user_sid_string, hook_drop_count,
    init_monotonic_epoch, query_initial_session_state, query_power_supply, query_presence_active,
    request_message_loop_stop, run_message_loop, show_tray_balloon,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_LOG_BYTES: u64 = 1_048_576;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);
const WALLPAPER_CHECK_INTERVAL: Duration = Duration::from_secs(15);
const BROWSER_FRESHNESS_TTL_MS: i64 = 90_000;
const LECTURE_FRESHNESS_TTL_MS: i64 = 45_000;
const PHONE_LIVE_FRESH_TTL_MS: i64 = 180_000;
const PHONE_SYNC_FRESH_TTL_MS: i64 = 3_600_000;
const DEFAULT_ZONE: &str = "Africa/Cairo";

struct RedactedLogger {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl RedactedLogger {
    fn open(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let existing_len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        Self {
            path,
            file,
            written: existing_len,
        }
    }

    fn log(&mut self, utc_ms: i64, msg: &str) {
        if self.written >= MAX_LOG_BYTES {
            self.file = None;
            let rotated = self.path.with_extension("log.1");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&self.path, &rotated);
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
            self.written = 0;
        }
        if let Some(ref mut f) = self.file {
            let line = format!("[{utc_ms}] {msg}\n");
            if f.write_all(line.as_bytes()).is_ok() {
                let _ = f.flush();
                self.written += line.len() as u64;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PausedSetting {
    paused: bool,
    until_utc_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WallpaperConfig {
    enabled: bool,
    privacy_hidden: bool,
    theme: WallpaperTheme,
    allow_aliases: bool,
    show_score: bool,
    #[serde(default)]
    monitor_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SyncConfig {
    enabled: bool,
    bind_addr: Option<String>,
}

enum AgentMsg {
    Native(NativeEvent),
    Ipc {
        req: Box<Request>,
        auth_token: Option<String>,
        reply: SyncSender<Response>,
    },
    SyncHttp {
        method: String,
        path: String,
        peer: Option<PeerAuth>,
        body: Vec<u8>,
        reply: SyncSender<HttpResponse>,
    },
    EnrollHttp {
        method: String,
        path: String,
        body: Vec<u8>,
        reply: SyncSender<HttpResponse>,
    },
}

/// Convert an event's occurrence monotonic time into a conservative `(mono_ms, utc_ms)` pair
/// bounded by the current monotonic clock so boundary closures reflect occurrence time rather
/// than delayed processing time.
fn boundary_times(occ_mono_ms: i64, clock: &dyn Clock) -> (i64, i64) {
    let now_mono = clock.mono_ms();
    let now_utc = clock.now_utc_ms();
    if occ_mono_ms < 0 || occ_mono_ms > now_mono {
        return (now_mono, now_utc);
    }
    let lag_ms = now_mono.saturating_sub(occ_mono_ms);
    (occ_mono_ms, now_utc.saturating_sub(lag_ms))
}

fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("LifeOS")
}

fn load_or_create_device_id(storage: &mut Storage, now_utc_ms: i64) -> Uuid {
    if let Ok(Some(raw)) = storage.get_setting("device.id")
        && let Ok(id) = serde_json::from_str::<Uuid>(&raw)
    {
        return id;
    }
    let id = Uuid::new_v4();
    let json = serde_json::to_string(&id).unwrap();
    let _ = storage.set_setting("device.id", &json, now_utc_ms);
    id
}

fn load_paused_setting(storage: &mut Storage, now_utc_ms: i64) -> PausedSetting {
    if let Ok(Some(raw)) = storage.get_setting("capture.paused")
        && let Ok(parsed) = serde_json::from_str::<PausedSetting>(&raw)
        && parsed.paused
    {
        if let Some(until) = parsed.until_utc_ms
            && until <= now_utc_ms
        {
            let cleared = PausedSetting::default();
            save_paused_setting(storage, &cleared, now_utc_ms);
            return cleared;
        }
        return parsed;
    }
    PausedSetting::default()
}

fn save_paused_setting(storage: &mut Storage, setting: &PausedSetting, now_utc_ms: i64) {
    if let Ok(json) = serde_json::to_string(setting) {
        let _ = storage.set_setting("capture.paused", &json, now_utc_ms);
    }
}

fn load_wallpaper_config(storage: &Storage) -> WallpaperConfig {
    storage
        .get_setting("wallpaper.config")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<WallpaperConfig>(&s).ok())
        .unwrap_or_default()
}

fn save_wallpaper_config(storage: &mut Storage, cfg: &WallpaperConfig, now_utc_ms: i64) {
    if let Ok(json) = serde_json::to_string(cfg) {
        let _ = storage.set_setting("wallpaper.config", &json, now_utc_ms);
    }
}

fn load_sync_config(storage: &Storage) -> SyncConfig {
    storage
        .get_setting("sync.config")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<SyncConfig>(&s).ok())
        .unwrap_or_default()
}

fn save_sync_config(storage: &mut Storage, cfg: &SyncConfig, now_utc_ms: i64) {
    if let Ok(json) = serde_json::to_string(cfg) {
        let _ = storage.set_setting("sync.config", &json, now_utc_ms);
    }
}

fn active_mtls_peers(storage: &Storage) -> BTreeMap<String, PeerAuth> {
    let mut out = BTreeMap::new();
    if let Ok(reg) = protocol::active_peer_registry_on(storage.connection()) {
        for (fp, (peer_id, scopes)) in reg {
            out.insert(
                fp.clone(),
                PeerAuth {
                    peer_id,
                    scopes,
                    fingerprint: fp,
                },
            );
        }
    }
    out
}

fn start_mtls_server_for_bind(
    bind_str: &str,
    pki_dir: &Path,
    storage: &Storage,
    inbox: PrioritizedInbox<AgentMsg>,
) -> Result<(MtlsServerHandle, String), String> {
    let addr: SocketAddr = bind_str
        .parse()
        .map_err(|e| format!("invalid bind socket address '{bind_str}': {e}"))?;
    if !is_allowed_private_bind(addr.ip()) {
        return Err(format!(
            "refusing non-private bind address '{}' (must be loopback, RFC1918 LAN, or Tailscale CGNAT)",
            addr.ip()
        ));
    }
    let (ca, srv) =
        load_or_create_persistent_pki(pki_dir, &[addr.ip()]).map_err(|e| e.to_string())?;
    let srv_fp = srv.fingerprint.clone();
    let initial_peers = active_mtls_peers(storage);
    let handler = Arc::new(
        move |method: &str, path: &str, peer: Option<&PeerAuth>, body: &[u8]| {
            let (reply_tx, reply_rx) = sync_channel(1);
            if !inbox.try_send_normal(
                AgentMsg::SyncHttp {
                    method: method.to_string(),
                    path: path.to_string(),
                    peer: peer.cloned(),
                    body: body.to_vec(),
                    reply: reply_tx,
                },
                false,
            ) {
                return HttpResponse::bad_request("agent busy");
            }
            reply_rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| HttpResponse::bad_request("timeout"))
        },
    );
    let handle =
        MtlsServerHandle::start(addr, &ca.ca_cert_der, &srv, initial_peers, true, handler)?;
    Ok((handle, srv_fp))
}

fn start_enrollment_server_for_bind(
    bind_str: &str,
    pki_dir: &Path,
    inbox: PrioritizedInbox<AgentMsg>,
) -> Result<MtlsServerHandle, String> {
    let base: SocketAddr = bind_str
        .parse()
        .map_err(|e| format!("invalid bind socket address '{bind_str}': {e}"))?;
    if !is_allowed_private_bind(base.ip()) {
        return Err(format!(
            "refusing non-private enrollment bind address '{}'",
            base.ip()
        ));
    }
    let (ca, srv) =
        load_or_create_persistent_pki(pki_dir, &[base.ip()]).map_err(|e| e.to_string())?;
    let handler = Arc::new(
        move |method: &str, path: &str, _peer: Option<&PeerAuth>, body: &[u8]| {
            let (reply_tx, reply_rx) = sync_channel(1);
            if !inbox.try_send_normal(
                AgentMsg::EnrollHttp {
                    method: method.to_string(),
                    path: path.to_string(),
                    body: body.to_vec(),
                    reply: reply_tx,
                },
                false,
            ) {
                return HttpResponse::bad_request("agent busy");
            }
            reply_rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| HttpResponse::bad_request("timeout"))
        },
    );
    let enroll_port = base.port().checked_add(1).unwrap_or(0);
    let primary_addr = SocketAddr::new(base.ip(), enroll_port);
    MtlsServerHandle::start(
        primary_addr,
        &ca.ca_cert_der,
        &srv,
        BTreeMap::new(),
        false,
        handler.clone(),
    )
    .or_else(|_| {
        MtlsServerHandle::start(
            SocketAddr::new(base.ip(), 0),
            &ca.ca_cert_der,
            &srv,
            BTreeMap::new(),
            false,
            handler,
        )
    })
}

fn handle_enroll_http(
    method: &str,
    path: &str,
    body: &[u8],
    storage: &mut Storage,
    now_utc_ms: i64,
) -> HttpResponse {
    match (method, path) {
        ("POST", "/v1/pair/claim") => {
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) else {
                return HttpResponse::bad_request("invalid json");
            };
            let Some(invite_id) = val.get("invite_id").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing invite_id");
            };
            let Some(token) = val.get("token").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing token");
            };
            let Some(csr_pem) = val.get("csr_pem").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing csr_pem");
            };
            let scopes: Vec<String> = val
                .get("scopes")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            match protocol::claim_invite_with_csr_on(
                storage.connection_mut(),
                invite_id,
                token,
                csr_pem,
                &scopes,
                now_utc_ms,
            ) {
                Ok(Some(claimed)) => HttpResponse::ok_json(
                    serde_json::to_vec(&serde_json::json!({
                        "claimed": true,
                        "invite_id": claimed.invite_id,
                        "csr_fingerprint": claimed.csr_fingerprint,
                        "poll_secret": claimed.poll_secret,
                    }))
                    .unwrap_or_default(),
                ),
                Ok(None) => HttpResponse::denied("DENIED"),
                Err(e) => HttpResponse::bad_request(&e.to_string()),
            }
        }
        ("POST", "/v1/pair/status") => {
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) else {
                return HttpResponse::bad_request("invalid json");
            };
            let Some(invite_id) = val.get("invite_id").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing invite_id");
            };
            let Some(poll_secret) = val.get("poll_secret").and_then(serde_json::Value::as_str)
            else {
                return HttpResponse::bad_request("missing poll_secret");
            };
            let Some(csr_fp) = val
                .get("csr_fingerprint")
                .and_then(serde_json::Value::as_str)
            else {
                return HttpResponse::bad_request("missing csr_fingerprint");
            };
            match protocol::poll_invite_status_on(
                storage.connection_mut(),
                invite_id,
                poll_secret,
                csr_fp,
                now_utc_ms,
            ) {
                Ok(status) => {
                    HttpResponse::ok_json(serde_json::to_vec(&status).unwrap_or_default())
                }
                Err(e) => HttpResponse::bad_request(&e.to_string()),
            }
        }
        _ => HttpResponse::not_found(),
    }
}

fn automation_status_from_storage(storage: &Storage) -> Result<AutomationStatusInfo, String> {
    let s = automation::state_on(storage.connection()).map_err(|e| e.to_string())?;
    let rows = automation::rows_on(storage.connection()).map_err(|e| e.to_string())?;
    let pending_outbox = rows
        .iter()
        .filter(|r| matches!(r.status.as_str(), "pending" | "inflight"))
        .count();
    Ok(AutomationStatusInfo {
        consent: s.consent,
        halted: s.halted,
        policy_generation: s.policy_generation.max(0) as u64,
        focus_session: s.focus_session,
        focus_revision: s.focus_revision.max(0) as u64,
        focus_until: s.focus_until,
        lecture_id: s.lecture_id,
        notice_count: s.notice_count.max(0) as u32,
        focus_control_feature_enabled: s.focus_control_feature_enabled,
        pending_outbox,
    })
}

struct V2Runtime<'a> {
    storage: &'a mut Storage,
    bus: &'a mut EventBus,
    clock: &'a SystemClock,
    pki_dir: &'a Path,
    sync_cfg: &'a mut SyncConfig,
    mtls_srv: &'a mut Option<MtlsServerHandle>,
    enroll_srv: &'a mut Option<MtlsServerHandle>,
    srv_fp: &'a mut Option<String>,
    inbox: &'a PrioritizedInbox<AgentMsg>,
    pause_state: &'a PausedSetting,
    wallpaper_privacy: bool,
    browser_health: &'a str,
    lecture_health: &'a str,
}

fn handle_v2_ipc_request(req: Request, v2: V2Runtime<'_>) -> Response {
    let now = v2.clock.now_utc_ms();
    let now_sec = now / 1000;
    match req {
        Request::SyncStatus => {
            let devices = protocol::list_devices_on(v2.storage.connection()).unwrap_or_default();
            let active_devices = devices.iter().filter(|d| d.active).count();
            let feat = automation::state_on(v2.storage.connection())
                .map(|s| s.focus_control_feature_enabled)
                .unwrap_or(false);
            Response::SyncStatus(SyncStatusInfo {
                enabled: v2.sync_cfg.enabled && v2.mtls_srv.is_some(),
                bind_addr: v2
                    .mtls_srv
                    .as_ref()
                    .map(|s| s.addr().to_string())
                    .or_else(|| v2.sync_cfg.bind_addr.clone()),
                server_fingerprint: v2.srv_fp.clone(),
                active_devices,
                focus_control_feature_enabled: feat,
            })
        }
        Request::SyncEnable { bind_addr } => {
            if let Some(old) = v2.mtls_srv.take() {
                old.stop();
            }
            match start_mtls_server_for_bind(&bind_addr, v2.pki_dir, v2.storage, v2.inbox.clone()) {
                Ok((srv, fp)) => {
                    let bound = srv.addr().to_string();
                    *v2.mtls_srv = Some(srv);
                    *v2.srv_fp = Some(fp.clone());
                    v2.sync_cfg.enabled = true;
                    v2.sync_cfg.bind_addr = Some(bound.clone());
                    save_sync_config(v2.storage, v2.sync_cfg, now);
                    let devices =
                        protocol::list_devices_on(v2.storage.connection()).unwrap_or_default();
                    let active_devices = devices.iter().filter(|d| d.active).count();
                    let feat = automation::state_on(v2.storage.connection())
                        .map(|s| s.focus_control_feature_enabled)
                        .unwrap_or(false);
                    Response::SyncStatus(SyncStatusInfo {
                        enabled: true,
                        bind_addr: Some(bound),
                        server_fingerprint: Some(fp),
                        active_devices,
                        focus_control_feature_enabled: feat,
                    })
                }
                Err(e) => Response::Error {
                    code: "SYNC_BIND_REJECTED".to_string(),
                    message: e,
                },
            }
        }
        Request::SyncDisable => {
            if let Some(old) = v2.enroll_srv.take() {
                old.stop();
            }
            if let Some(old) = v2.mtls_srv.take() {
                old.stop();
            }
            v2.sync_cfg.enabled = false;
            save_sync_config(v2.storage, v2.sync_cfg, now);
            Response::Ack {
                ok: true,
                message: "sync server disabled".to_string(),
            }
        }
        Request::SyncDevices => match protocol::list_devices_on(v2.storage.connection()) {
            Ok(devices) => Response::SyncDevices { devices },
            Err(e) => Response::Error {
                code: "SYNC_ERROR".to_string(),
                message: e.to_string(),
            },
        },
        Request::SyncRevoke { peer_id, purge } => {
            let pid = peer_id.hyphenated().to_string();
            match protocol::revoke_on(v2.storage.connection_mut(), &pid, purge, now) {
                Ok(fp_opt) => {
                    if let (Some(fp), Some(srv)) = (fp_opt.as_deref(), v2.mtls_srv.as_ref()) {
                        srv.revoke_fingerprint(fp);
                        srv.set_peers(active_mtls_peers(v2.storage));
                    }
                    Response::Ack {
                        ok: true,
                        message: format!("revoked {pid} (purge={purge})"),
                    }
                }
                Err(e) => Response::Error {
                    code: "SYNC_REVOKE_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::PairCreate => {
            if v2.srv_fp.is_none()
                && let Ok((_ca, srv)) = load_or_create_persistent_pki(v2.pki_dir, &[])
            {
                *v2.srv_fp = Some(srv.fingerprint);
            }
            if v2.sync_cfg.enabled
                && v2.enroll_srv.is_none()
                && let Some(ref bind_addr) = v2.sync_cfg.bind_addr
                && let Ok(esrv) =
                    start_enrollment_server_for_bind(bind_addr, v2.pki_dir, v2.inbox.clone())
            {
                *v2.enroll_srv = Some(esrv);
            }
            match protocol::create_invite_on(v2.storage.connection_mut(), now, v2.srv_fp.as_deref())
            {
                Ok(inv) => Response::PairInvite(inv),
                Err(e) => Response::Error {
                    code: "PAIR_CREATE_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::PairList => {
            match protocol::list_invites_on(v2.storage.connection(), v2.srv_fp.as_deref()) {
                Ok(invites) => Response::PairInvites { invites },
                Err(e) => Response::Error {
                    code: "PAIR_LIST_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::PairApprove {
            invite_id,
            csr_fingerprint,
            scopes,
        } => {
            let (ca, _srv) = match load_or_create_persistent_pki(v2.pki_dir, &[]) {
                Ok(pair) => pair,
                Err(e) => {
                    return Response::Error {
                        code: "PAIR_PKI_ERROR".to_string(),
                        message: e.to_string(),
                    };
                }
            };
            match protocol::approve_and_issue_invite_on(
                v2.storage.connection_mut(),
                &ca,
                &invite_id,
                &csr_fingerprint,
                &scopes,
                "Paired Android",
                now,
            ) {
                Ok(issued) => {
                    if let Some(srv) = v2.mtls_srv.as_ref() {
                        srv.set_peers(active_mtls_peers(v2.storage));
                    }
                    Response::Ack {
                        ok: true,
                        message: format!(
                            "approved peer={} epoch={} rev={} cert_fp={}",
                            issued.peer_id,
                            issued.epoch,
                            issued.revision,
                            issued.issued_cert_fingerprint
                        ),
                    }
                }
                Err(e) => Response::Error {
                    code: "PAIR_APPROVE_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::PairCancel { invite_id } => {
            match protocol::cancel_invite_on(v2.storage.connection_mut(), &invite_id) {
                Ok(()) => {
                    if !protocol::has_active_enrollment_invites_on(v2.storage.connection(), now)
                        .unwrap_or(false)
                        && let Some(esrv) = v2.enroll_srv.take()
                    {
                        esrv.stop();
                    }
                    Response::Ack {
                        ok: true,
                        message: format!("cancelled invite {invite_id}"),
                    }
                }
                Err(e) => Response::Error {
                    code: "PAIR_CANCEL_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::AutomationStatus => match automation_status_from_storage(v2.storage) {
            Ok(st) => Response::AutomationStatus(st),
            Err(e) => Response::Error {
                code: "AUTOMATION_ERROR".to_string(),
                message: e,
            },
        },
        Request::AutomationConsent => {
            if let Err(e) = automation::consent_on(v2.storage.connection_mut()) {
                return Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e.to_string(),
                };
            }
            match automation_status_from_storage(v2.storage) {
                Ok(st) => Response::AutomationStatus(st),
                Err(e) => Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e,
                },
            }
        }
        Request::AutomationRevoke => {
            let ev = serde_json::json!({
                "id": format!("revoke-{now}"),
                "type": "automation.revoke",
                "source": "user",
                "time": now_sec,
                "origin": "live",
                "data": {},
            });
            if let Err(e) = automation::ingest_on(v2.storage.connection_mut(), "user", &ev, now_sec)
            {
                return Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e.to_string(),
                };
            }
            match automation_status_from_storage(v2.storage) {
                Ok(st) => Response::AutomationStatus(st),
                Err(e) => Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e,
                },
            }
        }
        Request::AutomationOutbox => match automation::rows_on(v2.storage.connection()) {
            Ok(rows) => Response::AutomationOutbox {
                rows: rows
                    .into_iter()
                    .map(|r| OutboxRowInfo {
                        id: r.id,
                        event_id: r.event_id,
                        action: r.action,
                        session_id: r.session_id,
                        revision: r.revision.max(0) as u64,
                        generation: r.generation.max(0) as u64,
                        expires: r.expires,
                        status: r.status,
                        attempts: r.attempts.max(0) as u32,
                        next_attempt: r.next_attempt,
                    })
                    .collect(),
            },
            Err(e) => Response::Error {
                code: "AUTOMATION_ERROR".to_string(),
                message: e.to_string(),
            },
        },
        Request::AutomationDryRun {
            event_type,
            session_id,
            confidence,
            sustained_seconds,
            quiet,
            private,
            conflict,
        } => match automation::dry_run_on(
            v2.storage.connection(),
            &event_type,
            session_id.as_deref(),
            confidence.as_deref(),
            sustained_seconds,
            quiet,
            private,
            conflict,
            now_sec,
        ) {
            Ok(res) => Response::AutomationDryRun(AutomationDryRunResult {
                would_fire: res.would_fire,
                reason: res.reason,
                actions: res.actions,
            }),
            Err(e) => Response::Error {
                code: "AUTOMATION_ERROR".to_string(),
                message: e.to_string(),
            },
        },
        Request::FocusStart {
            session_id,
            duration_sec,
            lecture_id,
        } => {
            let ev = serde_json::json!({
                "id": format!("start-{session_id}-{now}"),
                "type": "focus.start",
                "source": "user",
                "time": now_sec,
                "origin": "live",
                "data": {
                    "session": session_id,
                    "duration": duration_sec,
                    "lecture_id": lecture_id,
                },
            });
            match automation::ingest_on(v2.storage.connection_mut(), "user", &ev, now_sec) {
                Ok(res) if res == "started" || res == "already active" => {
                    match automation_status_from_storage(v2.storage) {
                        Ok(st) => Response::AutomationStatus(st),
                        Err(e) => Response::Error {
                            code: "AUTOMATION_ERROR".to_string(),
                            message: e,
                        },
                    }
                }
                Ok(reason) => Response::Error {
                    code: "FOCUS_START_REJECTED".to_string(),
                    message: reason,
                },
                Err(e) => Response::Error {
                    code: "FOCUS_START_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::FocusStop { session_id } => {
            let ev = serde_json::json!({
                "id": format!("stop-{session_id}-{now}"),
                "type": "focus.stop",
                "source": "user",
                "time": now_sec,
                "origin": "live",
                "data": { "session": session_id },
            });
            match automation::ingest_on(v2.storage.connection_mut(), "user", &ev, now_sec) {
                Ok(_) => match automation_status_from_storage(v2.storage) {
                    Ok(st) => Response::AutomationStatus(st),
                    Err(e) => Response::Error {
                        code: "AUTOMATION_ERROR".to_string(),
                        message: e,
                    },
                },
                Err(e) => Response::Error {
                    code: "FOCUS_STOP_ERROR".to_string(),
                    message: e.to_string(),
                },
            }
        }
        Request::FocusEnableRemoteControl { ack_safety_gate } => {
            if !ack_safety_gate {
                return Response::Error {
                    code: "SAFETY_GATE_REQUIRED".to_string(),
                    message: "ack_safety_gate must be true after completing native Redmi Note 10S safety gate (M7-07/M8-04)".to_string(),
                };
            }
            if let Err(e) =
                automation::set_focus_control_feature_on(v2.storage.connection_mut(), true)
            {
                return Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e.to_string(),
                };
            }
            match automation_status_from_storage(v2.storage) {
                Ok(st) => Response::AutomationStatus(st),
                Err(e) => Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e,
                },
            }
        }
        Request::FocusDisableRemoteControl => {
            if let Err(e) =
                automation::set_focus_control_feature_on(v2.storage.connection_mut(), false)
            {
                return Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e.to_string(),
                };
            }
            match automation_status_from_storage(v2.storage) {
                Ok(st) => Response::AutomationStatus(st),
                Err(e) => Response::Error {
                    code: "AUTOMATION_ERROR".to_string(),
                    message: e,
                },
            }
        }
        _ => {
            let _ = (
                &v2.bus,
                v2.pause_state,
                v2.wallpaper_privacy,
                v2.browser_health,
                v2.lecture_health,
            );
            Response::Error {
                code: "UNREACHABLE".to_string(),
                message: "unexpected non-v2 request".to_string(),
            }
        }
    }
}

fn handle_sync_http(
    method: &str,
    path: &str,
    peer: Option<&PeerAuth>,
    body: &[u8],
    v2: &mut V2Runtime<'_>,
) -> HttpResponse {
    let Some(peer_auth) = peer else {
        return HttpResponse::denied("DENIED");
    };
    let now = v2.clock.now_utc_ms();

    match (method, path) {
        ("GET", "/v1/health") => {
            let payload = serde_json::json!({
                "ok": true,
                "peer": peer_auth.peer_id,
                "scopes": peer_auth.scopes,
            });
            HttpResponse::ok_json(serde_json::to_vec(&payload).unwrap_or_default())
        }
        ("GET", "/v1/time") => {
            let payload = serde_json::json!({ "server_utc_ms": now });
            HttpResponse::ok_json(serde_json::to_vec(&payload).unwrap_or_default())
        }
        ("POST", "/v1/sync/op") => {
            if !peer_auth.has_scope("usage:write") {
                return HttpResponse::denied("DENIED");
            }
            let Ok(op_val) = serde_json::from_slice::<serde_json::Value>(body) else {
                return HttpResponse::bad_request("invalid json");
            };
            match protocol::ingest_op_on(
                v2.storage.connection_mut(),
                &peer_auth.peer_id,
                &op_val,
                now,
            ) {
                Ok(ack) => HttpResponse::ok_json(serde_json::to_vec(&ack).unwrap_or_default()),
                Err(e) => HttpResponse::bad_request(&e.to_string()),
            }
        }
        ("GET", "/v1/snapshot/today") => {
            if !peer_auth.has_scope("snapshot:read") {
                return HttpResponse::denied("DENIED");
            }
            match build_daily_snapshot(
                v2.storage,
                v2.bus,
                None,
                now,
                SnapshotRuntime {
                    paused: v2.pause_state.paused,
                    wallpaper_privacy: v2.wallpaper_privacy,
                    browser_health: v2.browser_health.to_string(),
                    lecture_health: v2.lecture_health.to_string(),
                },
            ) {
                Ok(snap) => HttpResponse::ok_json(serde_json::to_vec(&snap).unwrap_or_default()),
                Err(e) => HttpResponse::bad_request(&e),
            }
        }
        ("POST", "/v1/focus/poll") => {
            if !peer_auth.has_scope("focus:receive") {
                return HttpResponse::denied("DENIED");
            }
            let Ok(req_val) = serde_json::from_slice::<serde_json::Value>(body) else {
                return HttpResponse::bad_request("invalid json");
            };
            let Some(nonce) = req_val.get("nonce").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing single-use poll nonce");
            };
            let phone_actual = req_val
                .get("phone_actual")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("available");
            let _ = protocol::update_device_live_status_on(
                v2.storage.connection_mut(),
                &peer_auth.peer_id,
                phone_actual,
                true,
                now,
            );
            let Ok(grant) = protocol::grant_on(v2.storage.connection(), &peer_auth.peer_id) else {
                return HttpResponse::denied("DENIED");
            };
            let feat_enabled = automation::state_on(v2.storage.connection())
                .map(|s| s.focus_control_feature_enabled)
                .unwrap_or(false);
            match automation::poll_focus_command_on(
                v2.storage.connection_mut(),
                &peer_auth.peer_id,
                &grant.epoch,
                grant.revision,
                nonce,
                now,
            ) {
                Ok(cmd_opt) => {
                    let payload = serde_json::json!({
                        "command": cmd_opt,
                        "feature_enabled": feat_enabled,
                        "server_utc_ms": now,
                    });
                    HttpResponse::ok_json(serde_json::to_vec(&payload).unwrap_or_default())
                }
                Err(e) => HttpResponse::bad_request(&e.to_string()),
            }
        }
        ("POST", "/v1/focus/ack") => {
            if !peer_auth.has_scope("focus:status") {
                return HttpResponse::denied("DENIED");
            }
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) else {
                return HttpResponse::bad_request("invalid json");
            };
            let Some(cmd_id) = val.get("id").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing command id");
            };
            let Some(nonce) = val.get("nonce").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing ack nonce");
            };
            let Some(result) = val.get("result").and_then(serde_json::Value::as_str) else {
                return HttpResponse::bad_request("missing result");
            };
            let phone_actual = val
                .get("phone_actual")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(result);
            let _ = protocol::update_device_live_status_on(
                v2.storage.connection_mut(),
                &peer_auth.peer_id,
                phone_actual,
                true,
                now,
            );
            match automation::ack_focus_command_on(
                v2.storage.connection_mut(),
                &peer_auth.peer_id,
                cmd_id,
                nonce,
                result,
                now,
            ) {
                Ok(()) => HttpResponse::ok_json(
                    serde_json::to_vec(&serde_json::json!({"ok": true})).unwrap_or_default(),
                ),
                Err(e) => HttpResponse::bad_request(&e.to_string()),
            }
        }
        _ => HttpResponse::not_found(),
    }
}

fn load_active_rules(storage: &Storage) -> (u64, RuleConfig) {
    if let Ok(Some((rev, json))) = storage.get_latest_rules()
        && let Ok(mut cfg) = serde_json::from_str::<RuleConfig>(&json)
    {
        cfg.version = rev;
        return (rev, cfg);
    }
    let starter = RuleConfig::starter();
    (starter.version, starter)
}

fn foreground_state_from_app(app: ForegroundApp, rules: &RuleConfig) -> StreamState {
    match app {
        ForegroundApp::App(name) => {
            if rules.is_app_excluded(&name) {
                StreamState::gap(Coverage::Redacted, "excluded_app")
            } else {
                StreamState::observed("focused", Some(name))
            }
        }
        ForegroundApp::Unknown { reason } => StreamState::gap(Coverage::Unknown, reason),
    }
}

fn source_freshness_label(rec: &StreamRecorder, now_mono_ms: i64, ttl_ms: i64) -> String {
    match rec.last_observed_mono_ms {
        Some(last_m) if rec.is_open() && now_mono_ms.saturating_sub(last_m) <= ttl_ms => {
            "available".to_string()
        }
        Some(_) => "unavailable".to_string(),
        None => "unknown".to_string(),
    }
}

fn stream_status_freshness(rec: &StreamRecorder, now_mono_ms: i64, ttl_ms: i64) -> String {
    match rec.last_observed_mono_ms {
        Some(last_m) if rec.is_open() && now_mono_ms.saturating_sub(last_m) <= ttl_ms => {
            "live".to_string()
        }
        Some(_) => "stale".to_string(),
        None => "unavailable".to_string(),
    }
}

fn presence_state(active: bool) -> StreamState {
    if active {
        StreamState::observed("active", None)
    } else {
        StreamState::observed("idle", None)
    }
}

fn power_state(supply: PowerSupply) -> StreamState {
    match supply {
        PowerSupply::Ac => StreamState::observed("ac", None),
        PowerSupply::Battery => StreamState::observed("battery", None),
        PowerSupply::Unknown => StreamState::gap(Coverage::Unknown, "power_status_unknown"),
    }
}

fn session_state_from_initial(init: InitialSessionState) -> (StreamState, bool) {
    match init {
        InitialSessionState::Unlocked => (StreamState::observed("unlocked", None), true),
        InitialSessionState::Locked => (StreamState::observed("locked", None), false),
        InitialSessionState::Unknown => (
            StreamState::gap(Coverage::Unknown, "initial_session_unknown"),
            false,
        ),
    }
}

fn today_local_date(now_utc_ms: i64, zone: &str) -> String {
    let dt = DateTime::from_timestamp_millis(now_utc_ms).unwrap_or_else(chrono::Utc::now);
    if let Ok(tz) = zone.parse::<Tz>() {
        dt.with_timezone(&tz).format("%Y-%m-%d").to_string()
    } else {
        dt.format("%Y-%m-%d").to_string()
    }
}

struct SnapshotRuntime {
    paused: bool,
    wallpaper_privacy: bool,
    browser_health: String,
    lecture_health: String,
}

fn build_daily_snapshot(
    storage: &Storage,
    bus: &mut EventBus,
    local_date_opt: Option<&str>,
    now_utc_ms: i64,
    rt: SnapshotRuntime,
) -> Result<DailySnapshot, String> {
    let (rule_rev, rules_cfg) = load_active_rules(storage);
    let date_str = match local_date_opt {
        Some(d) => d.to_string(),
        None => today_local_date(now_utc_ms, DEFAULT_ZONE),
    };
    let plan_spec_opt = storage.get_plan(&date_str).map_err(|e| e.to_string())?;
    let zone = plan_spec_opt
        .as_ref()
        .map(|p| p.timezone.clone())
        .unwrap_or_else(|| DEFAULT_ZONE.to_string());
    let (day_start, day_end) = day_bounds(&date_str, &zone).map_err(|e| e.to_string())?;

    let db_rows = storage
        .load_intervals_for_fusion(day_start, day_end)
        .map_err(|e| e.to_string())?;
    let source_spans: Vec<SourceSpan> = db_rows.iter().map(SourceSpan::from_fusion_row).collect();
    let db_ovs = storage
        .list_overrides(day_start, day_end)
        .map_err(|e| e.to_string())?;
    let ctx_ovs: Vec<ContextOverride> = db_ovs.iter().map(ContextOverride::from_record).collect();
    let db_manual = storage
        .list_manual_records(day_start, day_end)
        .map_err(|e| e.to_string())?;
    let manual_entries: Vec<ManualEntry> = db_manual.iter().map(ManualEntry::from_record).collect();

    let ctx_plan = plan_spec_opt.as_ref().map(|p| ContextPlan {
        mode: if p.rest_day { "break" } else { "focus" }.to_string(),
        allowed_categories: p.allowed_categories.clone(),
        allowed_projects: p.allowed_projects.clone(),
        blocked_categories: p.blocked_categories.clone(),
    });

    let eval_end = now_utc_ms.min(day_end).max(day_start + 1);
    let fused = context::fuse(
        &source_spans,
        day_start,
        eval_end,
        ctx_plan.as_ref(),
        &ctx_ovs,
        IDLE_THRESHOLD_MS as i64,
        &rules_cfg,
    )
    .map_err(str::to_string)?;
    let slices: Vec<Slice> = fused.iter().map(Slice::from_fused).collect();

    let mut wallpaper_tasks = Vec::new();
    let (plan_status, plan_rev, aligned_ms, target_ms, coverage, completed, planned, score) =
        match plan_spec_opt {
            Some(ref spec) => {
                let plan_input = PlanInput::from_spec(spec).map_err(|e| e.to_string())?;
                let report = evaluate(
                    &plan_input,
                    &slices,
                    &manual_entries,
                    None,
                    Some(now_utc_ms),
                    spec.finalized,
                )
                .map_err(|e| e.to_string())?;

                for o in &spec.outcomes {
                    wallpaper_tasks.push(SnapshotTask {
                        task_id: o.task_id.clone(),
                        status: o.status_text.clone(),
                        public_alias: o.public_alias.clone(),
                        alias_approved: o.alias_approved,
                    });
                }

                let aligned = report.elapsed.as_ref().map(|e| e.aligned_ms);
                let cov = report.elapsed.as_ref().and_then(|e| e.coverage);
                let comp = report.outcomes.as_ref().map(|o| o.completed_tasks as u64);
                let pln = report.outcomes.as_ref().map(|o| o.planned_tasks as u64);
                let sc = SnapshotScore {
                    status: report.status.clone(),
                    value: report.score,
                    lower: report.score_range.map(|(lo, _)| lo),
                    upper: report.score_range.map(|(_, hi)| hi),
                };
                (
                    report.status,
                    spec.revision,
                    aligned,
                    (spec.target_ms > 0).then_some(spec.target_ms),
                    cov,
                    comp,
                    pln,
                    sc,
                )
            }
            None => {
                let unplanned =
                    unplanned_day(&slices, day_start, eval_end, None).map_err(|e| e.to_string())?;
                let observed_ms = unplanned.raw.evidence_qualified_ms;
                (
                    "no_plan".to_string(),
                    0,
                    None,
                    None,
                    (observed_ms > 0).then_some(1.0),
                    None,
                    None,
                    SnapshotScore {
                        status: "no_plan".to_string(),
                        value: None,
                        lower: None,
                        upper: None,
                    },
                )
            }
        };

    // If daily plan has no outcomes (or no active plan), project LifeOS-native planned tasks for this date
    if wallpaper_tasks.is_empty()
        && let Ok(native_tasks) = storage.list_tasks(Some(&date_str), None, None)
    {
        for t in native_tasks {
            if matches!(
                t.status,
                lifeos_contracts::TaskStatus::Todo
                    | lifeos_contracts::TaskStatus::InProgress
                    | lifeos_contracts::TaskStatus::Done
            ) {
                wallpaper_tasks.push(SnapshotTask {
                    task_id: t.task_id,
                    status: t.status.as_str().to_string(),
                    public_alias: t.public_alias,
                    alias_approved: t.alias_approved,
                });
            }
        }
    }

    let devices = protocol::list_devices_on(storage.connection()).unwrap_or_default();
    let active_phone = devices.iter().find(|d| d.active);
    let phone_live_fresh = active_phone.is_some_and(|d| {
        d.phone_confirmed_fresh
            && d.last_live_utc_ms
                .is_some_and(|ts| now_utc_ms.saturating_sub(ts) <= PHONE_LIVE_FRESH_TTL_MS)
    });
    let phone_sync_fresh = active_phone.is_some_and(|d| {
        d.last_synced_utc_ms
            .or(d.last_live_utc_ms)
            .is_some_and(|ts| now_utc_ms.saturating_sub(ts) <= PHONE_SYNC_FRESH_TTL_MS)
    });
    // Never equate enrolled/ever-seen with live: enforce explicit freshness expiry
    let android_health = if active_phone.is_some() {
        if phone_live_fresh || phone_sync_fresh {
            "available"
        } else {
            "unavailable"
        }
    } else if devices.is_empty() {
        "unavailable"
    } else {
        "revoked"
    };
    let auto_state = automation::state_on(storage.connection()).ok();
    let focus_state = match auto_state.as_ref().and_then(|s| s.focus_session.as_ref()) {
        Some(_) => "active".to_string(),
        None => "idle".to_string(),
    };
    let phone_actual = match active_phone {
        Some(d) if phone_live_fresh => d.phone_actual.clone(),
        Some(d) if d.phone_actual == "applied" => "expired".to_string(),
        _ => "unavailable".to_string(),
    };
    let phone_confirmed_fresh = phone_live_fresh;

    let seq = bus.next_snapshot_seq();
    let snap = DailySnapshot {
        schema_version: 1,
        engine_epoch: bus.engine_epoch(),
        snapshot_seq: seq,
        local_date: date_str,
        zone,
        as_of_ms: now_utc_ms,
        plan_status,
        plan_revision: plan_rev,
        rule_version: rule_rev,
        study: SnapshotStudy {
            aligned_ms,
            target_ms,
            coverage,
            observed_total_ms: Some(
                slices
                    .iter()
                    .filter(|s| {
                        s.category != "unknown" && s.category != "idle" && s.category != "private"
                    })
                    .map(|s| (s.end - s.start).max(0))
                    .sum(),
            ),
        },
        outcomes: SnapshotOutcomes { completed, planned },
        focus: SnapshotFocus {
            state: focus_state,
            phone_actual,
            phone_confirmed_fresh,
        },
        health: SnapshotHealth {
            desktop: if rt.paused { "paused" } else { "available" }.to_string(),
            browser: rt.browser_health,
            student_tracker: rt.lecture_health,
            android: android_health.to_string(),
        },
        wallpaper_tasks,
        score,
        privacy: SnapshotPrivacy {
            projection: "wallpaper-redacted".to_string(),
            paused: rt.paused || rt.wallpaper_privacy,
        },
    };
    bus.publish_snapshot(snap.clone());
    Ok(snap)
}

fn default_monitor() -> Monitor {
    Monitor {
        width: 1920,
        height: 1080,
        work: (0, 0, 1920, 1040),
        icon_fraction: 0.25,
        icon_side: "left".to_string(),
    }
}

#[cfg(windows)]
fn primary_monitor_geometry() -> Monitor {
    ComDesktopWallpaper::open()
        .and_then(|com| com.enumerate_monitors())
        .ok()
        .and_then(|list| list.into_iter().next().map(|(_, m)| m))
        .unwrap_or_else(default_monitor)
}

#[cfg(not(windows))]
fn primary_monitor_geometry() -> Monitor {
    default_monitor()
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn refresh_native_wallpapers(
    storage: &mut Storage,
    cfg: &WallpaperConfig,
    snap: &DailySnapshot,
    controller: &mut SnapshotController,
    gate: &mut RefreshGate,
    mono_ms: i64,
    dir: &Path,
    forced: bool,
) -> Result<String, String> {
    if !cfg.enabled {
        return Ok("disabled".to_string());
    }
    let _ = controller.apply(snap, mono_ms, snap.as_of_ms);
    let view = controller.current(mono_ms);
    gate.suppressed = is_fullscreen_suppressed();
    let com = ComDesktopWallpaper::open()?;
    let (compat, compat_note) = com.check_position_compatibility();
    if !compat {
        return Err(compat_note.unwrap_or_else(|| "incompatible wallpaper mode".to_string()));
    }
    let monitors = com.enumerate_monitors()?;
    let (mon_id, mon_geo) = match cfg.monitor_id.as_deref() {
        Some(selected) => monitors
            .into_iter()
            .find(|(id, _)| id == selected)
            .ok_or_else(|| format!("selected monitor '{selected}' is not attached"))?,
        None => monitors
            .into_iter()
            .next()
            .ok_or_else(|| "no active display monitors found".to_string())?,
    };
    let layout_key = format!(
        "{}x{}:{}",
        mon_geo.width,
        mon_geo.height,
        cfg.theme.as_str()
    );
    let (should, hash) = gate.decision(&view, &layout_key, mono_ms, forced);
    if !should {
        return Ok("skipped (unchanged or rate-limited)".to_string());
    }

    let mut existing = storage
        .list_wallpaper_ownership()
        .map_err(|e| e.to_string())?;
    let mut ownership = WallpaperOwnership::new(com);
    if existing.is_empty() {
        ownership
            .enable(&[mon_id.as_str()], compat)
            .map_err(|e| e.to_string())?;
    } else {
        ownership.enabled = true;
        for rec in existing.drain(..) {
            ownership.monitors.insert(
                rec.monitor_id,
                lifeos_desktop::model::MonitorOwnership {
                    original: rec.original_path,
                    last: rec.last_applied_path,
                    owned: rec.owned,
                },
            );
        }
    }

    // Alternate output path between two files so Explorer/IDesktopWallpaper
    // always detects a new path and repaints cleanly instead of serving stale cache.
    let last_path = ownership
        .monitors
        .get(&mon_id)
        .and_then(|st| st.last.as_deref())
        .unwrap_or("");
    let file_name = if last_path.ends_with("frame_a.png") {
        "frame_b.png"
    } else {
        "frame_a.png"
    };
    let out_png = dir.join("wallpaper").join(file_name);
    let img = render(&view, &mon_geo, cfg.theme).map_err(|e| e.to_string())?;
    atomic_png(&img, &out_png).map_err(|e| format!("write wallpaper png: {e}"))?;
    let out_str = out_png.to_string_lossy().into_owned();

    // Persist ownership journal with pending_path BEFORE first native COM SetWallpaper apply
    for (mid, st) in &ownership.monitors {
        let _ = storage.upsert_wallpaper_ownership(&WallpaperOwnershipRecord {
            monitor_id: mid.clone(),
            original_path: st.original.clone(),
            last_applied_path: st.last.clone(),
            owned: st.owned,
            updated_utc_ms: snap.as_of_ms,
            pending_path: (mid == &mon_id).then(|| out_str.clone()),
            restore_error: None,
        });
    }

    let outcome = ownership.apply(&mon_id, &out_str);

    for (mid, st) in &ownership.monitors {
        let _ = storage.upsert_wallpaper_ownership(&WallpaperOwnershipRecord {
            monitor_id: mid.clone(),
            original_path: st.original.clone(),
            last_applied_path: st.last.clone(),
            owned: st.owned,
            updated_utc_ms: snap.as_of_ms,
            pending_path: None,
            restore_error: None,
        });
    }

    match outcome {
        ApplyOutcome::Applied => {
            gate.committed(&view, hash, mono_ms);
            Ok(format!("applied {file_name}"))
        }
        ApplyOutcome::ExternalChange => Err(
            "external wallpaper change detected; relinquished ownership (run wallpaper disable then enable to retake)"
                .to_string(),
        ),
        ApplyOutcome::Failed => Err("IDesktopWallpaper::SetWallpaper failed".to_string()),
        ApplyOutcome::Uncertain => {
            Err("wallpaper readback mismatch after SetWallpaper".to_string())
        }
        ApplyOutcome::Disabled => Err("wallpaper ownership disabled".to_string()),
    }
}

#[cfg(windows)]
fn disable_native_wallpapers(storage: &mut Storage, now_utc_ms: i64) -> Result<String, String> {
    let existing = storage.list_wallpaper_ownership().unwrap_or_default();
    if existing.is_empty() {
        return Ok("no owned monitors".to_string());
    }
    let com = match ComDesktopWallpaper::open() {
        Ok(c) => c,
        Err(e) => {
            // Preserve recovery metadata on COM open failure!
            for mut rec in existing {
                rec.restore_error = Some(format!("COM open failed: {e}"));
                rec.updated_utc_ms = now_utc_ms;
                let _ = storage.upsert_wallpaper_ownership(&rec);
            }
            return Err(format!(
                "failed to open IDesktopWallpaper to restore original wallpaper (recovery journal preserved): {e}"
            ));
        }
    };
    let mut ownership = WallpaperOwnership::new(com);
    ownership.enabled = true;
    for rec in &existing {
        ownership.monitors.insert(
            rec.monitor_id.clone(),
            lifeos_desktop::model::MonitorOwnership {
                original: rec.original_path.clone(),
                last: rec.last_applied_path.clone(),
                owned: rec.owned,
            },
        );
    }
    let outcomes = ownership.disable();
    let mut failed = Vec::new();
    for mut rec in existing {
        if outcomes.get(&rec.monitor_id) == Some(&RestoreOutcome::RestoreFailed) {
            rec.restore_error =
                Some("IDesktopWallpaper::SetWallpaper failed restoring original".to_string());
            rec.updated_utc_ms = now_utc_ms;
            let _ = storage.upsert_wallpaper_ownership(&rec);
            failed.push(rec.monitor_id);
        }
    }
    if failed.is_empty() {
        let _ = storage.clear_wallpaper_ownership();
        Ok("wallpaper disabled and owned monitors restored".to_string())
    } else {
        Err(format!(
            "wallpaper disabled but restore failed for monitors {:?}; original paths preserved in journal",
            failed
        ))
    }
}

#[cfg(not(windows))]
fn disable_native_wallpapers(storage: &mut Storage, _now_utc_ms: i64) -> Result<String, String> {
    let _ = storage.clear_wallpaper_ownership();
    Ok("wallpaper disabled".to_string())
}

fn main() {
    let clock = SystemClock::new();
    let dir = data_dir();
    let mut logger = RedactedLogger::open(dir.join("logs").join("agent.log"));

    let sid = match current_user_sid_string() {
        Ok(s) => s,
        Err(e) => {
            logger.log(clock.now_utc_ms(), &format!("fatal sid error: {e}"));
            std::process::exit(1);
        }
    };
    let session_id = match current_session_id() {
        Ok(s) => s,
        Err(e) => {
            logger.log(clock.now_utc_ms(), &format!("fatal session error: {e}"));
            std::process::exit(1);
        }
    };

    let _singleton = match SingletonGuard::acquire(&sid) {
        Ok(g) => g,
        Err(WindowsError::AlreadyRunning) => {
            logger.log(
                clock.now_utc_ms(),
                "another agent instance already running; exiting 3",
            );
            std::process::exit(3);
        }
        Err(e) => {
            logger.log(clock.now_utc_ms(), &format!("fatal mutex error: {e}"));
            std::process::exit(1);
        }
    };

    let db_path = dir.join("lifeos.db");
    let mut storage = match Storage::open(&db_path) {
        Ok(s) => s,
        Err(e) => {
            logger.log(
                clock.now_utc_ms(),
                &format!("fatal storage open error: {e}"),
            );
            std::process::exit(1);
        }
    };

    let now_utc = clock.now_utc_ms();
    match storage.close_all_open_generations(CloseReason::Restart) {
        Ok(n) if n > 0 => logger.log(now_utc, &format!("closed {n} stale generations as restart")),
        Ok(_) => {}
        Err(e) => logger.log(now_utc, &format!("close_all_open_generations error: {e}")),
    }

    let device_id = load_or_create_device_id(&mut storage, now_utc);
    let label = computer_name();
    if let Err(e) = storage.ensure_device(device_id, Platform::Windows, &label, now_utc) {
        logger.log(now_utc, &format!("fatal ensure_device error: {e}"));
        std::process::exit(1);
    }

    let fg_id = storage
        .ensure_stream(device_id, "windows.foreground", StreamKind::Foreground)
        .expect("foreground stream");
    let pr_id = storage
        .ensure_stream(device_id, "windows.presence", StreamKind::Presence)
        .expect("presence stream");
    let sess_id = storage
        .ensure_stream(
            device_id,
            "windows.desktop_session",
            StreamKind::DesktopSession,
        )
        .expect("desktop_session stream");
    let pwr_id = storage
        .ensure_stream(device_id, "windows.power", StreamKind::Power)
        .expect("power stream");
    let br_id = storage
        .ensure_stream(device_id, "windows.browser", StreamKind::Browser)
        .expect("browser stream");
    let lec_id = storage
        .ensure_stream(
            device_id,
            "windows.lecture_playback",
            StreamKind::LecturePlayback,
        )
        .expect("lecture stream");

    let boot = boot_key(now_utc);
    let sess_key = format!("session-{session_id}");
    let mut fg_rec = StreamRecorder::new(
        fg_id,
        "windows.foreground",
        StreamKind::Foreground,
        &boot,
        &sess_key,
    );
    let mut pr_rec = StreamRecorder::new(
        pr_id,
        "windows.presence",
        StreamKind::Presence,
        &boot,
        &sess_key,
    );
    let mut sess_rec = StreamRecorder::new(
        sess_id,
        "windows.desktop_session",
        StreamKind::DesktopSession,
        &boot,
        &sess_key,
    );
    let mut pwr_rec =
        StreamRecorder::new(pwr_id, "windows.power", StreamKind::Power, &boot, &sess_key);
    let mut br_rec = StreamRecorder::new(
        br_id,
        "windows.browser",
        StreamKind::Browser,
        &boot,
        &sess_key,
    );
    let mut lec_rec = StreamRecorder::new(
        lec_id,
        "windows.lecture_playback",
        StreamKind::LecturePlayback,
        &boot,
        &sess_key,
    );

    let mut pause_state = load_paused_setting(&mut storage, now_utc);
    let mut wp_cfg = load_wallpaper_config(&storage);
    let mut wp_gate = RefreshGate::new(MIN_REFRESH_MS);
    let mut sync_cfg = load_sync_config(&storage);
    let pki_dir = dir.join("pki");
    let mut mtls_srv: Option<MtlsServerHandle> = None;
    let mut enroll_srv: Option<MtlsServerHandle> = None;
    let mut srv_fp: Option<String> = None;
    let mut bus = EventBus::new(Uuid::new_v4());
    let mut wp_controller = SnapshotController::new(wp_cfg.allow_aliases, wp_cfg.show_score);
    wp_controller.connect(bus.engine_epoch());
    wp_controller.set_privacy(wp_cfg.privacy_hidden);
    let mut active_rules = load_active_rules(&storage).1;
    let mut rate_limiter = ActorRateLimiter::new();
    let mut gap_recoveries: u64 = 0;

    if let Err(e) = ensure_owner_token(&mut storage, &dir, now_utc) {
        logger.log(now_utc, &format!("fatal owner ipc token init error: {e}"));
        std::process::exit(1);
    }

    init_monotonic_epoch(clock.epoch());

    let (init_sess_state, mut session_unlocked) =
        session_state_from_initial(query_initial_session_state());
    wp_controller.set_locked(!session_unlocked);
    let _ = sess_rec.open(&mut storage, &clock, Some(init_sess_state));
    let _ = pwr_rec.open(
        &mut storage,
        &clock,
        Some(power_state(query_power_supply())),
    );

    let mut resolver = ProcessResolver::new();
    let mut suspended = false;
    if session_unlocked && !pause_state.paused {
        let fg_init = foreground_state_from_app(
            resolver.resolve_hwnd(current_foreground_hwnd()),
            &active_rules,
        );
        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
        let pr_init = presence_state(query_presence_active(IDLE_THRESHOLD_MS));
        let _ = pr_rec.open(&mut storage, &clock, Some(pr_init));
    }

    let inbox = PrioritizedInbox::<AgentMsg>::new(256, 1024);

    let ipc_inbox = inbox.clone();
    let pipe_server =
        match PipeServerHandle::start_with_auth(&sid, session_id, move |req, auth_token| {
            let (reply_tx, reply_rx) = sync_channel(1);
            let msg = AgentMsg::Ipc {
                req: Box::new(req.clone()),
                auth_token: auth_token.map(str::to_string),
                reply: reply_tx,
            };
            let sent = if is_priority_ipc_request(req) {
                ipc_inbox.try_send_priority(msg)
            } else {
                ipc_inbox.try_send_normal(msg, false)
            };
            if !sent {
                return Response::Error {
                    code: "BUSY".to_string(),
                    message: "agent queue busy".to_string(),
                };
            }
            match reply_rx.recv_timeout(Duration::from_secs(10)) {
                Ok(resp) => resp,
                Err(_) => Response::Error {
                    code: "TIMEOUT".to_string(),
                    message: "core response timeout".to_string(),
                },
            }
        }) {
            Ok(srv) => srv,
            Err(e) => {
                logger.log(clock.now_utc_ms(), &format!("fatal pipe bind error: {e}"));
                std::process::exit(1);
            }
        };

    if sync_cfg.enabled
        && let Some(ref bind_addr) = sync_cfg.bind_addr
    {
        match start_mtls_server_for_bind(bind_addr, &pki_dir, &storage, inbox.clone()) {
            Ok((srv, fp)) => {
                mtls_srv = Some(srv);
                srv_fp = Some(fp);
            }
            Err(e) => {
                logger.log(clock.now_utc_ms(), &format!("sync autostart refused: {e}"));
            }
        }
    }

    let win_inbox = inbox.clone();
    let msg_thread = std::thread::Builder::new()
        .name("lifeos-win32-loop".to_string())
        .spawn(move || {
            let sink = Arc::new(move |ev: NativeEvent| {
                if ev.is_priority() {
                    win_inbox.try_send_priority(AgentMsg::Native(ev))
                } else {
                    win_inbox.try_send_normal(AgentMsg::Native(ev), true)
                }
            });
            if let Err(e) = run_message_loop(sink) {
                let _ = e;
            }
        })
        .expect("spawn win32 loop");

    logger.log(
        clock.now_utc_ms(),
        &format!(
            "started v3 pid={} sqlite={} paused={} sync_enabled={}",
            std::process::id(),
            Storage::sqlite_version(),
            pause_state.paused,
            mtls_srv.is_some()
        ),
    );

    let mut jump_detector = ClockJumpDetector::new(&clock);
    let mut last_checkpoint = Instant::now();
    let mut last_wp_refresh = Instant::now()
        .checked_sub(WALLPAPER_CHECK_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut wp_force_refresh = false;
    let mut off_plan_since_sec: Option<(String, i64)> = None;
    let mut end_session_done: Option<Arc<(Mutex<bool>, Condvar)>> = None;

    loop {
        match inbox.recv_timeout(Duration::from_secs(1)) {
            RecvOutcome::GapRecovery => {
                gap_recoveries += 1;
                let now_utc = clock.now_utc_ms();
                logger.log(
                    now_utc,
                    "queue overflow: invalidating unverified evidence, closing with gap, re-querying OS state",
                );
                fg_rec.invalidate_and_close_gap(&mut storage);
                pr_rec.invalidate_and_close_gap(&mut storage);
                let (init_s, unlocked) = session_state_from_initial(query_initial_session_state());
                session_unlocked = unlocked;
                wp_controller.set_locked(!session_unlocked);
                if !suspended {
                    if sess_rec.is_open() {
                        sess_rec.set_state(&mut storage, &clock, init_s);
                    } else {
                        let _ = sess_rec.open(&mut storage, &clock, Some(init_s));
                    }
                    let pwr_s = power_state(query_power_supply());
                    if pwr_rec.is_open() {
                        pwr_rec.set_state(&mut storage, &clock, pwr_s);
                    } else {
                        let _ = pwr_rec.open(&mut storage, &clock, Some(pwr_s));
                    }
                    if session_unlocked && !pause_state.paused {
                        let fg_init = foreground_state_from_app(
                            resolver.resolve_hwnd(current_foreground_hwnd()),
                            &active_rules,
                        );
                        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                        let _ = pr_rec.open(
                            &mut storage,
                            &clock,
                            Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                        );
                    }
                }
            }
            RecvOutcome::Msg(AgentMsg::Native(ev)) => match ev {
                NativeEvent::ForegroundHwnd { hwnd, mono_ms } => {
                    if session_unlocked && !pause_state.paused && !suspended {
                        let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                        let st =
                            foreground_state_from_app(resolver.resolve_hwnd(hwnd), &active_rules);
                        let changed = fg_rec
                            .current_state()
                            .map(|prev| prev.subject_key != st.subject_key)
                            .unwrap_or(true);
                        let subj = st.subject_key.clone();
                        fg_rec.set_state_at(&mut storage, occ_m, occ_u, st);
                        if changed {
                            bus.publish_event(BusEvent::ActivityChanged {
                                app: subj,
                                category: "observed".to_string(),
                                utc_ms: occ_u,
                            });
                        }
                    }
                }
                NativeEvent::Presence { active, mono_ms } => {
                    if session_unlocked && !pause_state.paused && !suspended {
                        let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                        pr_rec.set_state_at(&mut storage, occ_m, occ_u, presence_state(active));
                    }
                }
                NativeEvent::SessionLocked { mono_ms } => {
                    session_unlocked = false;
                    wp_controller.set_locked(true);
                    let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                    fg_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Lock);
                    pr_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Lock);
                    br_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Lock);
                    lec_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Lock);
                    sess_rec.set_state_at(
                        &mut storage,
                        occ_m,
                        occ_u,
                        StreamState::observed("locked", None),
                    );
                    bus.publish_event(BusEvent::PrivacyChanged {
                        hidden: true,
                        utc_ms: occ_u,
                    });
                    wp_force_refresh = true;
                    logger.log(occ_u, "boundary: session locked");
                }
                NativeEvent::SessionDisconnected { mono_ms }
                | NativeEvent::SessionLogoff { mono_ms } => {
                    session_unlocked = false;
                    wp_controller.set_locked(true);
                    let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                    fg_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Disconnect);
                    pr_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Disconnect);
                    br_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Disconnect);
                    lec_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Disconnect);
                    sess_rec.set_state_at(
                        &mut storage,
                        occ_m,
                        occ_u,
                        StreamState::observed("disconnected", None),
                    );
                    logger.log(occ_u, "boundary: session disconnected/logoff");
                }
                NativeEvent::SessionUnlocked { mono_ms }
                | NativeEvent::SessionConnected { mono_ms } => {
                    session_unlocked = true;
                    wp_controller.set_locked(false);
                    let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                    if !suspended {
                        if sess_rec.is_open() {
                            sess_rec.set_state_at(
                                &mut storage,
                                occ_m,
                                occ_u,
                                StreamState::observed("unlocked", None),
                            );
                        } else {
                            let _ = sess_rec.open_at(
                                &mut storage,
                                occ_m,
                                occ_u,
                                Some(StreamState::observed("unlocked", None)),
                            );
                        }
                        if !pause_state.paused {
                            let fg_init = foreground_state_from_app(
                                resolver.resolve_hwnd(current_foreground_hwnd()),
                                &active_rules,
                            );
                            let _ = fg_rec.open_at(&mut storage, occ_m, occ_u, Some(fg_init));
                            let _ = pr_rec.open_at(
                                &mut storage,
                                occ_m,
                                occ_u,
                                Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                            );
                        }
                    }
                    bus.publish_event(BusEvent::PrivacyChanged {
                        hidden: wp_cfg.privacy_hidden,
                        utc_ms: occ_u,
                    });
                    wp_force_refresh = true;
                    logger.log(occ_u, "boundary: session unlocked/connected");
                }
                NativeEvent::PowerSuspend { mono_ms } => {
                    suspended = true;
                    wp_controller.set_locked(true);
                    let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                    fg_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Suspend);
                    pr_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Suspend);
                    br_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Suspend);
                    lec_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Suspend);
                    sess_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Suspend);
                    pwr_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Suspend);
                    logger.log(occ_u, "boundary: power suspend");
                }
                NativeEvent::PowerResume { mono_ms } => {
                    suspended = false;
                    let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                    let (init_s, unlocked) =
                        session_state_from_initial(query_initial_session_state());
                    session_unlocked = unlocked;
                    wp_controller.set_locked(!session_unlocked);
                    let _ = sess_rec.open_at(&mut storage, occ_m, occ_u, Some(init_s));
                    let _ = pwr_rec.open_at(
                        &mut storage,
                        occ_m,
                        occ_u,
                        Some(power_state(query_power_supply())),
                    );
                    if session_unlocked && !pause_state.paused {
                        let fg_init = foreground_state_from_app(
                            resolver.resolve_hwnd(current_foreground_hwnd()),
                            &active_rules,
                        );
                        let _ = fg_rec.open_at(&mut storage, occ_m, occ_u, Some(fg_init));
                        let _ = pr_rec.open_at(
                            &mut storage,
                            occ_m,
                            occ_u,
                            Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                        );
                    }
                    logger.log(occ_u, "boundary: power resume");
                }
                NativeEvent::PowerSupplyChanged { supply, mono_ms } => {
                    if !suspended {
                        let (occ_m, occ_u) = boundary_times(mono_ms, &clock);
                        pwr_rec.set_state_at(&mut storage, occ_m, occ_u, power_state(supply));
                    }
                }
                NativeEvent::TrayPause15m => {
                    let now = clock.now_utc_ms();
                    pause_state = PausedSetting {
                        paused: true,
                        until_utc_ms: Some(now + 15 * 60_000),
                    };
                    save_paused_setting(&mut storage, &pause_state, now);
                    fg_rec.close(&mut storage, &clock, CloseReason::Pause);
                    pr_rec.close(&mut storage, &clock, CloseReason::Pause);
                    br_rec.close(&mut storage, &clock, CloseReason::Pause);
                    lec_rec.close(&mut storage, &clock, CloseReason::Pause);
                    bus.publish_event(BusEvent::CapturePaused { paused: true });
                    wp_force_refresh = true;
                    logger.log(now, "tray: paused 15m");
                }
                NativeEvent::TrayResume => {
                    let now = clock.now_utc_ms();
                    pause_state = PausedSetting::default();
                    save_paused_setting(&mut storage, &pause_state, now);
                    if session_unlocked && !suspended {
                        let fg_init = foreground_state_from_app(
                            resolver.resolve_hwnd(current_foreground_hwnd()),
                            &active_rules,
                        );
                        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                        let _ = pr_rec.open(
                            &mut storage,
                            &clock,
                            Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                        );
                    }
                    bus.publish_event(BusEvent::CapturePaused { paused: false });
                    wp_force_refresh = true;
                    logger.log(now, "tray: resumed");
                }
                NativeEvent::TrayStartFocus25m => {
                    let now = clock.now_utc_ms();
                    let now_sec = now / 1000;
                    let sid = format!("tray-focus-{now}");
                    let ev = serde_json::json!({
                        "id": format!("ev-tray-focus-start-{now}"),
                        "type": "focus.start",
                        "source": "user",
                        "time": now_sec,
                        "origin": "live",
                        "data": {
                            "session": sid,
                            "duration": 25 * 60,
                        },
                    });
                    let _ = automation::ingest_on(storage.connection_mut(), "user", &ev, now_sec);
                    bus.publish_event(BusEvent::FocusChanged {
                        session_id: Some(sid),
                        state: "active".to_string(),
                        utc_ms: now,
                    });
                    wp_force_refresh = true;
                    logger.log(now, "tray: focus session started (25m)");
                }
                NativeEvent::TrayEndFocus => {
                    let now = clock.now_utc_ms();
                    let now_sec = now / 1000;
                    let active_sid = automation::state_on(storage.connection())
                        .ok()
                        .and_then(|s| s.focus_session)
                        .unwrap_or_else(|| "tray-focus".to_string());
                    let ev = serde_json::json!({
                        "id": format!("ev-tray-focus-stop-{now}"),
                        "type": "focus.stop",
                        "source": "user",
                        "time": now_sec,
                        "origin": "live",
                        "data": {
                            "session": active_sid,
                        },
                    });
                    let _ = automation::ingest_on(storage.connection_mut(), "user", &ev, now_sec);
                    bus.publish_event(BusEvent::FocusChanged {
                        session_id: None,
                        state: "idle".to_string(),
                        utc_ms: now,
                    });
                    wp_force_refresh = true;
                    logger.log(now, "tray: focus session ended");
                }
                NativeEvent::TrayTogglePrivacy => {
                    let now = clock.now_utc_ms();
                    wp_cfg.privacy_hidden = !wp_cfg.privacy_hidden;
                    wp_controller.set_privacy(wp_cfg.privacy_hidden);
                    save_wallpaper_config(&mut storage, &wp_cfg, now);
                    bus.publish_event(BusEvent::PrivacyChanged {
                        hidden: wp_cfg.privacy_hidden || !session_unlocked,
                        utc_ms: now,
                    });
                    logger.log(
                        now,
                        &format!("tray: wallpaper privacy={}", wp_cfg.privacy_hidden),
                    );
                    let now_mono = clock.mono_ms();
                    let br_h = source_freshness_label(&br_rec, now_mono, BROWSER_FRESHNESS_TTL_MS);
                    let lec_h =
                        source_freshness_label(&lec_rec, now_mono, LECTURE_FRESHNESS_TTL_MS);
                    if wp_cfg.enabled
                        && let Ok(snap) = build_daily_snapshot(
                            &storage,
                            &mut bus,
                            None,
                            now,
                            SnapshotRuntime {
                                paused: pause_state.paused,
                                wallpaper_privacy: wp_cfg.privacy_hidden,
                                browser_health: br_h,
                                lecture_health: lec_h,
                            },
                        )
                    {
                        #[cfg(windows)]
                        if let Err(e) = refresh_native_wallpapers(
                            &mut storage,
                            &wp_cfg,
                            &snap,
                            &mut wp_controller,
                            &mut wp_gate,
                            now_mono,
                            &dir,
                            true,
                        ) {
                            logger.log(now, &format!("tray wallpaper refresh error: {e}"));
                        }
                        #[cfg(not(windows))]
                        let _ = snap;
                    }
                }
                NativeEvent::TrayQuit => {
                    logger.log(clock.now_utc_ms(), "tray: quit requested");
                    break;
                }
                NativeEvent::EndSession { done } => {
                    end_session_done = Some(done);
                    logger.log(clock.now_utc_ms(), "boundary: WM_ENDSESSION shutdown");
                    break;
                }
            },
            RecvOutcome::Msg(AgentMsg::Ipc {
                req,
                auth_token,
                reply,
            }) => {
                let now_auth = clock.now_utc_ms();
                let actor_opt: Option<IpcActorInfo> = auth_token
                    .as_deref()
                    .and_then(|t| storage.verify_ipc_token(t, now_auth).ok().flatten());
                let Some(actor) = actor_opt else {
                    let _ = reply.send(Response::Error {
                        code: "UNAUTHORIZED".to_string(),
                        message: "missing, invalid, or revoked IPC actor token".to_string(),
                    });
                    continue;
                };
                if !is_request_allowed_for_role(actor.role, &req) {
                    let _ = reply.send(Response::Error {
                        code: "FORBIDDEN_SCOPE".to_string(),
                        message: format!(
                            "actor role '{}' is not authorized for this request",
                            actor.role.as_str()
                        ),
                    });
                    continue;
                }
                if !rate_limiter.allow(&actor.actor_id, actor.role, &req) {
                    let _ = reply.send(Response::Error {
                        code: "RATE_LIMITED".to_string(),
                        message: "actor rate limit exceeded".to_string(),
                    });
                    continue;
                }

                match *req {
                    Request::Health { integrity_check } => {
                        let resp = match storage.health(integrity_check) {
                            Ok(h) => Response::Health(h),
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::Status => {
                        let now_u = clock.now_utc_ms();
                        let now_m = clock.mono_ms();
                        let ext_sources = storage
                            .list_external_sources(now_u, BROWSER_FRESHNESS_TTL_MS)
                            .unwrap_or_default();
                        let status = build_status(
                            &pause_state,
                            &[&fg_rec, &pr_rec, &sess_rec, &pwr_rec, &br_rec, &lec_rec],
                            now_m,
                            inbox.telemetry_drops(),
                            gap_recoveries,
                            ext_sources,
                        );
                        let _ = reply.send(Response::Status(status));
                    }
                    Request::Pause { minutes } => {
                        let now = clock.now_utc_ms();
                        let until = minutes.map(|m| now + (m as i64) * 60_000);
                        pause_state = PausedSetting {
                            paused: true,
                            until_utc_ms: until,
                        };
                        save_paused_setting(&mut storage, &pause_state, now);
                        fg_rec.close(&mut storage, &clock, CloseReason::Pause);
                        pr_rec.close(&mut storage, &clock, CloseReason::Pause);
                        br_rec.close(&mut storage, &clock, CloseReason::Pause);
                        lec_rec.close(&mut storage, &clock, CloseReason::Pause);
                        bus.publish_event(BusEvent::CapturePaused { paused: true });
                        wp_force_refresh = true;
                        logger.log(now, "ipc: capture paused");
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: "paused".to_string(),
                        });
                    }
                    Request::Resume => {
                        let now = clock.now_utc_ms();
                        pause_state = PausedSetting::default();
                        save_paused_setting(&mut storage, &pause_state, now);
                        if session_unlocked && !suspended {
                            let fg_init = foreground_state_from_app(
                                resolver.resolve_hwnd(current_foreground_hwnd()),
                                &active_rules,
                            );
                            let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                            let _ = pr_rec.open(
                                &mut storage,
                                &clock,
                                Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                            );
                        }
                        bus.publish_event(BusEvent::CapturePaused { paused: false });
                        wp_force_refresh = true;
                        logger.log(now, "ipc: capture resumed");
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: "resumed".to_string(),
                        });
                    }
                    Request::Stop => {
                        logger.log(clock.now_utc_ms(), "ipc: stop requested");
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: "stopping".to_string(),
                        });
                        break;
                    }
                    Request::Timeline {
                        from_utc_ms,
                        to_utc_ms,
                        kind,
                        limit,
                        after_interval_id,
                    } => {
                        let resp = match storage.timeline(
                            from_utc_ms,
                            to_utc_ms,
                            kind,
                            limit,
                            after_interval_id,
                        ) {
                            Ok(page) => Response::Timeline(page),
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::Backup { path } => {
                        let resp = match storage.backup_to(Path::new(&path)) {
                            Ok(integrity_ok) => Response::BackupResult { path, integrity_ok },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::Export {
                        from_utc_ms,
                        to_utc_ms,
                        path,
                    } => {
                        let resp =
                            match storage.export_jsonl(from_utc_ms, to_utc_ms, Path::new(&path)) {
                                Ok((intervals_exported, markers_exported)) => {
                                    Response::ExportResult {
                                        path,
                                        intervals_exported,
                                        markers_exported,
                                    }
                                }
                                Err(e) => Response::Error {
                                    code: e.code().to_string(),
                                    message: e.to_string(),
                                },
                            };
                        let _ = reply.send(resp);
                    }
                    Request::IngestBrowser {
                        browser_family,
                        profile_id,
                        window_focused,
                        coverage,
                        domain,
                        route_key,
                        rule_version,
                        media_playing,
                        progress_observed,
                        page_visible,
                        reason,
                        timestamp_utc_ms,
                    } => {
                        if !session_unlocked || pause_state.paused || suspended {
                            let _ = reply.send(Response::Ack {
                                ok: true,
                                message: "ignored_while_paused_or_locked".to_string(),
                            });
                        } else {
                            let now_utc = clock.now_utc_ms();
                            let now_mono = clock.mono_ms();
                            let age_ms = now_utc.saturating_sub(timestamp_utc_ms);
                            let os_fg = fg_rec
                                .current_state()
                                .and_then(|s| s.subject_key.as_deref())
                                .map(|s| context::normalize_app_subject(s).into_owned());
                            let match_status = if age_ms > BROWSER_FRESHNESS_TTL_MS {
                                "stale"
                            } else if !window_focused {
                                "unfocused"
                            } else if os_fg.as_deref() == Some(browser_family.as_str()) {
                                "matched"
                            } else {
                                "unmatched"
                            };
                            let st = if matches!(
                                coverage,
                                Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable
                            ) {
                                StreamState::gap(
                                    coverage,
                                    reason.unwrap_or_else(|| "privacy".to_string()),
                                )
                            } else if match_status != "matched" {
                                StreamState::gap(
                                    Coverage::Unknown,
                                    format!("browser_{match_status}"),
                                )
                            } else {
                                let mut payload: PayloadMap = BTreeMap::new();
                                payload.insert(
                                    "browser_app".to_string(),
                                    serde_json::json!(browser_family),
                                );
                                payload.insert(
                                    "profile_id".to_string(),
                                    serde_json::json!(profile_id),
                                );
                                payload.insert(
                                    "actor_id".to_string(),
                                    serde_json::json!(actor.actor_id),
                                );
                                payload.insert(
                                    "window_focused".to_string(),
                                    serde_json::json!(window_focused),
                                );
                                payload.insert(
                                    "match_status".to_string(),
                                    serde_json::json!(match_status),
                                );
                                if let Some(d) = domain {
                                    payload.insert("domain".to_string(), serde_json::json!(d));
                                }
                                if let Some(rk) = route_key {
                                    payload.insert("route_key".to_string(), serde_json::json!(rk));
                                }
                                payload.insert(
                                    "rule_version".to_string(),
                                    serde_json::json!(rule_version),
                                );
                                if media_playing {
                                    payload.insert(
                                        "media_playing".to_string(),
                                        serde_json::json!(true),
                                    );
                                }
                                if progress_observed {
                                    payload.insert(
                                        "progress_observed".to_string(),
                                        serde_json::json!(true),
                                    );
                                }
                                if page_visible {
                                    payload.insert(
                                        "page_visible".to_string(),
                                        serde_json::json!(true),
                                    );
                                }
                                StreamState {
                                    coverage,
                                    state_key: Some("focused_tab".to_string()),
                                    subject_key: None,
                                    payload_version: 2,
                                    payload,
                                    reason,
                                }
                            };
                            let eff_mono =
                                now_mono.saturating_sub(age_ms.clamp(0, BROWSER_FRESHNESS_TTL_MS));
                            if !br_rec.is_open() {
                                let _ = br_rec.open_at(&mut storage, eff_mono, now_utc, Some(st));
                            } else {
                                br_rec.set_state_at(&mut storage, eff_mono, now_utc, st);
                                br_rec.touch_observed(now_mono, now_utc);
                            }
                            let _ = reply.send(Response::Ack {
                                ok: true,
                                message: format!("browser_recorded:{match_status}"),
                            });
                        }
                    }
                    Request::IngestLecture {
                        surface_app,
                        subject_key,
                        state,
                        course,
                        visible,
                        progress_observed,
                        position_ms,
                        length_ms,
                        timestamp_utc_ms,
                    } => {
                        if !session_unlocked || pause_state.paused || suspended {
                            let _ = reply.send(Response::Ack {
                                ok: true,
                                message: "ignored_while_paused_or_locked".to_string(),
                            });
                        } else {
                            let now_utc = clock.now_utc_ms();
                            let now_mono = clock.mono_ms();
                            let is_auth_st = matches!(
                                actor.role,
                                IpcRole::StudentTrackerWriter | IpcRole::Owner
                            );
                            let mut payload: PayloadMap = BTreeMap::new();
                            payload
                                .insert("surface_app".to_string(), serde_json::json!(surface_app));
                            payload
                                .insert("actor_id".to_string(), serde_json::json!(actor.actor_id));
                            payload.insert(
                                "authenticated_integration".to_string(),
                                serde_json::json!(is_auth_st),
                            );
                            if let Some(c) = course {
                                payload.insert("course".to_string(), serde_json::json!(c));
                            }
                            payload.insert("visible".to_string(), serde_json::json!(visible));
                            payload.insert(
                                "progress_observed".to_string(),
                                serde_json::json!(progress_observed),
                            );
                            if let Some(pos) = position_ms {
                                payload.insert("position_ms".to_string(), serde_json::json!(pos));
                            }
                            if let Some(len) = length_ms {
                                payload.insert("length_ms".to_string(), serde_json::json!(len));
                            }
                            payload.insert(
                                "source_timestamp_utc_ms".to_string(),
                                serde_json::json!(timestamp_utc_ms),
                            );
                            let st = StreamState {
                                coverage: Coverage::Observed,
                                state_key: Some(state),
                                subject_key: Some(subject_key),
                                payload_version: 2,
                                payload,
                                reason: None,
                            };
                            let age_ms = now_utc
                                .saturating_sub(timestamp_utc_ms)
                                .clamp(0, LECTURE_FRESHNESS_TTL_MS);
                            let eff_mono = now_mono.saturating_sub(age_ms);
                            if !lec_rec.is_open() {
                                let _ = lec_rec.open_at(&mut storage, eff_mono, now_utc, Some(st));
                            } else {
                                lec_rec.set_state_at(&mut storage, eff_mono, now_utc, st);
                                lec_rec.touch_observed(now_mono, now_utc);
                            }
                            let _ = reply.send(Response::Ack {
                                ok: true,
                                message: "lecture_recorded".to_string(),
                            });
                        }
                    }
                    Request::PlanSet {
                        local_date: _,
                        expected_revision,
                        plan,
                    } => {
                        let now = clock.now_utc_ms();
                        let resp = match PlanInput::from_spec(&plan)
                            .and_then(|pi| analytics::validate_plan(&pi))
                        {
                            Err(e) => Response::Error {
                                code: "INVALID_PLAN".to_string(),
                                message: e.to_string(),
                            },
                            Ok(()) => match storage.upsert_plan(expected_revision, &plan, now) {
                                Ok(saved) => {
                                    bus.publish_event(BusEvent::PlanUpdated {
                                        local_date: saved.local_date.clone(),
                                        revision: saved.revision,
                                    });
                                    wp_force_refresh = true;
                                    Response::Plan { plan: Some(saved) }
                                }
                                Err(e) => Response::Error {
                                    code: e.code().to_string(),
                                    message: e.to_string(),
                                },
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::PlanGet { local_date } => {
                        let resp = match storage.get_plan(&local_date) {
                            Ok(p) => Response::Plan { plan: p },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::PlanFinalize {
                        local_date,
                        expected_revision,
                    } => {
                        let now = clock.now_utc_ms();
                        let resp = match storage.finalize_plan(&local_date, expected_revision, now)
                        {
                            Ok(p) => {
                                bus.publish_event(BusEvent::PlanUpdated {
                                    local_date: p.local_date.clone(),
                                    revision: p.revision,
                                });
                                wp_force_refresh = true;
                                Response::Plan { plan: Some(p) }
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::Snapshot {
                        local_date,
                        include_score: _,
                    } => {
                        let now = clock.now_utc_ms();
                        let now_m = clock.mono_ms();
                        let resp = match build_daily_snapshot(
                            &storage,
                            &mut bus,
                            local_date.as_deref(),
                            now,
                            SnapshotRuntime {
                                paused: pause_state.paused,
                                wallpaper_privacy: wp_cfg.privacy_hidden,
                                browser_health: source_freshness_label(
                                    &br_rec,
                                    now_m,
                                    BROWSER_FRESHNESS_TTL_MS,
                                ),
                                lecture_health: source_freshness_label(
                                    &lec_rec,
                                    now_m,
                                    LECTURE_FRESHNESS_TTL_MS,
                                ),
                            },
                        ) {
                            Ok(snap) => Response::Snapshot(snap),
                            Err(e) => Response::Error {
                                code: "SNAPSHOT_ERROR".to_string(),
                                message: e,
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::RulesGet => {
                        let (rev, cfg) = load_active_rules(&storage);
                        let json = serde_json::to_string_pretty(&cfg).unwrap_or_default();
                        let _ = reply.send(Response::Rules {
                            revision: rev,
                            rules_json: json,
                        });
                    }
                    Request::RulesSet {
                        expected_revision,
                        rules_json,
                    } => {
                        let now = clock.now_utc_ms();
                        let resp = match serde_json::from_str::<RuleConfig>(&rules_json) {
                            Err(e) => Response::Error {
                                code: "INVALID_RULES".to_string(),
                                message: e.to_string(),
                            },
                            Ok(parsed_cfg) => {
                                match storage.save_rules(expected_revision, &rules_json, now) {
                                    Ok(rev) => {
                                        active_rules = parsed_cfg;
                                        active_rules.version = rev;
                                        bus.publish_event(BusEvent::RulesUpdated { revision: rev });
                                        wp_force_refresh = true;
                                        Response::Rules {
                                            revision: rev,
                                            rules_json,
                                        }
                                    }
                                    Err(e) => Response::Error {
                                        code: e.code().to_string(),
                                        message: e.to_string(),
                                    },
                                }
                            }
                        };
                        let _ = reply.send(resp);
                    }
                    Request::OverrideAdd {
                        start_utc_ms,
                        end_utc_ms,
                        device_only,
                        category,
                        project,
                        note,
                    } => {
                        let rec = OverrideRecord {
                            override_id: Uuid::new_v4(),
                            device_id: device_only.then_some(device_id),
                            start_utc_ms,
                            end_utc_ms,
                            category_key: category,
                            project_key: project,
                            created_utc_ms: clock.now_utc_ms(),
                            note,
                        };
                        let resp = match storage.add_override(&rec) {
                            Ok(()) => {
                                wp_force_refresh = true;
                                Response::Ack {
                                    ok: true,
                                    message: format!("override {} added", rec.override_id),
                                }
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::ManualAdd {
                        start_utc_ms,
                        end_utc_ms,
                        category,
                        project,
                        alignment,
                        confirmed,
                        note,
                    } => {
                        let rec = ManualRecord {
                            record_id: Uuid::new_v4(),
                            start_utc_ms,
                            end_utc_ms,
                            category_key: category,
                            project_key: project,
                            alignment,
                            confirmed,
                            created_utc_ms: clock.now_utc_ms(),
                            note,
                        };
                        let resp = match storage.add_manual_record(&rec) {
                            Ok(()) => {
                                wp_force_refresh = true;
                                Response::Ack {
                                    ok: true,
                                    message: format!("manual record {} added", rec.record_id),
                                }
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::WallpaperStatus => {
                        let owned_monitors = storage.list_wallpaper_ownership().unwrap_or_default();
                        let _ = reply.send(Response::WallpaperStatus(WallpaperStatusInfo {
                            enabled: wp_cfg.enabled,
                            privacy_hidden: wp_cfg.privacy_hidden,
                            theme: wp_cfg.theme,
                            allow_aliases: wp_cfg.allow_aliases,
                            show_score: wp_cfg.show_score,
                            owned_monitors,
                        }));
                    }
                    Request::WallpaperPreview {
                        path,
                        theme,
                        allow_aliases,
                        show_score,
                        local_date,
                    } => {
                        let now = clock.now_utc_ms();
                        let now_m = clock.mono_ms();
                        let resp = match build_daily_snapshot(
                            &storage,
                            &mut bus,
                            local_date.as_deref(),
                            now,
                            SnapshotRuntime {
                                paused: pause_state.paused,
                                wallpaper_privacy: wp_cfg.privacy_hidden,
                                browser_health: source_freshness_label(
                                    &br_rec,
                                    now_m,
                                    BROWSER_FRESHNESS_TTL_MS,
                                ),
                                lecture_health: source_freshness_label(
                                    &lec_rec,
                                    now_m,
                                    LECTURE_FRESHNESS_TTL_MS,
                                ),
                            },
                        ) {
                            Err(e) => Response::Error {
                                code: "SNAPSHOT_ERROR".to_string(),
                                message: e,
                            },
                            Ok(snap) => match project(&snap, allow_aliases, show_score) {
                                Err(e) => Response::Error {
                                    code: "PROJECTION_REJECTED".to_string(),
                                    message: e.to_string(),
                                },
                                Ok(view) => {
                                    let mon = primary_monitor_geometry();
                                    match render(&view, &mon, theme) {
                                        Err(e) => Response::Error {
                                            code: "RENDER_ERROR".to_string(),
                                            message: e.to_string(),
                                        },
                                        Ok(img) => match atomic_png(&img, Path::new(&path)) {
                                            Err(e) => Response::Error {
                                                code: "IO_ERROR".to_string(),
                                                message: e.to_string(),
                                            },
                                            Ok(()) => Response::WallpaperPreviewResult {
                                                path,
                                                width: img.width,
                                                height: img.height,
                                            },
                                        },
                                    }
                                }
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::WallpaperEnable {
                        theme,
                        allow_aliases,
                        show_score,
                        monitor_id,
                    } => {
                        let now = clock.now_utc_ms();
                        let now_m = clock.mono_ms();
                        let prev_cfg = wp_cfg.clone();
                        wp_cfg.enabled = true;
                        wp_cfg.theme = theme;
                        wp_cfg.allow_aliases = allow_aliases;
                        wp_cfg.show_score = show_score;
                        wp_cfg.monitor_id = monitor_id;
                        wp_controller =
                            SnapshotController::new(wp_cfg.allow_aliases, wp_cfg.show_score);
                        wp_controller.connect(bus.engine_epoch());
                        wp_controller.set_privacy(wp_cfg.privacy_hidden);
                        wp_controller.set_locked(!session_unlocked);
                        let resp = match build_daily_snapshot(
                            &storage,
                            &mut bus,
                            None,
                            now,
                            SnapshotRuntime {
                                paused: pause_state.paused,
                                wallpaper_privacy: wp_cfg.privacy_hidden,
                                browser_health: source_freshness_label(
                                    &br_rec,
                                    now_m,
                                    BROWSER_FRESHNESS_TTL_MS,
                                ),
                                lecture_health: source_freshness_label(
                                    &lec_rec,
                                    now_m,
                                    LECTURE_FRESHNESS_TTL_MS,
                                ),
                            },
                        ) {
                            Err(e) => {
                                wp_cfg = prev_cfg;
                                logger.log(now, &format!("wallpaper enable snapshot error: {e}"));
                                Response::Error {
                                    code: "WALLPAPER_APPLY_ERROR".to_string(),
                                    message: e,
                                }
                            }
                            Ok(snap) => {
                                #[cfg(windows)]
                                {
                                    if !prev_cfg.enabled || prev_cfg.monitor_id != wp_cfg.monitor_id
                                    {
                                        wp_gate = RefreshGate::new(MIN_REFRESH_MS);
                                        let _ = storage.clear_wallpaper_ownership();
                                    }
                                    match refresh_native_wallpapers(
                                        &mut storage,
                                        &wp_cfg,
                                        &snap,
                                        &mut wp_controller,
                                        &mut wp_gate,
                                        clock.mono_ms(),
                                        &dir,
                                        true,
                                    ) {
                                        Ok(msg) => {
                                            save_wallpaper_config(&mut storage, &wp_cfg, now);
                                            Response::Ack {
                                                ok: true,
                                                message: format!("wallpaper enabled ({msg})"),
                                            }
                                        }
                                        Err(e) => {
                                            wp_cfg = prev_cfg;
                                            if !wp_cfg.enabled {
                                                let _ = storage.clear_wallpaper_ownership();
                                            }
                                            save_wallpaper_config(&mut storage, &wp_cfg, now);
                                            logger
                                                .log(now, &format!("wallpaper enable error: {e}"));
                                            Response::Error {
                                                code: "WALLPAPER_APPLY_ERROR".to_string(),
                                                message: e,
                                            }
                                        }
                                    }
                                }
                                #[cfg(not(windows))]
                                {
                                    let _ = snap;
                                    save_wallpaper_config(&mut storage, &wp_cfg, now);
                                    Response::Ack {
                                        ok: true,
                                        message: "wallpaper enabled".to_string(),
                                    }
                                }
                            }
                        };
                        let _ = reply.send(resp);
                    }
                    Request::WallpaperDisable => {
                        let now = clock.now_utc_ms();
                        wp_cfg.enabled = false;
                        wp_gate = RefreshGate::new(MIN_REFRESH_MS);
                        save_wallpaper_config(&mut storage, &wp_cfg, now);
                        let resp = match disable_native_wallpapers(&mut storage, now) {
                            Ok(msg) => Response::Ack {
                                ok: true,
                                message: msg,
                            },
                            Err(e) => {
                                logger.log(now, &format!("wallpaper restore error: {e}"));
                                Response::Error {
                                    code: "WALLPAPER_RESTORE_ERROR".to_string(),
                                    message: e,
                                }
                            }
                        };
                        let _ = reply.send(resp);
                    }
                    Request::WallpaperPrivacy { hidden } => {
                        let now = clock.now_utc_ms();
                        let now_m = clock.mono_ms();
                        wp_cfg.privacy_hidden = hidden;
                        wp_controller.set_privacy(hidden);
                        save_wallpaper_config(&mut storage, &wp_cfg, now);
                        bus.publish_event(BusEvent::PrivacyChanged {
                            hidden: wp_cfg.privacy_hidden || !session_unlocked,
                            utc_ms: now,
                        });
                        if wp_cfg.enabled
                            && let Ok(snap) = build_daily_snapshot(
                                &storage,
                                &mut bus,
                                None,
                                now,
                                SnapshotRuntime {
                                    paused: pause_state.paused,
                                    wallpaper_privacy: wp_cfg.privacy_hidden,
                                    browser_health: source_freshness_label(
                                        &br_rec,
                                        now_m,
                                        BROWSER_FRESHNESS_TTL_MS,
                                    ),
                                    lecture_health: source_freshness_label(
                                        &lec_rec,
                                        now_m,
                                        LECTURE_FRESHNESS_TTL_MS,
                                    ),
                                },
                            )
                        {
                            #[cfg(windows)]
                            if let Err(e) = refresh_native_wallpapers(
                                &mut storage,
                                &wp_cfg,
                                &snap,
                                &mut wp_controller,
                                &mut wp_gate,
                                clock.mono_ms(),
                                &dir,
                                true,
                            ) {
                                logger.log(now, &format!("wallpaper privacy refresh error: {e}"));
                            }
                            #[cfg(not(windows))]
                            let _ = snap;
                        }
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: format!("wallpaper privacy={hidden}"),
                        });
                    }
                    Request::IpcActorEnroll { role, label } => {
                        let now = clock.now_utc_ms();
                        let resp = match storage.enroll_ipc_actor(role, &label, now) {
                            Ok((actor_info, token)) => Response::IpcActorEnrolled {
                                actor: actor_info,
                                token,
                            },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::IpcActorList => {
                        let resp = match storage.list_ipc_actors() {
                            Ok(actors) => Response::IpcActors { actors },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::IpcActorRevoke { actor_id } => {
                        let now = clock.now_utc_ms();
                        let resp = match storage.revoke_ipc_actor(&actor_id, now) {
                            Ok(revoked) => Response::Ack {
                                ok: revoked,
                                message: if revoked {
                                    format!("revoked actor {actor_id}")
                                } else {
                                    format!("actor {actor_id} not active")
                                },
                            },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::IngestExternalOp(op) => {
                        let now_u = clock.now_utc_ms();
                        let now_m = clock.mono_ms();
                        let resp = match storage.record_external_op(&actor.actor_id, &op, now_u) {
                            Ok(ack) => {
                                if !ack.duplicate
                                    && ack.origin == "live"
                                    && session_unlocked
                                    && !pause_state.paused
                                    && !suspended
                                {
                                    apply_live_external_op(
                                        &mut storage,
                                        &mut bus,
                                        &clock,
                                        &actor,
                                        &op,
                                        &mut br_rec,
                                        &mut lec_rec,
                                        &fg_rec,
                                        now_m,
                                        now_u,
                                    );
                                }
                                Response::ExternalIngestAck(ack)
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::ExternalSourcesList => {
                        let now_u = clock.now_utc_ms();
                        let resp =
                            match storage.list_external_sources(now_u, BROWSER_FRESHNESS_TTL_MS) {
                                Ok(sources) => Response::ExternalSources { sources },
                                Err(e) => Response::Error {
                                    code: e.code().to_string(),
                                    message: e.to_string(),
                                },
                            };
                        let _ = reply.send(resp);
                    }
                    Request::DeleteRange {
                        from_utc_ms,
                        to_utc_ms,
                        kind,
                        reason,
                    } => {
                        let now_u = clock.now_utc_ms();
                        let resp = match storage.delete_range(
                            from_utc_ms,
                            to_utc_ms,
                            kind,
                            &reason,
                            now_u,
                        ) {
                            Ok(res) => {
                                wp_force_refresh = true;
                                Response::DeleteRange(res)
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::RetentionGet => {
                        let resp = match storage.get_retention_days() {
                            Ok(detail_days) => Response::Retention(RetentionPolicy { detail_days }),
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::RetentionSet { detail_days } => {
                        let now_u = clock.now_utc_ms();
                        let resp = match storage.set_retention_days(detail_days, now_u) {
                            Ok(_) => Response::Retention(RetentionPolicy { detail_days }),
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::TaskCreate {
                        title,
                        public_alias,
                        alias_approved,
                        planned_date,
                        due_utc_ms,
                        subject_key,
                        project_key,
                        lecture_ref,
                        media_ref,
                        auto_complete_policy,
                    } => {
                        let now_u = clock.now_utc_ms();
                        let resp = match storage.create_task(
                            &title,
                            public_alias.as_deref(),
                            alias_approved,
                            planned_date.as_deref(),
                            due_utc_ms,
                            subject_key.as_deref(),
                            project_key.as_deref(),
                            lecture_ref.as_deref(),
                            media_ref.as_deref(),
                            auto_complete_policy.as_deref(),
                            now_u,
                        ) {
                            Ok(task) => {
                                bus.publish_event(BusEvent::TaskChanged {
                                    task_id: task.task_id.clone(),
                                    revision: task.revision,
                                    status: task.status,
                                    utc_ms: now_u,
                                });
                                wp_force_refresh = true;
                                Response::Task(task)
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::TaskUpdate {
                        task_id,
                        expected_revision,
                        title,
                        public_alias,
                        alias_approved,
                        status,
                        planned_date,
                        due_utc_ms,
                        subject_key,
                        project_key,
                        lecture_ref,
                        media_ref,
                        auto_complete_policy,
                        provenance,
                        note,
                    } => {
                        let now_u = clock.now_utc_ms();
                        let prov = provenance.as_deref().unwrap_or("owner_edit");
                        let resp = match storage.update_task(
                            &task_id,
                            expected_revision,
                            title.as_deref(),
                            public_alias.as_ref().map(|o| o.as_deref()),
                            alias_approved,
                            status,
                            planned_date.as_ref().map(|o| o.as_deref()),
                            due_utc_ms,
                            subject_key.as_ref().map(|o| o.as_deref()),
                            project_key.as_ref().map(|o| o.as_deref()),
                            lecture_ref.as_ref().map(|o| o.as_deref()),
                            media_ref.as_ref().map(|o| o.as_deref()),
                            auto_complete_policy.as_ref().map(|o| o.as_deref()),
                            prov,
                            note.as_deref(),
                            now_u,
                        ) {
                            Ok(task) => {
                                bus.publish_event(BusEvent::TaskChanged {
                                    task_id: task.task_id.clone(),
                                    revision: task.revision,
                                    status: task.status,
                                    utc_ms: now_u,
                                });
                                wp_force_refresh = true;
                                Response::Task(task)
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::TaskList {
                        planned_date,
                        status,
                        lecture_ref,
                    } => {
                        let resp = match storage.list_tasks(
                            planned_date.as_deref(),
                            status,
                            lecture_ref.as_deref(),
                        ) {
                            Ok(tasks) => Response::Tasks { tasks },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::TaskJournal { task_id } => {
                        let resp = match storage.list_task_journal(&task_id) {
                            Ok(entries) => Response::TaskJournal { entries },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::PlanRevisions { local_date } => {
                        let resp = match storage.list_plan_revisions(&local_date) {
                            Ok(revisions) => Response::PlanRevisions { revisions },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::LectureProgressList { lecture_id } => {
                        let resp = match storage.list_lecture_progress(lecture_id.as_deref()) {
                            Ok(items) => Response::LectureProgress { items },
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::BusSubscribe => {
                        let subscriber_id = bus.subscribe();
                        let _ = reply.send(Response::BusSubscribed {
                            subscriber_id,
                            engine_epoch: bus.engine_epoch(),
                        });
                    }
                    Request::BusUnsubscribe { subscriber_id } => {
                        bus.unsubscribe(subscriber_id);
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: format!("unsubscribed {subscriber_id}"),
                        });
                    }
                    Request::BusPoll { subscriber_id } => {
                        let resp = match bus.poll_subscriber(subscriber_id) {
                            Some(poll) => Response::BusPoll(lifeos_contracts::BusPollResult {
                                engine_epoch: poll.engine_epoch,
                                events: poll.events,
                                resync_required: poll.resync_required,
                                latest_snapshot: poll.latest_snapshot,
                            }),
                            None => Response::Error {
                                code: "UNKNOWN_SUBSCRIBER".to_string(),
                                message: format!("unknown subscriber_id {subscriber_id}"),
                            },
                        };
                        let _ = reply.send(resp);
                    }
                    Request::WallpaperMonitors => {
                        #[cfg(windows)]
                        let resp = match ComDesktopWallpaper::open().and_then(|c| {
                            let (compat, note) = c.check_position_compatibility();
                            c.enumerate_monitors().map(|list| (compat, note, list))
                        }) {
                            Ok((compat, note, list)) => Response::WallpaperMonitors {
                                monitors: list
                                    .into_iter()
                                    .map(|(id, m)| lifeos_contracts::MonitorInfo {
                                        monitor_id: id,
                                        width: m.width,
                                        height: m.height,
                                        work: m.work,
                                        compatible: compat,
                                        compatibility_note: note.clone(),
                                    })
                                    .collect(),
                            },
                            Err(e) => Response::Error {
                                code: "WALLPAPER_ERROR".to_string(),
                                message: e,
                            },
                        };
                        #[cfg(not(windows))]
                        let resp = Response::WallpaperMonitors { monitors: vec![] };
                        let _ = reply.send(resp);
                    }
                    v2_req => {
                        let is_focus_change = matches!(
                            v2_req,
                            Request::FocusStart { .. } | Request::FocusStop { .. }
                        );
                        let now_m = clock.mono_ms();
                        let br_h = source_freshness_label(&br_rec, now_m, BROWSER_FRESHNESS_TTL_MS);
                        let lec_h =
                            source_freshness_label(&lec_rec, now_m, LECTURE_FRESHNESS_TTL_MS);
                        let resp = handle_v2_ipc_request(
                            v2_req,
                            V2Runtime {
                                storage: &mut storage,
                                bus: &mut bus,
                                clock: &clock,
                                pki_dir: &pki_dir,
                                sync_cfg: &mut sync_cfg,
                                mtls_srv: &mut mtls_srv,
                                enroll_srv: &mut enroll_srv,
                                srv_fp: &mut srv_fp,
                                inbox: &inbox,
                                pause_state: &pause_state,
                                wallpaper_privacy: wp_cfg.privacy_hidden,
                                browser_health: &br_h,
                                lecture_health: &lec_h,
                            },
                        );
                        if is_focus_change && let Response::AutomationStatus(ref st) = resp {
                            bus.publish_event(BusEvent::FocusChanged {
                                session_id: st.focus_session.clone(),
                                state: if st.focus_session.is_some() {
                                    "active".to_string()
                                } else {
                                    "idle".to_string()
                                },
                                utc_ms: clock.now_utc_ms(),
                            });
                            wp_force_refresh = true;
                        }
                        let _ = reply.send(resp);
                    }
                }
            }
            RecvOutcome::Msg(AgentMsg::SyncHttp {
                method,
                path,
                peer,
                body,
                reply,
            }) => {
                let now_m = clock.mono_ms();
                let br_h = source_freshness_label(&br_rec, now_m, BROWSER_FRESHNESS_TTL_MS);
                let lec_h = source_freshness_label(&lec_rec, now_m, LECTURE_FRESHNESS_TTL_MS);
                let mut v2 = V2Runtime {
                    storage: &mut storage,
                    bus: &mut bus,
                    clock: &clock,
                    pki_dir: &pki_dir,
                    sync_cfg: &mut sync_cfg,
                    mtls_srv: &mut mtls_srv,
                    enroll_srv: &mut enroll_srv,
                    srv_fp: &mut srv_fp,
                    inbox: &inbox,
                    pause_state: &pause_state,
                    wallpaper_privacy: wp_cfg.privacy_hidden,
                    browser_health: &br_h,
                    lecture_health: &lec_h,
                };
                let resp = handle_sync_http(&method, &path, peer.as_ref(), &body, &mut v2);
                let _ = reply.send(resp);
            }
            RecvOutcome::Msg(AgentMsg::EnrollHttp {
                method,
                path,
                body,
                reply,
            }) => {
                let now_u = clock.now_utc_ms();
                let resp = handle_enroll_http(&method, &path, &body, &mut storage, now_u);
                if enroll_srv.is_some()
                    && !protocol::has_active_enrollment_invites_on(storage.connection(), now_u)
                        .unwrap_or(false)
                    && let Some(esrv) = enroll_srv.take()
                {
                    esrv.stop();
                }
                let _ = reply.send(resp);
            }
            RecvOutcome::Timeout => {}
            RecvOutcome::Closed => break,
        }

        let now_utc = clock.now_utc_ms();
        let now_sec = now_utc / 1000;
        let _ = automation::tick_on(storage.connection_mut(), now_sec);
        if let Ok(auto_st) = automation::state_on(storage.connection()) {
            // Live context -> automation hook: sustained high-confidence off-plan during active focus
            if auto_st.consent
                && !auto_st.halted
                && let Some(ref focus_sess) = auto_st.focus_session
            {
                let off_plan_now = evaluate_live_off_plan(
                    &storage,
                    &active_rules,
                    &fg_rec,
                    &br_rec,
                    session_unlocked && !pause_state.paused && !suspended,
                    now_utc,
                );
                if off_plan_now {
                    let since = match off_plan_since_sec.as_ref() {
                        Some((sess, t0)) if sess == focus_sess => *t0,
                        _ => {
                            off_plan_since_sec = Some((focus_sess.clone(), now_sec));
                            now_sec
                        }
                    };
                    let sustained = now_sec.saturating_sub(since);
                    if sustained >= 30 {
                        let quiet = is_local_quiet_hour(now_utc, DEFAULT_ZONE);
                        let bucket = now_sec / 60;
                        let ev = serde_json::json!({
                            "id": format!("live-offplan-{focus_sess}-{bucket}"),
                            "type": "context.off_plan",
                            "source": "context",
                            "time": now_sec,
                            "origin": "live",
                            "data": {
                                "session": focus_sess,
                                "confidence": "high",
                                "sustained_seconds": sustained,
                                "private": false,
                                "conflict": false,
                                "quiet": quiet,
                            },
                        });
                        let _ = automation::ingest_on(
                            storage.connection_mut(),
                            "context",
                            &ev,
                            now_sec,
                        );
                    }
                } else if off_plan_since_sec
                    .as_ref()
                    .is_some_and(|(s, _)| s == focus_sess)
                {
                    off_plan_since_sec = None;
                    let ev = serde_json::json!({
                        "id": format!("live-cleared-{focus_sess}-{now_utc}"),
                        "type": "context.cleared",
                        "source": "context",
                        "time": now_sec,
                        "origin": "live",
                        "data": { "session": focus_sess },
                    });
                    let _ =
                        automation::ingest_on(storage.connection_mut(), "context", &ev, now_sec);
                }
            } else {
                off_plan_since_sec = None;
            }

            // Local tray notifications are decoupled from remote mobile focus feature flag
            // and pull strictly from target = 'local_tray' so phone focus commands are never stolen.
            if auto_st.consent
                && !auto_st.halted
                && let Ok(Some(cmd)) = automation::pending_for_target_on(
                    storage.connection_mut(),
                    "local_tray",
                    now_sec,
                )
            {
                show_tray_balloon(
                    "LifeOS Gentle Nudge",
                    "You appear off-plan for this study session.",
                );
                let _ = automation::ack_on(storage.connection_mut(), &cmd.id, "shown", now_sec);
            }
        }

        if let Some(_drift) = jump_detector.check_jump(&clock) {
            logger.log(now_utc, "clock jump detected; rotating open generations");
            let fg_s = fg_rec.current_state().cloned();
            let pr_s = pr_rec.current_state().cloned();
            let sess_s = sess_rec.current_state().cloned();
            let pwr_s = pwr_rec.current_state().cloned();

            fg_rec.close(&mut storage, &clock, CloseReason::ClockJump);
            pr_rec.close(&mut storage, &clock, CloseReason::ClockJump);
            br_rec.close(&mut storage, &clock, CloseReason::ClockJump);
            lec_rec.close(&mut storage, &clock, CloseReason::ClockJump);
            sess_rec.close(&mut storage, &clock, CloseReason::ClockJump);
            pwr_rec.close(&mut storage, &clock, CloseReason::ClockJump);

            if !suspended {
                if let Some(s) = sess_s {
                    let _ = sess_rec.open(&mut storage, &clock, Some(s));
                }
                if let Some(s) = pwr_s {
                    let _ = pwr_rec.open(&mut storage, &clock, Some(s));
                }
                if session_unlocked && !pause_state.paused {
                    if let Some(s) = fg_s {
                        let _ = fg_rec.open(&mut storage, &clock, Some(s));
                    }
                    if let Some(s) = pr_s {
                        let _ = pr_rec.open(&mut storage, &clock, Some(s));
                    }
                }
            }
        }

        if pause_state.paused
            && let Some(until) = pause_state.until_utc_ms
            && now_utc >= until
        {
            pause_state = PausedSetting::default();
            save_paused_setting(&mut storage, &pause_state, now_utc);
            if session_unlocked && !suspended {
                let fg_init = foreground_state_from_app(
                    resolver.resolve_hwnd(current_foreground_hwnd()),
                    &active_rules,
                );
                let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                let _ = pr_rec.open(
                    &mut storage,
                    &clock,
                    Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                );
            }
            bus.publish_event(BusEvent::CapturePaused { paused: false });
            wp_force_refresh = true;
            logger.log(now_utc, "pause timer expired; auto-resumed");
        }

        if last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
            let now_m = clock.mono_ms();
            fg_rec.checkpoint(&mut storage, &clock);
            pr_rec.checkpoint(&mut storage, &clock);
            sess_rec.checkpoint(&mut storage, &clock);
            pwr_rec.checkpoint(&mut storage, &clock);
            // Enforce source freshness TTL: never checkpoint a disconnected browser/lecture stream forever.
            if br_rec.is_open() {
                if let Some(last_m) = br_rec.last_observed_mono_ms
                    && now_m.saturating_sub(last_m) > BROWSER_FRESHNESS_TTL_MS
                {
                    let (occ_m, occ_u) = boundary_times(last_m, &clock);
                    br_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Gap);
                    logger.log(
                        now_utc,
                        "browser source freshness expired; closed at last confirmed time",
                    );
                } else {
                    br_rec.checkpoint(&mut storage, &clock);
                }
            }
            if lec_rec.is_open() {
                if let Some(last_m) = lec_rec.last_observed_mono_ms
                    && now_m.saturating_sub(last_m) > LECTURE_FRESHNESS_TTL_MS
                {
                    let (occ_m, occ_u) = boundary_times(last_m, &clock);
                    lec_rec.close_at(&mut storage, occ_m, occ_u, CloseReason::Gap);
                    logger.log(
                        now_utc,
                        "lecture source freshness expired; closed at last confirmed time",
                    );
                } else {
                    lec_rec.checkpoint(&mut storage, &clock);
                }
            }
            if enroll_srv.is_some()
                && !protocol::has_active_enrollment_invites_on(storage.connection(), now_utc)
                    .unwrap_or(false)
                && let Some(esrv) = enroll_srv.take()
            {
                esrv.stop();
                logger.log(
                    now_utc,
                    "enrollment TLS listener stopped (no active pairing invites)",
                );
            }
            last_checkpoint = Instant::now();
        }

        if wp_cfg.enabled
            && (wp_force_refresh || last_wp_refresh.elapsed() >= WALLPAPER_CHECK_INTERVAL)
        {
            let forced = wp_force_refresh;
            wp_force_refresh = false;
            let now_m = clock.mono_ms();
            if let Ok(snap) = build_daily_snapshot(
                &storage,
                &mut bus,
                None,
                now_utc,
                SnapshotRuntime {
                    paused: pause_state.paused,
                    wallpaper_privacy: wp_cfg.privacy_hidden,
                    browser_health: source_freshness_label(
                        &br_rec,
                        now_m,
                        BROWSER_FRESHNESS_TTL_MS,
                    ),
                    lecture_health: source_freshness_label(
                        &lec_rec,
                        now_m,
                        LECTURE_FRESHNESS_TTL_MS,
                    ),
                },
            ) {
                #[cfg(windows)]
                if let Err(e) = refresh_native_wallpapers(
                    &mut storage,
                    &wp_cfg,
                    &snap,
                    &mut wp_controller,
                    &mut wp_gate,
                    clock.mono_ms(),
                    &dir,
                    forced,
                ) {
                    logger.log(now_utc, &format!("wallpaper refresh error: {e}"));
                }
                #[cfg(not(windows))]
                let _ = snap;
            }
            last_wp_refresh = Instant::now();
        }
    }

    fg_rec.close(&mut storage, &clock, CloseReason::Normal);
    pr_rec.close(&mut storage, &clock, CloseReason::Normal);
    br_rec.close(&mut storage, &clock, CloseReason::Normal);
    lec_rec.close(&mut storage, &clock, CloseReason::Normal);
    sess_rec.close(&mut storage, &clock, CloseReason::Normal);
    pwr_rec.close(&mut storage, &clock, CloseReason::Normal);

    if let Some(done) = end_session_done {
        let (lock, cvar) = &*done;
        if let Ok(mut guard) = lock.lock() {
            *guard = true;
            cvar.notify_all();
        }
    }

    if let Some(esrv) = enroll_srv.take() {
        esrv.stop();
    }
    if let Some(srv) = mtls_srv.take() {
        srv.stop();
    }
    pipe_server.stop();
    request_message_loop_stop();
    let _ = msg_thread.join();
    logger.log(clock.now_utc_ms(), "stopped cleanly");
}

#[allow(clippy::too_many_arguments)]
fn apply_live_external_op(
    storage: &mut Storage,
    bus: &mut EventBus,
    _clock: &dyn Clock,
    actor: &IpcActorInfo,
    op: &ExternalIngestOp,
    br_rec: &mut StreamRecorder,
    lec_rec: &mut StreamRecorder,
    fg_rec: &StreamRecorder,
    now_mono_ms: i64,
    now_utc_ms: i64,
) {
    match op.stream_kind {
        StreamKind::Browser => {
            let os_fg = fg_rec
                .current_state()
                .and_then(|s| s.subject_key.as_deref())
                .map(|s| context::normalize_app_subject(s).into_owned());
            let browser_family = op
                .payload
                .get("browser_app")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("app:unknown_browser");
            let window_focused = op
                .payload
                .get("window_focused")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let match_status = if !window_focused {
                "unfocused"
            } else if os_fg.as_deref() == Some(browser_family) {
                "matched"
            } else {
                "unmatched"
            };
            let st = if matches!(
                op.coverage,
                Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable
            ) {
                StreamState::gap(
                    op.coverage,
                    op.reason.clone().unwrap_or_else(|| "privacy".to_string()),
                )
            } else if match_status != "matched" {
                StreamState::gap(Coverage::Unknown, format!("browser_{match_status}"))
            } else {
                let mut payload = op.payload.clone();
                payload.insert("actor_id".to_string(), serde_json::json!(actor.actor_id));
                payload.insert("source_id".to_string(), serde_json::json!(op.source_id));
                payload.insert("match_status".to_string(), serde_json::json!(match_status));
                StreamState {
                    coverage: op.coverage,
                    state_key: op.state_key.clone(),
                    subject_key: op.subject_key.clone(),
                    payload_version: op.payload_version.max(2),
                    payload,
                    reason: op.reason.clone(),
                }
            };
            let age_ms = now_utc_ms
                .saturating_sub(op.source_timestamp_utc_ms)
                .clamp(0, BROWSER_FRESHNESS_TTL_MS);
            let eff_mono = now_mono_ms.saturating_sub(age_ms);
            if !br_rec.is_open() {
                let _ = br_rec.open_at(storage, eff_mono, now_utc_ms, Some(st));
            } else {
                br_rec.set_state_at(storage, eff_mono, now_utc_ms, st);
                br_rec.touch_observed(now_mono_ms, now_utc_ms);
            }
        }
        StreamKind::LecturePlayback => {
            let is_auth = matches!(actor.role, IpcRole::StudentTrackerWriter | IpcRole::Owner);
            let mut payload = op.payload.clone();
            payload.insert("actor_id".to_string(), serde_json::json!(actor.actor_id));
            payload.insert("source_id".to_string(), serde_json::json!(op.source_id));
            payload.insert(
                "authenticated_integration".to_string(),
                serde_json::json!(is_auth),
            );
            let st = if matches!(
                op.coverage,
                Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable
            ) {
                StreamState::gap(
                    op.coverage,
                    op.reason
                        .clone()
                        .unwrap_or_else(|| "unavailable".to_string()),
                )
            } else {
                StreamState {
                    coverage: op.coverage,
                    state_key: op.state_key.clone(),
                    subject_key: op.subject_key.clone(),
                    payload_version: op.payload_version.max(2),
                    payload: payload.clone(),
                    reason: op.reason.clone(),
                }
            };
            let age_ms = now_utc_ms
                .saturating_sub(op.source_timestamp_utc_ms)
                .clamp(0, LECTURE_FRESHNESS_TTL_MS);
            let eff_mono = now_mono_ms.saturating_sub(age_ms);
            if !lec_rec.is_open() {
                let _ = lec_rec.open_at(storage, eff_mono, now_utc_ms, Some(st));
            } else {
                lec_rec.set_state_at(storage, eff_mono, now_utc_ms, st);
                lec_rec.touch_observed(now_mono_ms, now_utc_ms);
            }

            // Update verified lecture progress catalog when media_id/lecture_id are present
            if let (Some(media_id), Some(lecture_id)) = (
                op.payload
                    .get("media_id")
                    .and_then(serde_json::Value::as_str),
                op.payload
                    .get("lecture_id")
                    .and_then(serde_json::Value::as_str),
            ) {
                let course_key = op.payload.get("course").and_then(serde_json::Value::as_str);
                let media_mode = op
                    .payload
                    .get("media_mode")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("video");
                let duration_ms = op
                    .payload
                    .get("duration_ms")
                    .and_then(serde_json::Value::as_i64);
                let resume_pos = op
                    .payload
                    .get("resume_position_ms")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0);
                let wall_delta = op
                    .payload
                    .get("verified_wall_delta_ms")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0);
                let intervals: Vec<(i64, i64)> = op
                    .payload
                    .get("coverage_intervals")
                    .and_then(serde_json::Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                let pair = item.as_array()?;
                                Some((pair.first()?.as_i64()?, pair.get(1)?.as_i64()?))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let completion_status = op
                    .payload
                    .get("completion_status")
                    .and_then(serde_json::Value::as_str);
                let completion_prov = op
                    .payload
                    .get("completion_provenance")
                    .and_then(serde_json::Value::as_str);
                let source_rev = op
                    .payload
                    .get("source_revision")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                if let Ok(prog) = storage.merge_lecture_progress(
                    media_id,
                    lecture_id,
                    &op.source_id,
                    course_key,
                    media_mode,
                    duration_ms,
                    resume_pos,
                    wall_delta,
                    &intervals,
                    completion_status,
                    completion_prov,
                    source_rev,
                    now_utc_ms,
                ) {
                    bus.publish_event(BusEvent::LectureEvent {
                        lecture_id: lecture_id.to_string(),
                        media_id: media_id.to_string(),
                        state: op
                            .state_key
                            .clone()
                            .unwrap_or_else(|| "observed".to_string()),
                        utc_ms: now_utc_ms,
                    });
                    // Optional user-configured auto-complete policy on verified coverage completion
                    if prog.completion_status == "completed_verified"
                        && let Ok(linked_tasks) = storage.list_tasks(None, None, Some(lecture_id))
                    {
                        for t in linked_tasks {
                            if t.status != lifeos_contracts::TaskStatus::Done
                                && t.auto_complete_policy.as_deref() == Some("verified_coverage_90")
                                && t.media_ref.as_deref().is_none_or(|m| m == media_id)
                                && let Ok(updated) = storage.update_task(
                                    &t.task_id,
                                    t.revision,
                                    None,
                                    None,
                                    None,
                                    Some(lifeos_contracts::TaskStatus::Done),
                                    None,
                                    None,
                                    None,
                                    None,
                                    None,
                                    None,
                                    None,
                                    "verified_lecture_completion",
                                    Some("auto-completed by verified_coverage_90 policy"),
                                    now_utc_ms,
                                )
                            {
                                bus.publish_event(BusEvent::TaskChanged {
                                    task_id: updated.task_id,
                                    revision: updated.revision,
                                    status: updated.status,
                                    utc_ms: now_utc_ms,
                                });
                            }
                        }
                    }
                    // Live verified lecture end hook: only fires on live committed `ended` with
                    // `completed_verified` (never on pause, buffer, seek, or backfill/replay!).
                    if op.state_key.as_deref() == Some("ended")
                        && prog.completion_status == "completed_verified"
                        && let Ok(auto_st) = automation::state_on(storage.connection())
                        && let Some(active_sess) = auto_st.focus_session
                    {
                        let now_sec = now_utc_ms / 1000;
                        let ev = serde_json::json!({
                            "id": format!("live-lec-end-{}-{}", op.op_id, lecture_id),
                            "type": "lecture.ended",
                            "source": "student",
                            "time": now_sec,
                            "origin": "live",
                            "data": {
                                "session": active_sess,
                                "lecture_id": lecture_id,
                                "verified": true,
                            },
                        });
                        let _ = automation::ingest_on(
                            storage.connection_mut(),
                            "student",
                            &ev,
                            now_sec,
                        );
                    }
                }
            }
        }
        _ => {}
    }
}

fn is_local_quiet_hour(now_utc_ms: i64, zone: &str) -> bool {
    use chrono::Timelike;
    let dt = DateTime::from_timestamp_millis(now_utc_ms).unwrap_or_else(chrono::Utc::now);
    let hour = if let Ok(tz) = zone.parse::<Tz>() {
        dt.with_timezone(&tz).hour()
    } else {
        dt.hour()
    };
    !(7..23).contains(&hour)
}

fn evaluate_live_off_plan(
    storage: &Storage,
    rules: &RuleConfig,
    fg_rec: &StreamRecorder,
    br_rec: &StreamRecorder,
    active_session_ok: bool,
    now_utc_ms: i64,
) -> bool {
    if !active_session_ok {
        return false;
    }
    let Some(fg_state) = fg_rec.current_state() else {
        return false;
    };
    if fg_state.coverage != Coverage::Observed {
        return false;
    }
    let Some(raw_app) = fg_state.subject_key.as_deref() else {
        return false;
    };
    let norm_app = context::normalize_app_subject(raw_app);
    let domain = br_rec.current_state().and_then(|bs| {
        if bs.coverage == Coverage::Observed {
            bs.payload.get("domain").and_then(serde_json::Value::as_str)
        } else {
            None
        }
    });

    // Determine high-confidence category from highest-priority matching rule
    let mut best_rule: Option<&context::Rule> = None;
    for r in &rules.rules {
        let app_match = r
            .app
            .as_deref()
            .is_none_or(|a| a.eq_ignore_ascii_case(norm_app.as_ref()));
        let dom_match = match (&r.domain, domain) {
            (Some(rd), Some(d)) => context::host_match(d, rd, r.subdomains),
            (Some(_), None) => false,
            (None, _) => true,
        };
        if app_match && dom_match && best_rule.is_none_or(|cur| r.priority > cur.priority) {
            best_rule = Some(r);
        }
    }
    let Some(matched) = best_rule else {
        return false;
    };
    if matched.confidence != "high" {
        return false;
    }
    let date_str = today_local_date(now_utc_ms, DEFAULT_ZONE);
    if let Ok(Some(plan)) = storage.get_plan(&date_str) {
        if plan.rest_day {
            return false;
        }
        return plan
            .blocked_categories
            .iter()
            .any(|b| b.eq_ignore_ascii_case(&matched.category));
    }
    matches!(
        matched.category.as_str(),
        "distraction" | "entertainment" | "social" | "gaming"
    )
}

fn build_status(
    pause: &PausedSetting,
    recorders: &[&StreamRecorder],
    now_mono_ms: i64,
    inbox_drops: u64,
    gap_recoveries: u64,
    external_sources: Vec<lifeos_contracts::ExternalSourceStatus>,
) -> AgentStatus {
    let mut streams = Vec::with_capacity(recorders.len());
    let mut ingest_failures = 0u64;
    let mut last_commit_utc_ms: Option<i64> = None;

    for rec in recorders {
        ingest_failures += rec.ingest_failures;
        if let Some(t) = rec.last_commit_utc_ms {
            last_commit_utc_ms = Some(last_commit_utc_ms.map_or(t, |prev| prev.max(t)));
        }
        let state = rec.current_state();
        let freshness = match rec.kind {
            StreamKind::Browser => Some(stream_status_freshness(
                rec,
                now_mono_ms,
                BROWSER_FRESHNESS_TTL_MS,
            )),
            StreamKind::LecturePlayback => Some(stream_status_freshness(
                rec,
                now_mono_ms,
                LECTURE_FRESHNESS_TTL_MS,
            )),
            _ => Some(if rec.is_open() { "live" } else { "closed" }.to_string()),
        };
        streams.push(StreamStatus {
            stream_key: rec.stream_key.clone(),
            kind: rec.kind,
            open_generation_id: rec.open_generation_id(),
            coverage: state.map(|s| s.coverage),
            current_state: state.and_then(|s| s.state_key.clone()),
            current_subject: state.and_then(|s| s.subject_key.clone()),
            covered_until_offset_ms: rec.covered_until_offset_ms(),
            last_commit_utc_ms: rec.last_commit_utc_ms,
            last_observed_utc_ms: rec.last_observed_utc_ms,
            freshness,
        });
    }

    AgentStatus {
        running: true,
        pid: std::process::id(),
        paused: pause.paused,
        paused_until_utc_ms: pause.until_utc_ms,
        queue_drops: hook_drop_count() + inbox_drops,
        ingest_failures,
        last_commit_utc_ms,
        streams,
        gap_recoveries,
        external_sources,
    }
}
