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

pub use autostart::AutostartEntry;
