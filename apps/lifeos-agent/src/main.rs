#![cfg_attr(windows, windows_subsystem = "windows")]

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lifeos_contracts::{
    AgentStatus, CloseReason, Coverage, Platform, Request, Response, StreamKind, StreamStatus,
};
use lifeos_core::{Clock, ClockJumpDetector, StreamRecorder, StreamState, SystemClock};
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

enum AgentMsg {
    Native(NativeEvent),
    Ipc {
        req: Request,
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

    let mut pause_state = load_paused_setting(&mut storage, now_utc);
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
                req: req.clone(),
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
            "started pid={} sqlite={} paused={}",
            std::process::id(),
            Storage::sqlite_version(),
            pause_state.paused
        ),
    );

    let mut jump_detector = ClockJumpDetector::new(&clock);
    let mut last_checkpoint = Instant::now();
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
                    sess_rec.set_state(&mut storage, &clock, StreamState::observed("locked", None));
                    logger.log(clock.now_utc_ms(), "boundary: session locked");
                }
                NativeEvent::SessionDisconnected { .. } | NativeEvent::SessionLogoff { .. } => {
                    session_unlocked = false;
                    fg_rec.close(&mut storage, &clock, CloseReason::Disconnect);
                    pr_rec.close(&mut storage, &clock, CloseReason::Disconnect);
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
                NativeEvent::EndSession { done } => {
                    end_session_done = Some(done);
                    logger.log(clock.now_utc_ms(), "boundary: WM_ENDSESSION shutdown");
                    break;
                }
            },
            Ok(AgentMsg::Ipc { req, reply }) => match req {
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
                    let status =
                        build_status(&pause_state, &[&fg_rec, &pr_rec, &sess_rec, &pwr_rec]);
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
            logger.log(now_utc, "pause timer expired; auto-resumed");
        }

        if last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
            fg_rec.checkpoint(&mut storage, &clock);
            pr_rec.checkpoint(&mut storage, &clock);
            sess_rec.checkpoint(&mut storage, &clock);
            pwr_rec.checkpoint(&mut storage, &clock);
            last_checkpoint = Instant::now();
        }
    }

    fg_rec.close(&mut storage, &clock, CloseReason::Normal);
    pr_rec.close(&mut storage, &clock, CloseReason::Normal);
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
