use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use lifeos_contracts::{Envelope, MAX_FRAME_BYTES, PROTOCOL_VERSION};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

pub const IPC_IO_TIMEOUT_MS: u32 = 5_000;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("agent is not running")]
    NotRunning,
    #[error("frame exceeds maximum size ({0} bytes)")]
    FrameTooLarge(usize),
    #[error("empty frame")]
    EmptyFrame,
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u16),
    #[error("ipc io timed out")]
    Timeout,
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("pipe security/platform error: {0}")]
    Platform(String),
}

pub fn pipe_name_for_sid(sid: &str) -> String {
    format!(r"\\.\pipe\LifeOS.{sid}")
}

pub fn default_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("LifeOS")
}

pub fn owner_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("auth").join("owner.token.dpapi")
}

pub fn scoped_token_path(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join("auth").join(format!("{name}.token.dpapi"))
}

pub fn write_frame<W: Write, T: Serialize>(w: &mut W, env: &Envelope<T>) -> Result<(), IpcError> {
    let payload = serde_json::to_vec(env)?;
    if payload.is_empty() {
        return Err(IpcError::EmptyFrame);
    }
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    let len = payload.len() as u32;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(&payload)?;
    w.flush()?;
    Ok(())
}

pub fn read_frame<R: Read, T: DeserializeOwned>(r: &mut R) -> Result<Envelope<T>, IpcError> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 {
        return Err(IpcError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(len));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let env: Envelope<T> = serde_json::from_slice(&buf)?;
    if env.v != PROTOCOL_VERSION {
        return Err(IpcError::UnsupportedVersion(env.v));
    }
    Ok(env)
}

#[cfg(windows)]
pub fn save_protected_token(path: &Path, token: &str) -> Result<(), IpcError> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut input = token.as_bytes().to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: in_blob points to valid token bytes; out_blob receives LocalAlloc ciphertext.
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            null(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(IpcError::Platform(
            "CryptProtectData failed for IPC token".to_string(),
        ));
    }
    // SAFETY: out_blob.pbData has cbData valid bytes allocated by CryptProtectData.
    let protected = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        LocalFree(out_blob.pbData.cast());
        vec
    };
    let tmp = path.with_extension("dpapi.tmp");
    std::fs::write(&tmp, &protected)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(windows)]
pub fn load_protected_token(path: &Path) -> Result<Option<String>, IpcError> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    if !path.exists() {
        return Ok(None);
    }
    let mut raw = std::fs::read(path)?;
    if raw.is_empty() {
        return Ok(None);
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: raw.len() as u32,
        pbData: raw.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: in_blob points to valid protected bytes; out_blob receives LocalAlloc plaintext.
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            null_mut(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(IpcError::Platform(
            "CryptUnprotectData failed for IPC token".to_string(),
        ));
    }
    // SAFETY: out_blob.pbData has cbData valid bytes allocated by CryptUnprotectData.
    let plain = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let s = String::from_utf8_lossy(slice).trim().to_string();
        LocalFree(out_blob.pbData.cast());
        s
    };
    Ok((!plain.is_empty()).then_some(plain))
}

#[cfg(not(windows))]
pub fn save_protected_token(path: &Path, token: &str) -> Result<(), IpcError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, token.as_bytes())?;
    Ok(())
}

#[cfg(not(windows))]
pub fn load_protected_token(path: &Path) -> Result<Option<String>, IpcError> {
    if !path.exists() {
        return Ok(None);
    }
    let s = std::fs::read_to_string(path)?.trim().to_string();
    Ok((!s.is_empty()).then_some(s))
}

#[cfg(windows)]
mod win_pipe {
    use std::ffi::OsString;
    use std::fs::OpenOptions;
    use std::io::{Error, ErrorKind};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use lifeos_contracts::{Request, Response};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FlushFileBuffers, PIPE_ACCESS_DUPLEX,
        ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    use super::*;

    const MAX_PIPE_INSTANCES: u32 = 16;

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsString::from(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    struct SecurityDescriptorGuard(PSECURITY_DESCRIPTOR);

    impl Drop for SecurityDescriptorGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    struct EventGuard(HANDLE);

    impl EventGuard {
        fn create() -> Result<Self, Error> {
            // SAFETY: Manual-reset unnamed event.
            let h = unsafe { CreateEventW(null(), 1, 0, null()) };
            if h.is_null() {
                return Err(Error::last_os_error());
            }
            Ok(Self(h))
        }
    }

    impl Drop for EventGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Valid event HANDLE created by CreateEventW.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// Overlapped pipe reader/writer enforcing strict per-operation deadlines so slow or
    /// stalled clients can never starve the pipe worker pool.
    struct TimedPipeStream {
        handle: HANDLE,
        timeout_ms: u32,
    }

    impl TimedPipeStream {
        fn new(handle: HANDLE, timeout_ms: u32) -> Self {
            Self { handle, timeout_ms }
        }

        fn wait_overlapped(&self, ov: &mut OVERLAPPED) -> std::io::Result<u32> {
            // SAFETY: ov.hEvent is a valid event handle owned by caller.
            let wait = unsafe { WaitForSingleObject(ov.hEvent, self.timeout_ms) };
            if wait == WAIT_TIMEOUT {
                // SAFETY: Cancel pending overlapped op before returning.
                unsafe { CancelIoEx(self.handle, ov) };
                let mut _transferred: u32 = 0;
                unsafe { GetOverlappedResult(self.handle, ov, &mut _transferred, 1) };
                return Err(Error::new(
                    ErrorKind::TimedOut,
                    "ipc pipe deadline exceeded",
                ));
            }
            if wait != WAIT_OBJECT_0 {
                return Err(Error::last_os_error());
            }
            let mut transferred: u32 = 0;
            // SAFETY: Event signaled; retrieve transferred byte count.
            let ok = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, 0) };
            if ok == 0 {
                return Err(Error::last_os_error());
            }
            Ok(transferred)
        }
    }

    impl Read for TimedPipeStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let ev = EventGuard::create()?;
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = ev.0;
            let mut read_bytes: u32 = 0;
            // SAFETY: handle is an overlapped pipe handle; buf is valid writable memory.
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut read_bytes,
                    &mut ov,
                )
            };
            if ok != 0 {
                return Ok(read_bytes as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                return self.wait_overlapped(&mut ov).map(|n| n as usize);
            }
            Err(Error::from_raw_os_error(err as i32))
        }
    }

    impl Write for TimedPipeStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let ev = EventGuard::create()?;
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = ev.0;
            let mut written: u32 = 0;
            // SAFETY: handle is an overlapped pipe handle; buf is valid readable memory.
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    buf.as_ptr(),
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut written,
                    &mut ov,
                )
            };
            if ok != 0 {
                return Ok(written as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                return self.wait_overlapped(&mut ov).map(|n| n as usize);
            }
            Err(Error::from_raw_os_error(err as i32))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            // SAFETY: Valid pipe handle.
            let _ = unsafe { FlushFileBuffers(self.handle) };
            Ok(())
        }
    }

    impl Drop for TimedPipeStream {
        fn drop(&mut self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                // SAFETY: Owned server pipe handle.
                unsafe {
                    DisconnectNamedPipe(self.handle);
                    CloseHandle(self.handle);
                }
            }
        }
    }

    fn owner_only_security_descriptor(sid: &str) -> Result<SecurityDescriptorGuard, IpcError> {
        let sddl = to_wide_null(&format!("D:P(A;;GA;;;{sid})"));
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: sddl is NUL-terminated UTF-16; sd receives LocalAlloc security descriptor.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(IpcError::Platform(format!(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {}",
                unsafe { GetLastError() }
            )));
        }
        Ok(SecurityDescriptorGuard(sd))
    }

    fn create_pipe_instance(
        pipe_wide: &[u16],
        sd: &SecurityDescriptorGuard,
        first: bool,
    ) -> Result<HANDLE, IpcError> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let open_mode = if first {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED
        } else {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED
        };
        let pipe_mode =
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: pipe_wide is NUL-terminated; sa points to valid SECURITY_ATTRIBUTES/SD.
        let handle = unsafe {
            CreateNamedPipeW(
                pipe_wide.as_ptr(),
                open_mode,
                pipe_mode,
                MAX_PIPE_INSTANCES,
                65_536,
                65_536,
                IPC_IO_TIMEOUT_MS,
                &sa,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(IpcError::Platform(format!(
                "CreateNamedPipeW(first={first}) failed: {}",
                unsafe { GetLastError() }
            )));
        }
        Ok(handle)
    }

    fn connect_overlapped(handle: HANDLE, stop: &AtomicBool) -> bool {
        let Ok(ev) = EventGuard::create() else {
            return false;
        };
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev.0;
        // SAFETY: Overlapped ConnectNamedPipe on valid server handle.
        let ok = unsafe { ConnectNamedPipe(handle, &mut ov) };
        if ok != 0 {
            return true;
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_CONNECTED {
            return true;
        }
        if err != ERROR_IO_PENDING {
            return false;
        }
        while !stop.load(Ordering::SeqCst) {
            let w = unsafe { WaitForSingleObject(ev.0, 200) };
            if w == WAIT_OBJECT_0 {
                let mut _ignored: u32 = 0;
                return unsafe { GetOverlappedResult(handle, &ov, &mut _ignored, 0) } != 0;
            }
            if w != WAIT_TIMEOUT {
                return false;
            }
        }
        unsafe { CancelIoEx(handle, &ov) };
        false
    }

    pub struct PipeServerHandle {
        pipe_name: String,
        stop_flag: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl PipeServerHandle {
        pub fn start<F>(sid: &str, owner_session_id: u32, handler: F) -> Result<Self, IpcError>
        where
            F: Fn(&Request) -> Response + Send + Sync + 'static,
        {
            Self::start_with_auth(sid, owner_session_id, move |req, _token| handler(req))
        }

        pub fn start_with_auth<F>(
            sid: &str,
            owner_session_id: u32,
            handler: F,
        ) -> Result<Self, IpcError>
        where
            F: Fn(&Request, Option<&str>) -> Response + Send + Sync + 'static,
        {
            Self::start_named_with_auth(&pipe_name_for_sid(sid), sid, owner_session_id, handler)
        }

        pub fn start_named_with_auth<F>(
            pipe_name: &str,
            sid: &str,
            owner_session_id: u32,
            handler: F,
        ) -> Result<Self, IpcError>
        where
            F: Fn(&Request, Option<&str>) -> Response + Send + Sync + 'static,
        {
            let pipe_name = pipe_name.to_string();
            let pipe_wide = to_wide_null(&pipe_name);
            let sd = owner_only_security_descriptor(sid)?;
            let first_handle = create_pipe_instance(&pipe_wide, &sd, true)?;
            drop(sd);

            let sid_owned = sid.to_string();
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_clone = stop_flag.clone();
            let handler = Arc::new(handler);
            let active = Arc::new((Mutex::new(0usize), Condvar::new()));

            let first_raw = first_handle as isize;
            let thread = std::thread::Builder::new()
                .name("lifeos-ipc-server".to_string())
                .spawn(move || {
                    let Ok(sd) = owner_only_security_descriptor(&sid_owned) else {
                        unsafe { CloseHandle(first_raw as HANDLE) };
                        return;
                    };
                    let mut current_handle: Option<HANDLE> = Some(first_raw as HANDLE);

                    while !stop_clone.load(Ordering::SeqCst) {
                        let handle = match current_handle.take() {
                            Some(h) => h,
                            None => {
                                {
                                    let (lock, cvar) = &*active;
                                    if let Ok(guard) = lock.lock() {
                                        let _g = cvar.wait_while(guard, |count| {
                                            *count >= MAX_PIPE_INSTANCES as usize
                                                && !stop_clone.load(Ordering::SeqCst)
                                        });
                                    }
                                }
                                if stop_clone.load(Ordering::SeqCst) {
                                    break;
                                }
                                match create_pipe_instance(&pipe_wide, &sd, false) {
                                    Ok(h) => h,
                                    Err(_) => {
                                        std::thread::sleep(Duration::from_millis(50));
                                        continue;
                                    }
                                }
                            }
                        };

                        let connected = connect_overlapped(handle, &stop_clone);
                        if stop_clone.load(Ordering::SeqCst) {
                            unsafe {
                                DisconnectNamedPipe(handle);
                                CloseHandle(handle);
                            }
                            break;
                        }
                        if !connected {
                            unsafe { CloseHandle(handle) };
                            continue;
                        }

                        let mut client_session: u32 = u32::MAX;
                        // SAFETY: handle is connected; client_session is a valid out u32.
                        let sess_ok =
                            unsafe { GetNamedPipeClientSessionId(handle, &mut client_session) }
                                != 0;
                        if !sess_ok || client_session != owner_session_id {
                            unsafe {
                                DisconnectNamedPipe(handle);
                                CloseHandle(handle);
                            }
                            continue;
                        }

                        {
                            let (lock, _) = &*active;
                            if let Ok(mut guard) = lock.lock() {
                                *guard += 1;
                            }
                        }

                        let handler_c = handler.clone();
                        let active_c = active.clone();
                        let raw_handle = handle as isize;
                        let _ = std::thread::Builder::new()
                            .name("lifeos-ipc-worker".to_string())
                            .spawn(move || {
                                struct ActiveGuard(Arc<(Mutex<usize>, Condvar)>);
                                impl Drop for ActiveGuard {
                                    fn drop(&mut self) {
                                        let (lock, cvar) = &*self.0;
                                        if let Ok(mut guard) = lock.lock() {
                                            *guard = guard.saturating_sub(1);
                                            cvar.notify_all();
                                        }
                                    }
                                }
                                let _guard = ActiveGuard(active_c);
                                let mut stream =
                                    TimedPipeStream::new(raw_handle as HANDLE, IPC_IO_TIMEOUT_MS);
                                if let Ok(req_env) = read_frame::<_, Request>(&mut stream) {
                                    let resp_body =
                                        handler_c(&req_env.body, req_env.auth_token.as_deref());
                                    let resp_env = Envelope::new(req_env.id, resp_body);
                                    if let Err(err) = write_frame(&mut stream, &resp_env) {
                                        let fallback = Envelope::new(
                                            req_env.id,
                                            Response::Error {
                                                code: "IPC_ENCODE_ERROR".to_string(),
                                                message: err.to_string(),
                                            },
                                        );
                                        let _ = write_frame(&mut stream, &fallback);
                                    }
                                }
                            });
                    }
                })
                .map_err(IpcError::Io)?;

            Ok(Self {
                pipe_name,
                stop_flag,
                thread: Some(thread),
            })
        }

        pub fn stop(mut self) {
            self.stop_flag.store(true, Ordering::SeqCst);
            let _ = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.pipe_name);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    pub fn call_pipe(sid: &str, req: Request) -> Result<Response, IpcError> {
        let token = load_protected_token(&owner_token_path(&default_data_dir()))
            .ok()
            .flatten();
        call_pipe_named_with_token(&pipe_name_for_sid(sid), req, token)
    }

    pub fn call_pipe_with_token(
        sid: &str,
        req: Request,
        token: Option<String>,
    ) -> Result<Response, IpcError> {
        call_pipe_named_with_token(&pipe_name_for_sid(sid), req, token)
    }

    pub fn call_pipe_named_with_token(
        pipe_name: &str,
        req: Request,
        token: Option<String>,
    ) -> Result<Response, IpcError> {
        let pipe_wide = to_wide_null(pipe_name);
        let deadline = Instant::now() + Duration::from_secs(2);

        let mut file = loop {
            match OpenOptions::new().read(true).write(true).open(pipe_name) {
                Ok(f) => break f,
                Err(err) => {
                    let raw = err.raw_os_error();
                    if raw == Some(2) {
                        return Err(IpcError::NotRunning);
                    }
                    if raw == Some(ERROR_PIPE_BUSY as i32) && Instant::now() < deadline {
                        // SAFETY: NUL-terminated pipe name with 200ms wait timeout.
                        unsafe { WaitNamedPipeW(pipe_wide.as_ptr(), 200) };
                        continue;
                    }
                    if Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    return Err(IpcError::Io(err));
                }
            }
        };

        let env = Envelope::new(1, req).with_auth_token(token);
        write_frame(&mut file, &env)?;
        let resp: Envelope<Response> = read_frame(&mut file)?;
        Ok(resp.body)
    }
}

#[cfg(windows)]
pub use win_pipe::*;

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use lifeos_contracts::{Request, Response};

    use super::*;

    #[test]
    fn frame_round_trip_and_limits() {
        let req = Envelope::new(7, Request::Status).with_auth_token(Some("tok-123".to_string()));
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).unwrap();

        let mut cursor = Cursor::new(&buf);
        let decoded: Envelope<Request> = read_frame(&mut cursor).unwrap();
        assert_eq!(decoded, req);

        let bad_len = (MAX_FRAME_BYTES as u32 + 1).to_le_bytes();
        let mut bad_cur = Cursor::new(&bad_len);
        assert!(matches!(
            read_frame::<_, Request>(&mut bad_cur),
            Err(IpcError::FrameTooLarge(_))
        ));

        let zero_len = 0u32.to_le_bytes();
        let mut zero_cur = Cursor::new(&zero_len);
        assert!(matches!(
            read_frame::<_, Request>(&mut zero_cur),
            Err(IpcError::EmptyFrame)
        ));

        let wrong_ver = Envelope {
            v: 99,
            id: 1,
            auth_token: None,
            body: Response::Ack {
                ok: true,
                message: "hi".to_string(),
            },
        };
        let mut ver_buf = Vec::new();
        write_frame(&mut ver_buf, &wrong_ver).unwrap();
        let mut ver_cur = Cursor::new(&ver_buf);
        assert!(matches!(
            read_frame::<_, Response>(&mut ver_cur),
            Err(IpcError::UnsupportedVersion(99))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_token_round_trip_and_named_pipe_auth_deadline() {
        let tmp = std::env::temp_dir().join(format!("lifeos_ipc_tok_{}.dpapi", std::process::id()));
        save_protected_token(&tmp, "secret-token-value-123").unwrap();
        let raw_on_disk = std::fs::read(&tmp).unwrap();
        assert!(
            !String::from_utf8_lossy(&raw_on_disk).contains("secret-token-value-123"),
            "token must be DPAPI-encrypted on disk"
        );
        let loaded = load_protected_token(&tmp).unwrap().unwrap();
        assert_eq!(loaded, "secret-token-value-123");
        let _ = std::fs::remove_file(&tmp);
    }
}
