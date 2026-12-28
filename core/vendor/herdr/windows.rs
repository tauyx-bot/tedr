// Modified for tedr: extracted only the Windows exec group and job handling.
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::{ChildExt, CommandExt};
use std::ptr::null;
use std::sync::Arc;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::*;
pub fn exec_group(cmd: &mut std::process::Command) {
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
}

#[derive(Clone)]
pub struct ExecGroup(Arc<OwnedHandle>);

impl ExecGroup {
    /// Puts the suspended child in a new job, then lets it run. An error
    /// leaves it suspended, for the caller to end.
    pub fn new(child: &std::process::Child) -> io::Result<(ExecGroup, u128)> {
        let process = child.as_raw_handle();
        let start = std::time::Instant::now();
        let job = unsafe { join_job(process as HANDLE) }.ok_or_else(io::Error::last_os_error)?;
        let job_us = start.elapsed().as_micros();
        Ok((Self::resume(child, job)?, job_us))
    }
    fn resume(child: &std::process::Child, job: OwnedHandle) -> io::Result<Self> {
        // Rust 1.100 exposes the actual primary handle. Never enumerate unrelated threads.
        if unsafe { ResumeThread(child.main_thread_handle().as_raw_handle() as HANDLE) } == u32::MAX
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Arc::new(job)))
    }

    pub fn end(&self) {
        unsafe { TerminateJobObject(self.0.as_raw_handle() as HANDLE, 1) };
    }

    pub fn kill(&self) {
        self.end();
    }
}

unsafe fn join_job(process: HANDLE) -> Option<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(job as RawHandle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        (set != 0 && AssignProcessToJobObject(job.as_raw_handle() as HANDLE, process) != 0)
            .then_some(job)
    }
}
