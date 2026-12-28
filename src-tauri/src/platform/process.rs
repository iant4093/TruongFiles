//! Windows kill-on-close lifetime for shells and private sidecars.
use crate::error::{AppError, ResultOf};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
pub struct Guard(#[allow(dead_code)] OwnedHandle);

pub fn attach(process: std::os::windows::io::RawHandle) -> ResultOf<Guard> {
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
    let error = |e: windows::core::Error| AppError::Worker(e.to_string());
    // SAFETY: CreateJobObjectW returns a new owned kernel handle. It is closed
    // exactly once by OwnedHandle. The child owns its live process handle and
    // the limit structure stays in scope through the synchronous Win32 calls.
    unsafe {
        let handle = CreateJobObjectW(None, None).map_err(error)?;
        let owned = OwnedHandle::from_raw_handle(handle.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
        .map_err(error)?;
        AssignProcessToJobObject(handle, HANDLE(process)).map_err(error)?;
        Ok(Guard(owned))
    }
}
