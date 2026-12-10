#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

use thiserror::Error;

pub const IDLE_THRESHOLD_MS: u32 = 180_000;
pub const FOREGROUND_RECONCILE_MS: u32 = 2_000;
pub const PRESENCE_POLL_MS: u32 = 5_000;
pub const POWER_POLL_MS: u32 = 30_000;

#[derive(Debug, Error)]
pub enum WindowsError {
    #[error("agent already running for current user")]
    AlreadyRunning,
    #[error("win32 error in {op}: code {code}")]
    Win32 { op: &'static str, code: u32 },
    #[error("unsupported platform")]
    UnsupportedPlatform,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForegroundApp {
    App(String),
    Unknown { reason: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitialSessionState {
    Unlocked,
    Locked,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSupply {
    Ac,
    Battery,
    Unknown,
}

#[derive(Debug, Clone)]
pub enum NativeEvent {
    ForegroundHwnd { hwnd: isize, mono_ms: i64 },
    Presence { active: bool, mono_ms: i64 },
    SessionLocked { mono_ms: i64 },
    SessionUnlocked { mono_ms: i64 },
    SessionDisconnected { mono_ms: i64 },
    SessionConnected { mono_ms: i64 },
    SessionLogoff { mono_ms: i64 },
    PowerSuspend { mono_ms: i64 },
    PowerResume { mono_ms: i64 },
    PowerSupplyChanged { supply: PowerSupply, mono_ms: i64 },
    TrayPause15m,
    TrayResume,
    TrayTogglePrivacy,
    TrayStartFocus25m,
    TrayEndFocus,
    TrayQuit,
    EndSession { done: Arc<(Mutex<bool>, Condvar)> },
}

impl NativeEvent {
    /// Hard session/power/privacy/shutdown boundaries take priority over normal telemetry
    /// so they cannot be dropped behind a saturated foreground/presence queue.
    pub fn is_priority(&self) -> bool {
        !matches!(
            self,
            Self::ForegroundHwnd { .. } | Self::Presence { .. } | Self::PowerSupplyChanged { .. }
        )
    }

    pub fn occurrence_mono_ms(&self) -> Option<i64> {
        match self {
            Self::ForegroundHwnd { mono_ms, .. }
            | Self::Presence { mono_ms, .. }
            | Self::SessionLocked { mono_ms }
            | Self::SessionUnlocked { mono_ms }
            | Self::SessionDisconnected { mono_ms }
            | Self::SessionConnected { mono_ms }
            | Self::SessionLogoff { mono_ms }
            | Self::PowerSuspend { mono_ms }
            | Self::PowerResume { mono_ms }
            | Self::PowerSupplyChanged { mono_ms, .. } => Some(*mono_ms),
            Self::TrayPause15m
            | Self::TrayResume
            | Self::TrayTogglePrivacy
            | Self::TrayStartFocus25m
            | Self::TrayEndFocus
            | Self::TrayQuit
            | Self::EndSession { .. } => None,
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};

    use lifeos_desktop::tray::{TrayAction, TrayIcon};

    use windows_sys::Win32::Foundation::{
        BOOL, CloseHandle, ERROR_ALREADY_EXISTS, FALSE, FILETIME, GetLastError, HANDLE, HINSTANCE,
        HWND, LPARAM, LRESULT, LocalFree, MAX_PATH, TRUE, WPARAM,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::RemoteDesktop::{
        NOTIFY_FOR_THIS_SESSION, ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE,
        WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory,
        WTSINFOEXW, WTSQuerySessionInformationW, WTSRegisterSessionNotification, WTSSessionInfoEx,
        WTSUnRegisterSessionNotification,
    };
    use windows_sys::Win32::System::SystemInformation::{GetTickCount, GetTickCount64};
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, OpenProcess,
        OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::System::WindowsProgramming::GetComputerNameW;
    use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        EVENT_SYSTEM_FOREGROUND, EnumChildWindows, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, KillTimer, MSG, PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC,
        PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PostMessageW, PostQuitMessage, RegisterClassW,
        SetTimer, TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
        WM_CLOSE, WM_DESTROY, WM_ENDSESSION, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_TIMER,
        WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED, WTS_CONSOLE_CONNECT,
        WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK,
        WTS_SESSION_LOGOFF, WTS_SESSION_UNLOCK,
    };

    use super::*;

    const TIMER_FOREGROUND_ID: usize = 1;
    const TIMER_PRESENCE_ID: usize = 2;
    const TIMER_POWER_ID: usize = 3;
    const WM_APP_STOP: u32 = WM_APP + 1;
    const WM_APP_BALLOON: u32 = WM_APP + 21;

    static PENDING_BALLOON: OnceLock<Mutex<Option<(String, String)>>> = OnceLock::new();

    pub type EventSink = Arc<dyn Fn(NativeEvent) -> bool + Send + Sync>;

    static EVENT_SINK: OnceLock<EventSink> = OnceLock::new();
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    static HOOK_DROPS: AtomicU64 = AtomicU64::new(0);
    static MESSAGE_HWND: AtomicIsize = AtomicIsize::new(0);
    thread_local! {
        static TRAY_ICON: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    }

    /// Bind the Win32 message loop's monotonic clock origin to the agent's shared `SystemClock` epoch.
    pub fn init_monotonic_epoch(epoch: Instant) {
        let _ = EPOCH.set(epoch);
    }

    fn mono_ms() -> i64 {
        EPOCH.get_or_init(Instant::now).elapsed().as_millis() as i64
    }

    pub fn hook_drop_count() -> u64 {
        HOOK_DROPS.load(Ordering::Relaxed)
    }

    fn emit_event(ev: NativeEvent) {
        if let Some(sink) = EVENT_SINK.get()
            && !sink(ev)
        {
            HOOK_DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsString::from(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn current_user_sid_string() -> Result<String, WindowsError> {
        let mut token: HANDLE = null_mut();
        // SAFETY: GetCurrentProcess() returns a pseudo-handle; token out-pointer is valid.
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if ok == 0 {
            return Err(WindowsError::Win32 {
                op: "OpenProcessToken",
                code: unsafe { GetLastError() },
            });
        }

        let mut needed: u32 = 0;
        // SAFETY: First call queries required buffer length for TokenUser.
        unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed) };
        if needed == 0 {
            let code = unsafe { GetLastError() };
            unsafe { CloseHandle(token) };
            return Err(WindowsError::Win32 {
                op: "GetTokenInformation(size)",
                code,
            });
        }

        let mut buf = vec![0u8; needed as usize];
        // SAFETY: buf has `needed` bytes capacity.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(WindowsError::Win32 {
                op: "GetTokenInformation",
                code: unsafe { GetLastError() },
            });
        }

        // SAFETY: buf holds a valid TOKEN_USER header initialized by GetTokenInformation.
        let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let mut sid_str_ptr: *mut u16 = null_mut();
        // SAFETY: Sid pointer lives inside `buf`; ConvertSidToStringSidW allocates with LocalAlloc.
        let ok = unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_str_ptr) };
        if ok == 0 || sid_str_ptr.is_null() {
            return Err(WindowsError::Win32 {
                op: "ConvertSidToStringSidW",
                code: unsafe { GetLastError() },
            });
        }

        // SAFETY: sid_str_ptr is a NUL-terminated UTF-16 string allocated by ConvertSidToStringSidW.
        let sid = unsafe {
            let mut len = 0usize;
            while *sid_str_ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(sid_str_ptr, len);
            let s = OsString::from_wide(slice).to_string_lossy().into_owned();
            LocalFree(sid_str_ptr.cast());
            s
        };
        Ok(sid)
    }

    pub fn current_session_id() -> Result<u32, WindowsError> {
        let mut session_id: u32 = 0;
        // SAFETY: ProcessIdToSessionId writes into valid stack u32.
        let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
        if ok == 0 {
            return Err(WindowsError::Win32 {
                op: "ProcessIdToSessionId",
                code: unsafe { GetLastError() },
            });
        }
        Ok(session_id)
    }

    pub fn computer_name() -> String {
        let mut buf = [0u16; MAX_PATH as usize];
        let mut len = buf.len() as u32;
        // SAFETY: buf and len are valid writable pointers.
        let ok = unsafe { GetComputerNameW(buf.as_mut_ptr(), &mut len) };
        if ok != 0 && len > 0 {
            OsString::from_wide(&buf[..len as usize])
                .to_string_lossy()
                .into_owned()
        } else {
            "windows-pc".to_string()
        }
    }

    pub fn boot_key(now_utc_ms: i64) -> String {
        // SAFETY: GetTickCount64 has no preconditions.
        let uptime_ms = unsafe { GetTickCount64() } as i64;
        let boot_utc_ms = now_utc_ms.saturating_sub(uptime_ms);
        let rounded_10s = (boot_utc_ms / 10_000) * 10_000;
        format!("boot-{rounded_10s}")
    }

    pub struct SingletonGuard {
        handle: HANDLE,
    }

    // SAFETY: Mutex handle is owned solely by SingletonGuard and closed once on Drop.
    unsafe impl Send for SingletonGuard {}

    impl SingletonGuard {
        pub fn acquire(sid: &str) -> Result<Self, WindowsError> {
            let name = to_wide_null(&format!("Local\\LifeOS.Agent.{sid}"));
            // SAFETY: NUL-terminated UTF-16 name passed to CreateMutexW.
            let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
            if handle.is_null() {
                return Err(WindowsError::Win32 {
                    op: "CreateMutexW",
                    code: unsafe { GetLastError() },
                });
            }
            // SAFETY: GetLastError reads thread-local last error immediately after CreateMutexW.
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe { CloseHandle(handle) };
                return Err(WindowsError::AlreadyRunning);
            }
            Ok(Self { handle })
        }
    }

    impl Drop for SingletonGuard {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: handle is valid and owned by self.
                unsafe { CloseHandle(self.handle) };
            }
        }
    }

    pub fn query_initial_session_state() -> InitialSessionState {
        let mut buf: *mut u16 = null_mut();
        let mut bytes: u32 = 0;
        // SAFETY: WTSQuerySessionInformationW allocates output buffer freed below with WTSFreeMemory.
        let ok = unsafe {
            WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
                WTSSessionInfoEx,
                &mut buf,
                &mut bytes,
            )
        };
        if ok == 0 || buf.is_null() || (bytes as usize) < std::mem::size_of::<WTSINFOEXW>() {
            if !buf.is_null() {
                unsafe { WTSFreeMemory(buf.cast()) };
            }
            return InitialSessionState::Unknown;
        }
        // SAFETY: size verified >= size_of::<WTSINFOEXW>(); Level == 1 gives SessionFlags.
        unsafe {
            let info = &*(buf.cast::<WTSINFOEXW>());
            let res = if info.Level == 1 {
                let flags = info.Data.WTSInfoExLevel1.SessionFlags as u32;
                if flags == WTS_SESSIONSTATE_UNLOCK {
                    InitialSessionState::Unlocked
                } else if flags == WTS_SESSIONSTATE_LOCK {
                    InitialSessionState::Locked
                } else {
                    InitialSessionState::Unknown
                }
            } else {
                InitialSessionState::Unknown
            };
            WTSFreeMemory(buf.cast());
            res
        }
    }

    pub fn query_power_supply() -> PowerSupply {
        let mut status = SYSTEM_POWER_STATUS {
            ACLineStatus: 255,
            BatteryFlag: 255,
            BatteryLifePercent: 255,
            SystemStatusFlag: 0,
            BatteryLifeTime: 0,
            BatteryFullLifeTime: 0,
        };
        // SAFETY: valid mutable pointer to SYSTEM_POWER_STATUS.
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        if ok == 0 {
            return PowerSupply::Unknown;
        }
        match status.ACLineStatus {
            1 => PowerSupply::Ac,
            0 => PowerSupply::Battery,
            _ => PowerSupply::Unknown,
        }
    }

    pub fn query_presence_active(threshold_ms: u32) -> bool {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: cbSize initialized to size_of::<LASTINPUTINFO>().
        let ok = unsafe { GetLastInputInfo(&mut lii) };
        if ok == 0 {
            return true;
        }
        // SAFETY: GetTickCount has no preconditions; wrapping_sub handles 49.7-day wrap.
        let now_tick = unsafe { GetTickCount() };
        let idle_ms = now_tick.wrapping_sub(lii.dwTime);
        idle_ms < threshold_ms
    }

    pub fn current_foreground_hwnd() -> isize {
        // SAFETY: GetForegroundWindow has no preconditions.
        (unsafe { GetForegroundWindow() }) as isize
    }

    pub struct ProcessResolver {
        cache: HashMap<(u32, u64), String>,
    }

    impl ProcessResolver {
        pub fn new() -> Self {
            Self {
                cache: HashMap::new(),
            }
        }

        pub fn resolve_hwnd(&mut self, hwnd_val: isize) -> ForegroundApp {
            if hwnd_val == 0 {
                return ForegroundApp::Unknown {
                    reason: "no_foreground",
                };
            }
            let hwnd = hwnd_val as HWND;
            let mut pid: u32 = 0;
            // SAFETY: GetWindowThreadProcessId accepts any HWND and writes PID if non-null.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == 0 {
                return ForegroundApp::Unknown { reason: "no_pid" };
            }

            let app = self.resolve_pid(pid);
            if let ForegroundApp::App(ref name) = app
                && name == "applicationframehost.exe"
                && let Some(child_pid) = find_uwp_child_pid(hwnd, pid)
            {
                let child_app = self.resolve_pid(child_pid);
                if matches!(child_app, ForegroundApp::App(_)) {
                    return child_app;
                }
            }
            app
        }

        fn resolve_pid(&mut self, pid: u32) -> ForegroundApp {
            // SAFETY: OpenProcess with minimal PROCESS_QUERY_LIMITED_INFORMATION rights.
            let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if proc_handle.is_null() {
                return ForegroundApp::Unknown {
                    reason: "access_denied",
                };
            }

            let creation_key = get_process_creation_time(proc_handle);
            if let Some(created) = creation_key
                && let Some(cached) = self.cache.get(&(pid, created))
            {
                // SAFETY: proc_handle opened above.
                unsafe { CloseHandle(proc_handle) };
                return ForegroundApp::App(cached.clone());
            }

            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            // SAFETY: buf has `len` u16 elements.
            let ok = unsafe {
                QueryFullProcessImageNameW(
                    proc_handle,
                    PROCESS_NAME_WIN32,
                    buf.as_mut_ptr(),
                    &mut len,
                )
            };
            // SAFETY: proc_handle opened above.
            unsafe { CloseHandle(proc_handle) };

            if ok == 0 || len == 0 {
                return ForegroundApp::Unknown {
                    reason: "image_query_failed",
                };
            }

            let full = OsString::from_wide(&buf[..len as usize])
                .to_string_lossy()
                .into_owned();
            let file_name = Path::new(&full)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase())
                .filter(|n| !n.is_empty());

            match file_name {
                Some(name) => {
                    if let Some(created) = creation_key {
                        if self.cache.len() > 512 {
                            self.cache.clear();
                        }
                        self.cache.insert((pid, created), name.clone());
                    }
                    ForegroundApp::App(name)
                }
                None => ForegroundApp::Unknown {
                    reason: "empty_image_name",
                },
            }
        }
    }

    impl Default for ProcessResolver {
        fn default() -> Self {
            Self::new()
        }
    }

    fn get_process_creation_time(handle: HANDLE) -> Option<u64> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut creation = zero;
        let mut exit = zero;
        let mut kernel = zero;
        let mut user = zero;
        // SAFETY: Valid FILETIME pointers passed to GetProcessTimes.
        let ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        Some(((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64))
    }

    struct ChildSearch {
        host_pid: u32,
        found_pid: Option<u32>,
    }

    unsafe extern "system" fn enum_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam points to a live ChildSearch struct on the stack of find_uwp_child_pid.
        let state = unsafe { &mut *(lparam as *mut ChildSearch) };
        let mut child_pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut child_pid) };
        if child_pid != 0 && child_pid != state.host_pid {
            state.found_pid = Some(child_pid);
            return FALSE;
        }
        TRUE
    }

    fn find_uwp_child_pid(parent: HWND, host_pid: u32) -> Option<u32> {
        let mut search = ChildSearch {
            host_pid,
            found_pid: None,
        };
        // SAFETY: EnumChildWindows runs synchronously before `search` leaves scope.
        unsafe {
            EnumChildWindows(
                parent,
                Some(enum_child_proc),
                (&mut search as *mut ChildSearch) as LPARAM,
            );
        }
        search.found_pid
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        _id_object: i32,
        _id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        if event == EVENT_SYSTEM_FOREGROUND {
            emit_event(NativeEvent::ForegroundHwnd {
                hwnd: hwnd as isize,
                mono_ms: mono_ms(),
            });
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TIMER => {
                match wparam {
                    TIMER_FOREGROUND_ID => {
                        emit_event(NativeEvent::ForegroundHwnd {
                            hwnd: current_foreground_hwnd(),
                            mono_ms: mono_ms(),
                        });
                    }
                    TIMER_PRESENCE_ID => {
                        emit_event(NativeEvent::Presence {
                            active: query_presence_active(IDLE_THRESHOLD_MS),
                            mono_ms: mono_ms(),
                        });
                    }
                    TIMER_POWER_ID => {
                        emit_event(NativeEvent::PowerSupplyChanged {
                            supply: query_power_supply(),
                            mono_ms: mono_ms(),
                        });
                    }
                    _ => {}
                }
                0
            }
            WM_WTSSESSION_CHANGE => {
                let ts = mono_ms();
                match wparam as u32 {
                    WTS_SESSION_LOCK => emit_event(NativeEvent::SessionLocked { mono_ms: ts }),
                    WTS_SESSION_UNLOCK => emit_event(NativeEvent::SessionUnlocked { mono_ms: ts }),
                    WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
                        emit_event(NativeEvent::SessionDisconnected { mono_ms: ts })
                    }
                    WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => {
                        emit_event(NativeEvent::SessionConnected { mono_ms: ts })
                    }
                    WTS_SESSION_LOGOFF => emit_event(NativeEvent::SessionLogoff { mono_ms: ts }),
                    _ => {}
                }
                0
            }
            WM_POWERBROADCAST => {
                let ts = mono_ms();
                match wparam as u32 {
                    PBT_APMSUSPEND => emit_event(NativeEvent::PowerSuspend { mono_ms: ts }),
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                        emit_event(NativeEvent::PowerResume { mono_ms: ts })
                    }
                    PBT_APMPOWERSTATUSCHANGE => emit_event(NativeEvent::PowerSupplyChanged {
                        supply: query_power_supply(),
                        mono_ms: ts,
                    }),
                    _ => {}
                }
                TRUE as LRESULT
            }
            WM_QUERYENDSESSION => TRUE as LRESULT,
            WM_ENDSESSION => {
                if wparam != 0 {
                    let done = Arc::new((Mutex::new(false), Condvar::new()));
                    if let Some(sink) = EVENT_SINK.get()
                        && sink(NativeEvent::EndSession { done: done.clone() })
                    {
                        let (lock, cvar) = &*done;
                        if let Ok(guard) = lock.lock() {
                            let _ = cvar.wait_timeout_while(
                                guard,
                                std::time::Duration::from_secs(2),
                                |finished| !*finished,
                            );
                        }
                    }
                }
                0
            }
            WM_APP_STOP | WM_CLOSE => {
                // SAFETY: hwnd is our own hidden window.
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_APP_BALLOON => {
                if let Some(lock) = PENDING_BALLOON.get()
                    && let Ok(mut guard) = lock.lock()
                    && let Some((title, body)) = guard.take()
                {
                    TRAY_ICON.with(|cell| {
                        if let Ok(borrow) = cell.try_borrow()
                            && let Some(ref tray) = *borrow
                        {
                            tray.show_balloon(&title, &body);
                        }
                    });
                }
                0
            }
            WM_DESTROY => {
                TRAY_ICON.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        let _ = borrow.take();
                    }
                });
                // SAFETY: PostQuitMessage exits GetMessageW on this thread.
                unsafe { PostQuitMessage(0) };
                0
            }
            _ => {
                if lifeos_desktop::tray::is_context_menu_trigger(msg, lparam) {
                    // SAFETY: hwnd is our valid hidden window handle on the UI thread.
                    if let Some(action) =
                        unsafe { lifeos_desktop::tray::show_context_menu_for_hwnd(hwnd) }
                    {
                        match action {
                            TrayAction::StartFocus25m => emit_event(NativeEvent::TrayStartFocus25m),
                            TrayAction::EndFocus => emit_event(NativeEvent::TrayEndFocus),
                            TrayAction::Pause15m => emit_event(NativeEvent::TrayPause15m),
                            TrayAction::Resume => emit_event(NativeEvent::TrayResume),
                            TrayAction::TogglePrivacy => emit_event(NativeEvent::TrayTogglePrivacy),
                            TrayAction::Quit => emit_event(NativeEvent::TrayQuit),
                        }
                    }
                    return 0;
                }
                let handled = TRAY_ICON.with(|cell| {
                    cell.try_borrow_mut()
                        .ok()
                        .and_then(|mut g| g.as_mut().map(|t| t.handle_taskbar_created(msg)))
                        .unwrap_or(false)
                });
                if handled {
                    return 0;
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }

    pub fn request_message_loop_stop() {
        let raw = MESSAGE_HWND.load(Ordering::SeqCst);
        if raw != 0 {
            // SAFETY: raw is a valid hidden top-level HWND created by this process.
            unsafe {
                PostMessageW(raw as HWND, WM_APP_STOP, 0, 0);
            }
        }
    }

    pub fn show_tray_balloon(title: &str, body: &str) {
        let raw = MESSAGE_HWND.load(Ordering::SeqCst);
        if raw != 0 {
            let lock = PENDING_BALLOON.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = lock.lock() {
                *guard = Some((title.to_string(), body.to_string()));
            }
            // SAFETY: raw is a valid hidden top-level HWND created by this process.
            unsafe {
                PostMessageW(raw as HWND, WM_APP_BALLOON, 0, 0);
            }
        }
    }

    pub fn run_message_loop(sink: EventSink) -> Result<(), WindowsError> {
        let _ = EPOCH.get_or_init(Instant::now);
        let _ = EVENT_SINK.set(sink);

        // SAFETY: GetModuleHandleW(null()) returns current executable HINSTANCE.
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(null()) };
        let class_name = to_wide_null("LifeOSAgentHiddenWindow");

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };

        // SAFETY: wc has valid class_name and wnd_proc pointers.
        if unsafe { RegisterClassW(&wc) } == 0 {
            return Err(WindowsError::Win32 {
                op: "RegisterClassW",
                code: unsafe { GetLastError() },
            });
        }

        let title = to_wide_null("LifeOS Agent");
        // Hidden top-level window (NOT HWND_MESSAGE) so WTS/power broadcasts arrive.
        // SAFETY: valid class_name, title, and hinstance.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                null_mut(),
                null_mut(),
                hinstance,
                null(),
            )
        };
        if hwnd.is_null() {
            return Err(WindowsError::Win32 {
                op: "CreateWindowExW",
                code: unsafe { GetLastError() },
            });
        }
        MESSAGE_HWND.store(hwnd as isize, Ordering::SeqCst);
        TRAY_ICON.with(|cell| {
            *cell.borrow_mut() = Some(TrayIcon::add(hwnd));
        });

        // SAFETY: hwnd is a valid top-level window on the current thread.
        let wts_ok = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) };
        if wts_ok == 0 {
            let code = unsafe { GetLastError() };
            MESSAGE_HWND.store(0, Ordering::SeqCst);
            unsafe { DestroyWindow(hwnd) };
            return Err(WindowsError::Win32 {
                op: "WTSRegisterSessionNotification",
                code,
            });
        }

        // SAFETY: Out-of-context WinEventHook bound to this thread's message loop.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };

        // SAFETY: SetTimer on our hidden hwnd for periodic reconciliation/presence/power.
        unsafe {
            SetTimer(hwnd, TIMER_FOREGROUND_ID, FOREGROUND_RECONCILE_MS, None);
            SetTimer(hwnd, TIMER_PRESENCE_ID, PRESENCE_POLL_MS, None);
            SetTimer(hwnd, TIMER_POWER_ID, POWER_POLL_MS, None);
        }

        // Emit initial samples immediately on startup.
        let ts = mono_ms();
        emit_event(NativeEvent::ForegroundHwnd {
            hwnd: current_foreground_hwnd(),
            mono_ms: ts,
        });
        emit_event(NativeEvent::Presence {
            active: query_presence_active(IDLE_THRESHOLD_MS),
            mono_ms: ts,
        });
        emit_event(NativeEvent::PowerSupplyChanged {
            supply: query_power_supply(),
            mono_ms: ts,
        });

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: Standard Win32 GetMessageW loop for hwnd's thread.
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // SAFETY: Clean up hook, timers, and WTS registration before thread exit.
        TRAY_ICON.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
        unsafe {
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
            KillTimer(hwnd, TIMER_FOREGROUND_ID);
            KillTimer(hwnd, TIMER_PRESENCE_ID);
            KillTimer(hwnd, TIMER_POWER_ID);
            WTSUnRegisterSessionNotification(hwnd);
        }
        MESSAGE_HWND.store(0, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(not(windows))]
mod stub {
    use super::*;

    pub fn init_monotonic_epoch(_epoch: Instant) {}
    pub fn hook_drop_count() -> u64 {
        0
    }
    pub fn current_user_sid_string() -> Result<String, WindowsError> {
        Err(WindowsError::UnsupportedPlatform)
    }
    pub fn current_session_id() -> Result<u32, WindowsError> {
        Err(WindowsError::UnsupportedPlatform)
    }
    pub fn computer_name() -> String {
        "non-windows".to_string()
    }
    pub fn boot_key(_now_utc_ms: i64) -> String {
        "boot-0".to_string()
    }
    pub struct SingletonGuard;
    impl SingletonGuard {
        pub fn acquire(_sid: &str) -> Result<Self, WindowsError> {
            Err(WindowsError::UnsupportedPlatform)
        }
    }
    pub fn query_initial_session_state() -> InitialSessionState {
        InitialSessionState::Unknown
    }
    pub fn query_power_supply() -> PowerSupply {
        PowerSupply::Unknown
    }
    pub fn query_presence_active(_threshold_ms: u32) -> bool {
        true
    }
    pub fn current_foreground_hwnd() -> isize {
        0
    }
    pub struct ProcessResolver;
    impl ProcessResolver {
        pub fn new() -> Self {
            Self
        }
        pub fn resolve_hwnd(&mut self, _hwnd: isize) -> ForegroundApp {
            ForegroundApp::Unknown {
                reason: "unsupported_platform",
            }
        }
    }
    impl Default for ProcessResolver {
        fn default() -> Self {
            Self::new()
        }
    }
    pub type EventSink = Arc<dyn Fn(NativeEvent) -> bool + Send + Sync>;

    pub fn request_message_loop_stop() {}
    pub fn show_tray_balloon(_title: &str, _body: &str) {}
    pub fn run_message_loop(_sink: EventSink) -> Result<(), WindowsError> {
        Err(WindowsError::UnsupportedPlatform)
    }
}

#[cfg(not(windows))]
pub use stub::*;
