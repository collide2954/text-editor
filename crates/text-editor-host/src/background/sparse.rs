//! Files on Windows that need disk space only for the parts with content.
//!
//! This is the only module with unsafe code, because Windows has no safe function for this step.

use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::FSCTL_SET_SPARSE;

/// Lets a file have parts without content. Without it, Windows fills everything before a new part
/// with zeros, which takes minutes in a large file.
#[expect(unsafe_code, reason = "Windows has no safe function for this step")]
pub fn allow_gaps(file: &File) -> io::Result<()> {
    let handle = HANDLE(file.as_raw_handle());
    let mut count = 0;
    // SAFETY: `file` keeps the handle open during the call. The control code needs no buffers, and
    // `count` lives until the call returns, because the handle is not for overlapped work.
    unsafe {
        DeviceIoControl(handle, FSCTL_SET_SPARSE, None, 0, None, 0, Some(&raw mut count), None)
    }?;
    Ok(())
}
