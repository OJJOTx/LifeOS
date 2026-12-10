#![cfg(windows)]

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, IDI_APPLICATION, LoadIconW, MF_STRING,
    PostMessageW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_NULL, WM_RBUTTONUP,
};

pub const WM_TRAY_CALLBACK: u32 = WM_APP + 20;
pub const CMD_TRAY_PAUSE_15: usize = 1001;
pub const CMD_TRAY_RESUME: usize = 1002;
pub const CMD_TRAY_TOGGLE_PRIVACY: usize = 1003;
pub const CMD_TRAY_QUIT: usize = 1004;
pub const CMD_TRAY_START_FOCUS_25: usize = 1005;
pub const CMD_TRAY_END_FOCUS: usize = 1006;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Pause15m,
    Resume,
    TogglePrivacy,
    StartFocus25m,
    EndFocus,
    Quit,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsString::from(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub struct TrayIcon {
    hwnd: HWND,
    taskbar_created_msg: u32,
    added: bool,
}

impl TrayIcon {
    pub fn add(hwnd: HWND) -> Self {
        let msg_name = to_wide_null("TaskbarCreated");
        // SAFETY: NUL-terminated UTF-16 string.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(msg_name.as_ptr()) };
        let mut tray = Self {
            hwnd,
            taskbar_created_msg,
            added: false,
        };
        tray.ensure_registered();
        tray
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        if !self.added {
            return;
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        let t_wide = to_wide_null(title);
        let nt = t_wide.len().min(nid.szInfoTitle.len());
        nid.szInfoTitle[..nt].copy_from_slice(&t_wide[..nt]);
        if nt == nid.szInfoTitle.len() {
            nid.szInfoTitle[nt - 1] = 0;
        }
        let b_wide = to_wide_null(body);
        let nb = b_wide.len().min(nid.szInfo.len());
        nid.szInfo[..nb].copy_from_slice(&b_wide[..nb]);
        if nb == nid.szInfo.len() {
            nid.szInfo[nb - 1] = 0;
        }
        // SAFETY: Valid NOTIFYICONDATAW struct on HWND thread.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    pub fn ensure_registered(&mut self) {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        // SAFETY: Standard system application icon.
        nid.hIcon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
        let tip = to_wide_null("LifeOS Agent");
        let n = tip.len().min(nid.szTip.len());
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        // SAFETY: Valid NOTIFYICONDATAW struct on HWND thread.
        self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
    }

    pub fn handle_taskbar_created(&mut self, msg: u32) -> bool {
        if self.taskbar_created_msg != 0 && msg == self.taskbar_created_msg {
            self.ensure_registered();
            return true;
        }
        false
    }
}

pub fn is_context_menu_trigger(msg: u32, lparam: LPARAM) -> bool {
    if msg != WM_TRAY_CALLBACK {
        return false;
    }
    let ev = (lparam as u32) & 0xFFFF;
    ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU
}

/// Displays the tray context menu for `hwnd`.
///
/// # Safety
/// `hwnd` must be a valid window handle owned by the current UI thread.
pub unsafe fn show_context_menu_for_hwnd(hwnd: HWND) -> Option<TrayAction> {
    static MENU_OPEN: AtomicBool = AtomicBool::new(false);
    if MENU_OPEN
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return None;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            MENU_OPEN.store(false, Ordering::SeqCst);
        }
    }
    let _guard = Guard;

    // SAFETY: CreatePopupMenu allocates an HMENU destroyed before returning.
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return None;
    }
    let l_focus = to_wide_null("Start 25m focus session");
    let l_end_focus = to_wide_null("End focus session");
    let l_pause = to_wide_null("Pause capture 15m");
    let l_resume = to_wide_null("Resume capture");
    let l_priv = to_wide_null("Hide/show wallpaper (privacy)");
    let l_quit = to_wide_null("Quit LifeOS");

    unsafe {
        AppendMenuW(menu, MF_STRING, CMD_TRAY_START_FOCUS_25, l_focus.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_TRAY_END_FOCUS, l_end_focus.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_TRAY_PAUSE_15, l_pause.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_TRAY_RESUME, l_resume.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_TRAY_TOGGLE_PRIVACY, l_priv.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_TRAY_QUIT, l_quit.as_ptr());
    }

    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
    }
    // SAFETY: TPM_RETURNCMD returns selected menu ID synchronously.
    const TPM_RETURNCMD: u32 = 0x0100;
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        )
    };
    // Per Win32 Shell_NotifyIcon popup menu guidance, post WM_NULL so clicking outside dismisses cleanly.
    unsafe {
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }

    match cmd as usize {
        CMD_TRAY_START_FOCUS_25 => Some(TrayAction::StartFocus25m),
        CMD_TRAY_END_FOCUS => Some(TrayAction::EndFocus),
        CMD_TRAY_PAUSE_15 => Some(TrayAction::Pause15m),
        CMD_TRAY_RESUME => Some(TrayAction::Resume),
        CMD_TRAY_TOGGLE_PRIVACY => Some(TrayAction::TogglePrivacy),
        CMD_TRAY_QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = 1;
            // SAFETY: Removes tray icon registered for this HWND.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        }
    }
}
