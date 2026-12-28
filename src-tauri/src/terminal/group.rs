//! Give an interactive shell its own lifetime. On Windows this also covers
//! descendants after a terminal closes or the application exits unexpectedly.
use crate::error::ResultOf;
#[cfg(windows)]
pub use crate::platform::process::Guard as Group;
use portable_pty::Child;
#[cfg(windows)]
pub fn attach(child: &dyn Child) -> ResultOf<Group> {
    let handle = child
        .as_raw_handle()
        .ok_or_else(|| crate::error::AppError::Worker("Shell process has no handle.".into()))?;
    crate::platform::process::attach(handle)
}
#[cfg(unix)]
pub struct Group(i32);

#[cfg(unix)]
pub fn attach(child: &dyn Child) -> ResultOf<Group> {
    let id = child
        .process_id()
        .and_then(|v| i32::try_from(v).ok())
        .filter(|v| *v > 1)
        .ok_or_else(|| crate::error::AppError::Worker("Shell process has no ID.".into()))?;
    Ok(Group(id))
}
#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: portable-pty starts the process in a new session. A negative
        // process ID targets only the process group led by this shell.
        unsafe {
            libc::kill(-self.0, libc::SIGHUP);
        }
    }
}
