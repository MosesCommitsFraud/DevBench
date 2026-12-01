//! A Windows job object that holds a child process (the server, the desktop host) and everything
//! it starts, so the whole tree ends with the app, even when the app itself is killed.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

pub struct Job(HANDLE);

// The handle is only passed to thread-safe kernel calls.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    pub fn new() -> Self {
        // SAFETY: plain Win32 calls on a handle this struct owns; a null handle is checked before use.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !handle.is_null() {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
            Self(handle)
        }
    }

    pub fn assign(&self, process: *mut c_void) {
        if self.0.is_null() {
            return;
        }
        // SAFETY: `process` is the live handle of a child this app just spawned.
        if unsafe { AssignProcessToJobObject(self.0, process as HANDLE) } == 0 {
            eprintln!("[desktop] Could not tie a child process's lifetime to the app.");
        }
    }

    /// Ends every process in the job.
    pub fn terminate(&self) {
        if !self.0.is_null() {
            // SAFETY: the job handle stays open for the lifetime of this struct.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: closing the last handle kills the job's processes (KILL_ON_JOB_CLOSE).
            unsafe { CloseHandle(self.0) };
        }
    }
}
