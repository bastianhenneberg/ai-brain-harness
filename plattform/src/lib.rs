//! What the harness and the tray need to know about the platform, in one place.
//!
//! ## Why this crate exists
//!
//! The tray carried the three "start at login" mechanisms (XDG `.desktop`,
//! `LaunchAgent`, Windows Run key), and then the harness got a service that
//! needed the same. A copy would have drifted at exactly the dangerous spot:
//! the two differ only in label, file name and arguments — details you adjust
//! while copying — while a later fix to the Run key lands in one copy only.
//!
//! The second case followed: the setup assistant opens a browser for the
//! login, and the tray already had a platform switch for that (for the log).
//! That would have been the third copy of platform logic.
//!
//! ## What belongs here
//!
//! Not "everything platform-dependent", but: **what more than one program
//! needs and what differs per platform.** A switch only the harness needs
//! belongs in the harness, next to its caller, where it does not have to be
//! read across a crate boundary.

#[allow(
    unsafe_code,
    reason = "getuid(2) through FFI, documented at each block"
)]
pub mod autostart;
pub mod open;
#[allow(
    unsafe_code,
    reason = "proc_pidpath(3) on macOS, OpenProcess & co. on Windows, documented at each block"
)]
pub mod process;
pub mod relay;

pub use autostart::AutostartEntry;

/// Seconds since the Unix epoch.
///
/// Never negative: a clock that stands before 1970 gives 0. Signed because
/// most callers subtract or compare with stored signed stamps; a caller that
/// keeps `u64` stamps takes `unsigned_abs()`, which is lossless here.
#[must_use]
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The user's home folder: `HOME`, else `USERPROFILE` (Windows).
///
/// # Errors
///
/// When neither variable is set.
pub fn home_dir() -> Result<std::path::PathBuf, String> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "Neither HOME nor USERPROFILE is set.".to_string())
}
