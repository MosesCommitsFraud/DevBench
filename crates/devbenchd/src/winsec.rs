//! Windows: a security descriptor that lets only the current user open the daemon's pipe.
//! Without it a named pipe also grants read access to everyone on the machine.

use std::ffi::c_void;
use std::ptr::null_mut;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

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
    // SAFETY: plain Win32 calls; every buffer is sized as the API asks and freed below.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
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
