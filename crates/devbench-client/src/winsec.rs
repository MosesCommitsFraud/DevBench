//! Windows: who may open the daemon's pipe, and who is behind a pipe.
//!
//! - [`UserOnly`] is the security descriptor the daemon creates its pipe with: one entry, full
//!   access for the current user. Without it a named pipe also grants read access to everyone
//!   on the machine.
//! - [`pipe_server_is_current_user`] is the client's check that the process behind a pipe runs
//!   as the same user, so another user cannot squat the pipe's name and listen in.
//! - [`stop_devbenchd`] ends an outdated devbenchd that no longer understands the app.

use std::ffi::c_void;
use std::ptr::null_mut;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

pub struct UserOnly {
    attributes: Box<SECURITY_ATTRIBUTES>,
}

// SAFETY: the descriptor is created once, never changed and only read by the system.
unsafe impl Send for UserOnly {}
unsafe impl Sync for UserOnly {}

impl UserOnly {
    pub fn new() -> Result<UserOnly> {
        let sid = current_user_sid()?;
        // Protected DACL with a single entry: full access for this user, nobody else.
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})").encode_utf16().chain([0]).collect();
        let mut descriptor: *mut c_void = null_mut();
        // SAFETY: `sddl` is a NUL-terminated wide string; `descriptor` receives a LocalAlloc'd
        // descriptor that is kept for the life of the process.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            bail!("building the pipe's access list: {}", std::io::Error::last_os_error());
        }
        Ok(UserOnly {
            attributes: Box::new(SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            }),
        })
    }

    pub fn as_ptr(&self) -> *mut c_void {
        &*self.attributes as *const SECURITY_ATTRIBUTES as *mut c_void
    }
}

/// The current user's SID as a string, e.g. `S-1-5-21-…`.
pub fn current_user_sid() -> Result<String> {
    // SAFETY: the pseudo handle of the current process needs no closing.
    unsafe { process_user_sid(GetCurrentProcess()) }
}

/// Whether the process that created the pipe behind `pipe` runs as the current user.
pub fn pipe_server_is_current_user(pipe: &impl std::os::windows::io::AsRawHandle) -> Result<bool> {
    let pid = pipe_server_pid(pipe)?;
    // SAFETY: the process handle opened here is closed before returning.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            // A process of another user that this user may not even inspect.
            return Ok(false);
        }
        let sid = process_user_sid(process);
        CloseHandle(process);
        Ok(sid? == current_user_sid()?)
    }
}

/// The process id of the program that created the pipe behind `pipe`.
pub fn pipe_server_pid(pipe: &impl std::os::windows::io::AsRawHandle) -> Result<u32> {
    let mut pid = 0u32;
    // SAFETY: `pipe` is an open pipe owned by the caller.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        bail!("asking who is behind the pipe: {}", std::io::Error::last_os_error());
    }
    Ok(pid)
}

/// Ends process `pid` and waits up to `wait` for it to be gone. Refuses a program whose file
/// name does not start with `devbenchd`, so a wrong id never ends something else.
pub fn stop_devbenchd(pid: u32, wait: std::time::Duration) -> Result<()> {
    // SAFETY: plain Win32 calls on a handle opened and closed here; the name buffer is sized
    // as the API asks.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            bail!("opening devbenchd (process {pid}): {}", std::io::Error::last_os_error());
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let file =
            std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !named || !file.starts_with("devbenchd") {
            CloseHandle(process);
            bail!("process {pid} is not devbenchd ({path}); not ending it");
        }
        let ended = TerminateProcess(process, 1) != 0;
        let error = std::io::Error::last_os_error();
        let waited = WaitForSingleObject(process, wait.as_millis().try_into().unwrap_or(u32::MAX));
        CloseHandle(process);
        if waited != WAIT_OBJECT_0 {
            if ended {
                bail!("devbenchd (process {pid}) did not end within {} s", wait.as_secs());
            }
            bail!("ending devbenchd (process {pid}): {error}");
        }
        Ok(())
    }
}

/// The SID of the user a process runs as.
///
/// # Safety
/// `process` must be a valid process handle with query access.
unsafe fn process_user_sid(process: HANDLE) -> Result<String> {
    // SAFETY: plain Win32 calls; every buffer is sized as the API asks and freed below.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            bail!("reading the process token: {}", std::io::Error::last_os_error());
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len);
        // u64 for the alignment TOKEN_USER needs.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            bail!("reading the token's user: {}", std::io::Error::last_os_error());
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut wide: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut wide) == 0 {
            bail!("formatting the user's SID: {}", std::io::Error::last_os_error());
        }
        let n = (0..).take_while(|&i| *wide.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(wide, n));
        LocalFree(wide.cast());
        Ok(sid)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_users_sid() {
        let sid = super::current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
        assert!(super::UserOnly::new().is_ok());
    }
}
