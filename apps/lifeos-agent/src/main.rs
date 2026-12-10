#![cfg_attr(windows, windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use chrono::DateTime;
use chrono_tz::Tz;
use lifeos_contracts::{
    AgentStatus, CloseReason, Coverage, DailySnapshot, ManualRecord, OverrideRecord, PayloadMap,
    Platform, Request, Response, SnapshotFocus, SnapshotHealth, SnapshotOutcomes, SnapshotPrivacy,
    SnapshotScore, SnapshotStudy, SnapshotTask, StreamKind, StreamStatus, WallpaperOwnershipRecord,
    WallpaperStatusInfo, WallpaperTheme,
};
use lifeos_core::analytics::{
    self, ManualEntry, PlanInput, Slice, day_bounds, evaluate, unplanned_day,
};
use lifeos_core::bus::{BusEvent, EventBus};
use lifeos_core::context::{self, ContextOverride, ContextPlan, RuleConfig, SourceSpan};
use lifeos_core::{Clock, ClockJumpDetector, StreamRecorder, StreamState, SystemClock};
use lifeos_desktop::model::{
    ApplyOutcome, MIN_REFRESH_MS, Monitor, RefreshGate, WallpaperOwnership, project,
};
use lifeos_desktop::render::{atomic_png, render};
#[cfg(windows)]
use lifeos_desktop::win_wallpaper::{ComDesktopWallpaper, is_fullscreen_suppressed};
use lifeos_ipc::PipeServerHandle;
use lifeos_storage::Storage;
use lifeos_windows::{
    ForegroundApp, IDLE_THRESHOLD_MS, InitialSessionState, NativeEvent, PowerSupply,
    ProcessResolver, SingletonGuard, WindowsError, boot_key, computer_name,
    current_foreground_hwnd, current_session_id, current_user_sid_string, hook_drop_count,
    query_initial_session_state, query_power_supply, query_presence_active,
    request_message_loop_stop, run_message_loop,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_LOG_BYTES: u64 = 1_048_576;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);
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
}

enum AgentMsg {
    Native(NativeEvent),
    Ipc {
        req: Box<Request>,
        reply: SyncSender<Response>,
    },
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

fn foreground_state_from_app(app: ForegroundApp) -> StreamState {
    match app {
        ForegroundApp::App(name) => StreamState::observed("focused", Some(name)),
        ForegroundApp::Unknown { reason } => StreamState::gap(Coverage::Unknown, reason),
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
    browser_seen: bool,
    lecture_seen: bool,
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
                let _unplanned =
                    unplanned_day(&slices, day_start, eval_end, None).map_err(|e| e.to_string())?;
                (
                    "no_plan".to_string(),
                    0,
                    None,
                    None,
                    None,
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
        },
        outcomes: SnapshotOutcomes { completed, planned },
        focus: SnapshotFocus {
            state: "idle".to_string(),
            phone_actual: "unavailable".to_string(),
            phone_confirmed_fresh: false,
        },
        health: SnapshotHealth {
            desktop: if rt.paused { "paused" } else { "available" }.to_string(),
            browser: if rt.browser_seen {
                "available"
            } else {
                "unknown"
            }
            .to_string(),
            student_tracker: if rt.lecture_seen {
                "available"
            } else {
                "unknown"
            }
            .to_string(),
            android: "unavailable".to_string(),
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
fn refresh_native_wallpapers(
    storage: &mut Storage,
    cfg: &WallpaperConfig,
    snap: &DailySnapshot,
    gate: &mut RefreshGate,
    mono_ms: i64,
    dir: &Path,
) {
    if !cfg.enabled {
        return;
    }
    let Ok(view) = project(snap, cfg.allow_aliases, cfg.show_score) else {
        return;
    };
    gate.suppressed = is_fullscreen_suppressed();
    let Ok(com) = ComDesktopWallpaper::open() else {
        return;
    };
    let Ok(monitors) = com.enumerate_monitors() else {
        return;
    };
    let Some((mon_id, mon_geo)) = monitors.into_iter().next() else {
        return;
    };
    let layout_key = format!(
        "{}x{}:{}",
        mon_geo.width,
        mon_geo.height,
        cfg.theme.as_str()
    );
    let (should, hash) = gate.decision(&view, &layout_key, mono_ms, false);
    if !should {
        return;
    }

    let mut existing = storage.list_wallpaper_ownership().unwrap_or_default();
    let mut ownership = WallpaperOwnership::new(com);
    if existing.is_empty() {
        if ownership.enable(&[mon_id.as_str()], true).is_err() {
            return;
        }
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

    let out_png = dir.join("wallpaper").join("current.png");
    let Ok(img) = render(&view, &mon_geo, cfg.theme) else {
        return;
    };
    if atomic_png(&img, &out_png).is_err() {
        return;
    }
    let out_str = out_png.to_string_lossy().into_owned();
    if ownership.apply(&mon_id, &out_str) == ApplyOutcome::Applied {
        gate.committed(&view, hash, mono_ms);
    }

    for (mid, st) in &ownership.monitors {
        let _ = storage.upsert_wallpaper_ownership(&WallpaperOwnershipRecord {
            monitor_id: mid.clone(),
            original_path: st.original.clone(),
            last_applied_path: st.last.clone(),
            owned: st.owned,
            updated_utc_ms: snap.as_of_ms,
        });
    }
}

#[cfg(windows)]
fn disable_native_wallpapers(storage: &mut Storage) {
    let existing = storage.list_wallpaper_ownership().unwrap_or_default();
    if existing.is_empty() {
        return;
    }
    if let Ok(com) = ComDesktopWallpaper::open() {
        let mut ownership = WallpaperOwnership::new(com);
        ownership.enabled = true;
        for rec in existing {
            ownership.monitors.insert(
                rec.monitor_id,
                lifeos_desktop::model::MonitorOwnership {
                    original: rec.original_path,
                    last: rec.last_applied_path,
                    owned: rec.owned,
                },
            );
        }
        let _ = ownership.disable();
    }
    let _ = storage.clear_wallpaper_ownership();
}

#[cfg(not(windows))]
fn disable_native_wallpapers(storage: &mut Storage) {
    let _ = storage.clear_wallpaper_ownership();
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
    let mut bus = EventBus::new(Uuid::new_v4());
    let mut browser_seen = false;
    let mut lecture_seen = false;

    let (init_sess_state, mut session_unlocked) =
        session_state_from_initial(query_initial_session_state());
    let _ = sess_rec.open(&mut storage, &clock, Some(init_sess_state));
    let _ = pwr_rec.open(
        &mut storage,
        &clock,
        Some(power_state(query_power_supply())),
    );

    let mut resolver = ProcessResolver::new();
    let mut suspended = false;
    if session_unlocked && !pause_state.paused {
        let fg_init = foreground_state_from_app(resolver.resolve_hwnd(current_foreground_hwnd()));
        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
        let pr_init = presence_state(query_presence_active(IDLE_THRESHOLD_MS));
        let _ = pr_rec.open(&mut storage, &clock, Some(pr_init));
    }

    let (tx_core, rx_core) = sync_channel::<AgentMsg>(1024);

    let tx_ipc = tx_core.clone();
    let pipe_server = match PipeServerHandle::start(&sid, session_id, move |req| {
        let (reply_tx, reply_rx) = sync_channel(1);
        if tx_ipc
            .try_send(AgentMsg::Ipc {
                req: Box::new(req.clone()),
                reply: reply_tx,
            })
            .is_err()
        {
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

    let tx_win = tx_core.clone();
    let msg_thread = std::thread::Builder::new()
        .name("lifeos-win32-loop".to_string())
        .spawn(move || {
            let sink =
                Arc::new(move |ev: NativeEvent| tx_win.try_send(AgentMsg::Native(ev)).is_ok());
            if let Err(e) = run_message_loop(sink) {
                let _ = e;
            }
        })
        .expect("spawn win32 loop");

    logger.log(
        clock.now_utc_ms(),
        &format!(
            "started v1 pid={} sqlite={} paused={}",
            std::process::id(),
            Storage::sqlite_version(),
            pause_state.paused
        ),
    );

    let mut jump_detector = ClockJumpDetector::new(&clock);
    let mut last_checkpoint = Instant::now();
    let mut last_wp_refresh = Instant::now();
    let mut end_session_done: Option<Arc<(Mutex<bool>, Condvar)>> = None;

    loop {
        match rx_core.recv_timeout(Duration::from_secs(1)) {
            Ok(AgentMsg::Native(ev)) => match ev {
                NativeEvent::ForegroundHwnd { hwnd, mono_ms } => {
                    if session_unlocked && !pause_state.paused && !suspended {
                        let st = foreground_state_from_app(resolver.resolve_hwnd(hwnd));
                        fg_rec.set_state_at(&mut storage, mono_ms, clock.now_utc_ms(), st);
                    }
                }
                NativeEvent::Presence { active, mono_ms } => {
                    if session_unlocked && !pause_state.paused && !suspended {
                        pr_rec.set_state_at(
                            &mut storage,
                            mono_ms,
                            clock.now_utc_ms(),
                            presence_state(active),
                        );
                    }
                }
                NativeEvent::SessionLocked { .. } => {
                    session_unlocked = false;
                    fg_rec.close(&mut storage, &clock, CloseReason::Lock);
                    pr_rec.close(&mut storage, &clock, CloseReason::Lock);
                    br_rec.close(&mut storage, &clock, CloseReason::Lock);
                    lec_rec.close(&mut storage, &clock, CloseReason::Lock);
                    sess_rec.set_state(&mut storage, &clock, StreamState::observed("locked", None));
                    logger.log(clock.now_utc_ms(), "boundary: session locked");
                }
                NativeEvent::SessionDisconnected { .. } | NativeEvent::SessionLogoff { .. } => {
                    session_unlocked = false;
                    fg_rec.close(&mut storage, &clock, CloseReason::Disconnect);
                    pr_rec.close(&mut storage, &clock, CloseReason::Disconnect);
                    br_rec.close(&mut storage, &clock, CloseReason::Disconnect);
                    lec_rec.close(&mut storage, &clock, CloseReason::Disconnect);
                    sess_rec.set_state(
                        &mut storage,
                        &clock,
                        StreamState::observed("disconnected", None),
                    );
                    logger.log(clock.now_utc_ms(), "boundary: session disconnected/logoff");
                }
                NativeEvent::SessionUnlocked { .. } | NativeEvent::SessionConnected { .. } => {
                    session_unlocked = true;
                    if !suspended {
                        if sess_rec.is_open() {
                            sess_rec.set_state(
                                &mut storage,
                                &clock,
                                StreamState::observed("unlocked", None),
                            );
                        } else {
                            let _ = sess_rec.open(
                                &mut storage,
                                &clock,
                                Some(StreamState::observed("unlocked", None)),
                            );
                        }
                        if !pause_state.paused {
                            let fg_init = foreground_state_from_app(
                                resolver.resolve_hwnd(current_foreground_hwnd()),
                            );
                            let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                            let _ = pr_rec.open(
                                &mut storage,
                                &clock,
                                Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                            );
                        }
                    }
                    logger.log(clock.now_utc_ms(), "boundary: session unlocked/connected");
                }
                NativeEvent::PowerSuspend { .. } => {
                    suspended = true;
                    fg_rec.close(&mut storage, &clock, CloseReason::Suspend);
                    pr_rec.close(&mut storage, &clock, CloseReason::Suspend);
                    br_rec.close(&mut storage, &clock, CloseReason::Suspend);
                    lec_rec.close(&mut storage, &clock, CloseReason::Suspend);
                    sess_rec.close(&mut storage, &clock, CloseReason::Suspend);
                    pwr_rec.close(&mut storage, &clock, CloseReason::Suspend);
                    logger.log(clock.now_utc_ms(), "boundary: power suspend");
                }
                NativeEvent::PowerResume { .. } => {
                    suspended = false;
                    let (init_s, unlocked) =
                        session_state_from_initial(query_initial_session_state());
                    session_unlocked = unlocked;
                    let _ = sess_rec.open(&mut storage, &clock, Some(init_s));
                    let _ = pwr_rec.open(
                        &mut storage,
                        &clock,
                        Some(power_state(query_power_supply())),
                    );
                    if session_unlocked && !pause_state.paused {
                        let fg_init = foreground_state_from_app(
                            resolver.resolve_hwnd(current_foreground_hwnd()),
                        );
                        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                        let _ = pr_rec.open(
                            &mut storage,
                            &clock,
                            Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                        );
                    }
                    logger.log(clock.now_utc_ms(), "boundary: power resume");
                }
                NativeEvent::PowerSupplyChanged { supply, mono_ms } => {
                    if !suspended {
                        pwr_rec.set_state_at(
                            &mut storage,
                            mono_ms,
                            clock.now_utc_ms(),
                            power_state(supply),
                        );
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
                    logger.log(now, "tray: paused 15m");
                }
                NativeEvent::TrayResume => {
                    let now = clock.now_utc_ms();
                    pause_state = PausedSetting::default();
                    save_paused_setting(&mut storage, &pause_state, now);
                    if session_unlocked && !suspended {
                        let fg_init = foreground_state_from_app(
                            resolver.resolve_hwnd(current_foreground_hwnd()),
                        );
                        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                        let _ = pr_rec.open(
                            &mut storage,
                            &clock,
                            Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                        );
                    }
                    bus.publish_event(BusEvent::CapturePaused { paused: false });
                    logger.log(now, "tray: resumed");
                }
                NativeEvent::TrayTogglePrivacy => {
                    let now = clock.now_utc_ms();
                    wp_cfg.privacy_hidden = !wp_cfg.privacy_hidden;
                    save_wallpaper_config(&mut storage, &wp_cfg, now);
                    logger.log(
                        now,
                        &format!("tray: wallpaper privacy={}", wp_cfg.privacy_hidden),
                    );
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
            Ok(AgentMsg::Ipc { req, reply }) => match *req {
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
                    let status = build_status(
                        &pause_state,
                        &[&fg_rec, &pr_rec, &sess_rec, &pwr_rec, &br_rec, &lec_rec],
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
                        );
                        let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                        let _ = pr_rec.open(
                            &mut storage,
                            &clock,
                            Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                        );
                    }
                    bus.publish_event(BusEvent::CapturePaused { paused: false });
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
                    let resp = match storage.export_jsonl(from_utc_ms, to_utc_ms, Path::new(&path))
                    {
                        Ok((intervals_exported, markers_exported)) => Response::ExportResult {
                            path,
                            intervals_exported,
                            markers_exported,
                        },
                        Err(e) => Response::Error {
                            code: e.code().to_string(),
                            message: e.to_string(),
                        },
                    };
                    let _ = reply.send(resp);
                }
                Request::IngestBrowser {
                    browser_family,
                    profile_id: _,
                    window_focused,
                    coverage,
                    domain,
                    route_key,
                    rule_version,
                    media_playing,
                    progress_observed,
                    page_visible,
                    reason,
                    timestamp_utc_ms: _,
                } => {
                    if !session_unlocked || pause_state.paused || suspended {
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: "ignored_while_paused_or_locked".to_string(),
                        });
                    } else {
                        browser_seen = true;
                        let st = if matches!(
                            coverage,
                            Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable
                        ) {
                            StreamState::gap(
                                coverage,
                                reason.unwrap_or_else(|| "privacy".to_string()),
                            )
                        } else {
                            let mut payload: PayloadMap = BTreeMap::new();
                            payload.insert(
                                "browser_app".to_string(),
                                serde_json::json!(browser_family),
                            );
                            payload.insert(
                                "window_focused".to_string(),
                                serde_json::json!(window_focused),
                            );
                            payload
                                .insert("match_status".to_string(), serde_json::json!("matched"));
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
                                payload
                                    .insert("media_playing".to_string(), serde_json::json!(true));
                            }
                            if progress_observed {
                                payload.insert(
                                    "progress_observed".to_string(),
                                    serde_json::json!(true),
                                );
                            }
                            if page_visible {
                                payload.insert("page_visible".to_string(), serde_json::json!(true));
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
                        if !br_rec.is_open() {
                            let _ = br_rec.open(&mut storage, &clock, Some(st));
                        } else {
                            br_rec.set_state(&mut storage, &clock, st);
                        }
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: "browser_recorded".to_string(),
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
                    position_ms: _,
                    length_ms: _,
                    timestamp_utc_ms: _,
                } => {
                    if !session_unlocked || pause_state.paused || suspended {
                        let _ = reply.send(Response::Ack {
                            ok: true,
                            message: "ignored_while_paused_or_locked".to_string(),
                        });
                    } else {
                        lecture_seen = true;
                        let mut payload: PayloadMap = BTreeMap::new();
                        payload.insert("surface_app".to_string(), serde_json::json!(surface_app));
                        payload.insert(
                            "authenticated_integration".to_string(),
                            serde_json::json!(true),
                        );
                        if let Some(c) = course {
                            payload.insert("course".to_string(), serde_json::json!(c));
                        }
                        payload.insert("visible".to_string(), serde_json::json!(visible));
                        payload.insert(
                            "progress_observed".to_string(),
                            serde_json::json!(progress_observed),
                        );
                        let st = StreamState {
                            coverage: Coverage::Observed,
                            state_key: Some(state),
                            subject_key: Some(subject_key),
                            payload_version: 1,
                            payload,
                            reason: None,
                        };
                        if !lec_rec.is_open() {
                            let _ = lec_rec.open(&mut storage, &clock, Some(st));
                        } else {
                            lec_rec.set_state(&mut storage, &clock, st);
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
                    let resp = match storage.finalize_plan(&local_date, expected_revision, now) {
                        Ok(p) => {
                            bus.publish_event(BusEvent::PlanUpdated {
                                local_date: p.local_date.clone(),
                                revision: p.revision,
                            });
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
                    let resp = match build_daily_snapshot(
                        &storage,
                        &mut bus,
                        local_date.as_deref(),
                        now,
                        SnapshotRuntime {
                            paused: pause_state.paused,
                            wallpaper_privacy: wp_cfg.privacy_hidden,
                            browser_seen,
                            lecture_seen,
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
                        Ok(_) => match storage.save_rules(expected_revision, &rules_json, now) {
                            Ok(rev) => {
                                bus.publish_event(BusEvent::RulesUpdated { revision: rev });
                                Response::Rules {
                                    revision: rev,
                                    rules_json,
                                }
                            }
                            Err(e) => Response::Error {
                                code: e.code().to_string(),
                                message: e.to_string(),
                            },
                        },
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
                        Ok(()) => Response::Ack {
                            ok: true,
                            message: format!("override {} added", rec.override_id),
                        },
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
                        Ok(()) => Response::Ack {
                            ok: true,
                            message: format!("manual record {} added", rec.record_id),
                        },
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
                    let resp = match build_daily_snapshot(
                        &storage,
                        &mut bus,
                        local_date.as_deref(),
                        now,
                        SnapshotRuntime {
                            paused: pause_state.paused,
                            wallpaper_privacy: wp_cfg.privacy_hidden,
                            browser_seen,
                            lecture_seen,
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
                } => {
                    let now = clock.now_utc_ms();
                    wp_cfg.enabled = true;
                    wp_cfg.theme = theme;
                    wp_cfg.allow_aliases = allow_aliases;
                    wp_cfg.show_score = show_score;
                    save_wallpaper_config(&mut storage, &wp_cfg, now);
                    if let Ok(snap) = build_daily_snapshot(
                        &storage,
                        &mut bus,
                        None,
                        now,
                        SnapshotRuntime {
                            paused: pause_state.paused,
                            wallpaper_privacy: wp_cfg.privacy_hidden,
                            browser_seen,
                            lecture_seen,
                        },
                    ) {
                        #[cfg(windows)]
                        refresh_native_wallpapers(
                            &mut storage,
                            &wp_cfg,
                            &snap,
                            &mut wp_gate,
                            clock.mono_ms(),
                            &dir,
                        );
                        #[cfg(not(windows))]
                        let _ = snap;
                    }
                    let _ = reply.send(Response::Ack {
                        ok: true,
                        message: "wallpaper enabled".to_string(),
                    });
                }
                Request::WallpaperDisable => {
                    let now = clock.now_utc_ms();
                    wp_cfg.enabled = false;
                    save_wallpaper_config(&mut storage, &wp_cfg, now);
                    disable_native_wallpapers(&mut storage);
                    let _ = reply.send(Response::Ack {
                        ok: true,
                        message: "wallpaper disabled and owned monitors restored".to_string(),
                    });
                }
                Request::WallpaperPrivacy { hidden } => {
                    let now = clock.now_utc_ms();
                    wp_cfg.privacy_hidden = hidden;
                    save_wallpaper_config(&mut storage, &wp_cfg, now);
                    let _ = reply.send(Response::Ack {
                        ok: true,
                        message: format!("wallpaper privacy={hidden}"),
                    });
                }
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let now_utc = clock.now_utc_ms();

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
                let fg_init =
                    foreground_state_from_app(resolver.resolve_hwnd(current_foreground_hwnd()));
                let _ = fg_rec.open(&mut storage, &clock, Some(fg_init));
                let _ = pr_rec.open(
                    &mut storage,
                    &clock,
                    Some(presence_state(query_presence_active(IDLE_THRESHOLD_MS))),
                );
            }
            bus.publish_event(BusEvent::CapturePaused { paused: false });
            logger.log(now_utc, "pause timer expired; auto-resumed");
        }

        if last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
            fg_rec.checkpoint(&mut storage, &clock);
            pr_rec.checkpoint(&mut storage, &clock);
            sess_rec.checkpoint(&mut storage, &clock);
            pwr_rec.checkpoint(&mut storage, &clock);
            br_rec.checkpoint(&mut storage, &clock);
            lec_rec.checkpoint(&mut storage, &clock);
            last_checkpoint = Instant::now();
        }

        if wp_cfg.enabled && last_wp_refresh.elapsed() >= Duration::from_secs(60) {
            last_wp_refresh = Instant::now();
            if let Ok(snap) = build_daily_snapshot(
                &storage,
                &mut bus,
                None,
                now_utc,
                SnapshotRuntime {
                    paused: pause_state.paused,
                    wallpaper_privacy: wp_cfg.privacy_hidden,
                    browser_seen,
                    lecture_seen,
                },
            ) {
                #[cfg(windows)]
                refresh_native_wallpapers(
                    &mut storage,
                    &wp_cfg,
                    &snap,
                    &mut wp_gate,
                    clock.mono_ms(),
                    &dir,
                );
                #[cfg(not(windows))]
                let _ = snap;
            }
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

    pipe_server.stop();
    request_message_loop_stop();
    let _ = msg_thread.join();
    logger.log(clock.now_utc_ms(), "stopped cleanly");
}

fn build_status(pause: &PausedSetting, recorders: &[&StreamRecorder]) -> AgentStatus {
    let mut streams = Vec::with_capacity(recorders.len());
    let mut ingest_failures = 0u64;
    let mut last_commit_utc_ms: Option<i64> = None;

    for rec in recorders {
        ingest_failures += rec.ingest_failures;
        if let Some(t) = rec.last_commit_utc_ms {
            last_commit_utc_ms = Some(last_commit_utc_ms.map_or(t, |prev| prev.max(t)));
        }
        let state = rec.current_state();
        streams.push(StreamStatus {
            stream_key: rec.stream_key.clone(),
            kind: rec.kind,
            open_generation_id: rec.open_generation_id(),
            coverage: state.map(|s| s.coverage),
            current_state: state.and_then(|s| s.state_key.clone()),
            current_subject: state.and_then(|s| s.subject_key.clone()),
            covered_until_offset_ms: rec.covered_until_offset_ms(),
            last_commit_utc_ms: rec.last_commit_utc_ms,
        });
    }

    AgentStatus {
        running: true,
        pid: std::process::id(),
        paused: pause.paused,
        paused_until_utc_ms: pause.until_utc_ms,
        queue_drops: hook_drop_count(),
        ingest_failures,
        last_commit_utc_ms,
        streams,
    }
}
