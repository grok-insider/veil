//! Having the programs Veil runs end with it.

use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::ptr::null;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// Have `child` end when Veil does, however that comes about.
pub(crate) fn end_with_veil(child: &Child) {
    /// Everything in it ends when its last handle is closed, which the system does for whoever
    /// ends without doing it.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the job is new and never closed, and the size is that of the structure passed.
        unsafe {
            let job = CreateJobObjectW(null(), null());
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            );
            job as usize
        }
    });
    // SAFETY: both handles are open, and nothing happens when the job could not be made.
    unsafe { AssignProcessToJobObject(job as HANDLE, child.as_raw_handle()) };
}
