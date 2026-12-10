#![cfg(windows)]

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};

use crate::model::{Monitor, WallpaperAdapter};

const CLSID_DESKTOP_WALLPAPER: GUID = GUID::from_u128(0xC2CF3110_460E_4FC1_B9D0_8A1C0C9CC4BD);
const IID_DESKTOP_WALLPAPER: GUID = GUID::from_u128(0xB92B56A9_8B55_414F_9A8A_5A3C044F9208);

#[repr(C)]
struct IDesktopWallpaperVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    set_wallpaper: unsafe extern "system" fn(*mut c_void, PCWSTR, PCWSTR) -> HRESULT,
    get_wallpaper: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut PWSTR) -> HRESULT,
    get_monitor_device_path_at: unsafe extern "system" fn(*mut c_void, u32, *mut PWSTR) -> HRESULT,
    get_monitor_device_path_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    get_monitor_rect: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut RECT) -> HRESULT,
}

#[repr(C)]
struct IDesktopWallpaper {
    vtbl: *const IDesktopWallpaperVtbl,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsString::from(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

unsafe fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let out = OsString::from_wide(slice).to_string_lossy().into_owned();
        CoTaskMemFree(ptr.cast());
        out
    }
}

pub struct ComDesktopWallpaper {
    ptr: *mut IDesktopWallpaper,
    co_inited: bool,
}

impl ComDesktopWallpaper {
    pub fn open() -> Result<Self, String> {
        // SAFETY: STA COM init on caller thread; paired with CoUninitialize on Drop if S_OK/S_FALSE.
        let hr_init = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        let co_inited = hr_init >= 0;
        let mut raw: *mut c_void = null_mut();
        // SAFETY: Valid CLSID_DesktopWallpaper and IID_DESKTOP_WALLPAPER.
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_DESKTOP_WALLPAPER,
                null_mut(),
                CLSCTX_ALL,
                &IID_DESKTOP_WALLPAPER,
                &mut raw,
            )
        };
        if hr < 0 || raw.is_null() {
            if co_inited {
                unsafe { CoUninitialize() };
            }
            return Err(format!(
                "CoCreateInstance(IDesktopWallpaper) failed: 0x{hr:08x}"
            ));
        }
        Ok(Self {
            ptr: raw.cast(),
            co_inited,
        })
    }

    pub fn enumerate_monitors(&self) -> Result<Vec<(String, Monitor)>, String> {
        let mut count: u32 = 0;
        // SAFETY: COM vtable slot 6 = GetMonitorDevicePathCount.
        let hr = unsafe {
            ((*(*self.ptr).vtbl).get_monitor_device_path_count)(self.ptr.cast(), &mut count)
        };
        if hr < 0 {
            return Err(format!("GetMonitorDevicePathCount failed: 0x{hr:08x}"));
        }

        let work_areas = query_display_work_areas();
        let mut out = Vec::new();
        for i in 0..count {
            let mut id_ptr: PWSTR = null_mut();
            // SAFETY: COM vtable slot 5 = GetMonitorDevicePathAt.
            let hr = unsafe {
                ((*(*self.ptr).vtbl).get_monitor_device_path_at)(self.ptr.cast(), i, &mut id_ptr)
            };
            if hr < 0 || id_ptr.is_null() {
                continue;
            }
            let id = unsafe { pwstr_to_string_and_free(id_ptr) };
            let wide_id = to_wide_null(&id);
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: COM vtable slot 7 = GetMonitorRECT.
            let hr_r = unsafe {
                ((*(*self.ptr).vtbl).get_monitor_rect)(self.ptr.cast(), wide_id.as_ptr(), &mut rect)
            };
            if hr_r < 0 {
                continue;
            }
            let width = (rect.right - rect.left).max(1);
            let height = (rect.bottom - rect.top).max(1);
            let work_local = work_areas
                .iter()
                .find(|(mon_rc, _)| {
                    mon_rc.left == rect.left
                        && mon_rc.top == rect.top
                        && mon_rc.right == rect.right
                        && mon_rc.bottom == rect.bottom
                })
                .map(|(_, work)| {
                    (
                        (work.left - rect.left).clamp(0, width),
                        (work.top - rect.top).clamp(0, height),
                        (work.right - rect.left).clamp(0, width),
                        (work.bottom - rect.top).clamp(0, height),
                    )
                })
                .unwrap_or((0, 0, width, (height - 40).max(1)));

            out.push((
                id,
                Monitor {
                    width,
                    height,
                    work: work_local,
                    icon_fraction: 0.25,
                    icon_side: "left".to_string(),
                },
            ));
        }
        Ok(out)
    }
}

impl WallpaperAdapter for ComDesktopWallpaper {
    fn get_wallpaper(&self, monitor: &str) -> Option<String> {
        let wide_id = to_wide_null(monitor);
        let mut path_ptr: PWSTR = null_mut();
        // SAFETY: COM vtable slot 4 = GetWallpaper.
        let hr = unsafe {
            ((*(*self.ptr).vtbl).get_wallpaper)(self.ptr.cast(), wide_id.as_ptr(), &mut path_ptr)
        };
        if hr < 0 {
            return None;
        }
        Some(unsafe { pwstr_to_string_and_free(path_ptr) })
    }

    fn set_wallpaper(&mut self, monitor: &str, path: &str) -> bool {
        let wide_id = to_wide_null(monitor);
        let wide_path = to_wide_null(path);
        // SAFETY: COM vtable slot 3 = SetWallpaper.
        let hr = unsafe {
            ((*(*self.ptr).vtbl).set_wallpaper)(
                self.ptr.cast(),
                wide_id.as_ptr(),
                wide_path.as_ptr(),
            )
        };
        hr >= 0
    }
}

impl Drop for ComDesktopWallpaper {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: COM vtable slot 2 = Release.
            unsafe { ((*(*self.ptr).vtbl).release)(self.ptr.cast()) };
        }
        if self.co_inited {
            // SAFETY: Matched CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

unsafe extern "system" fn enum_mon_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: lparam points to live Vec<(RECT, RECT)> on caller's stack.
    let list = unsafe { &mut *(lparam as *mut Vec<(RECT, RECT)>) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rcWork: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        dwFlags: 0,
    };
    if unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
        list.push((info.rcMonitor, info.rcWork));
    }
    1
}

fn query_display_work_areas() -> Vec<(RECT, RECT)> {
    let mut list: Vec<(RECT, RECT)> = Vec::new();
    // SAFETY: EnumDisplayMonitors invokes callback synchronously before returning.
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_mon_cb),
            (&mut list as *mut Vec<(RECT, RECT)>) as LPARAM,
        );
    }
    list
}

pub fn is_fullscreen_suppressed() -> bool {
    let mut state = 0i32;
    // SAFETY: SHQueryUserNotificationState writes into valid i32 out pointer.
    let hr = unsafe { SHQueryUserNotificationState(&mut state) };
    if hr < 0 {
        return false;
    }
    matches!(
        state,
        QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
    )
}
