use std::io::{Read, Write};

use lifeos_contracts::{Envelope, MAX_FRAME_BYTES, PROTOCOL_VERSION};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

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
mod win_pipe {
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use lifeos_contracts::{Request, Response};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
    };

    use super::*;

    const MAX_PIPE_INSTANCES: u32 = 4;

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
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            PIPE_ACCESS_DUPLEX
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
                5_000,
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
            let pipe_name = pipe_name_for_sid(sid);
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

                        // SAFETY: handle is a valid named pipe server handle.
                        let connected = unsafe { ConnectNamedPipe(handle, null_mut()) } != 0
                            || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;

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
                                // SAFETY: raw_handle is an owned connected pipe HANDLE.
                                let mut stream =
                                    unsafe { File::from_raw_handle(raw_handle as RawHandle) };
                                if let Ok(req_env) = read_frame::<_, Request>(&mut stream) {
                                    let resp_body = handler_c(&req_env.body);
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
        let pipe_name = pipe_name_for_sid(sid);
        let pipe_wide = to_wide_null(&pipe_name);
        let deadline = Instant::now() + Duration::from_secs(2);

        let mut file = loop {
            match OpenOptions::new().read(true).write(true).open(&pipe_name) {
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

        let env = Envelope::new(1, req);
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
        let req = Envelope::new(7, Request::Status);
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
}
