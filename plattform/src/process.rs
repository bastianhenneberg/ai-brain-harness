//! Is a PID a living relay? Asked without starting a process.
//!
//! The tray asks this every two seconds. A `ps` or `tasklist` per question
//! would be a process start per tick, all day, so each platform asks its own
//! kernel instead:
//!
//! | platform | how |
//! |---|---|
//! | Linux | `readlink /proc/<pid>/exe` |
//! | macOS | `proc_pidpath(3)` from libSystem |
//! | Windows | `OpenProcess` + `GetExitCodeProcess` + `QueryFullProcessImageNameW` |
//! | other Unix | `ps -p <pid> -o comm=` (the old way; it starts a process) |
//!
//! "Alive" alone is not enough: after a reboot or crash the PID file holds a
//! number that a foreign process carries by now, and `leitung aus` would send
//! it SIGTERM. So every way asks for the program behind the number.

/// The relay's program name, also after an update, when Linux appends
/// " (deleted)" to the replaced file's name, and with `.exe` on Windows.
pub fn is_harness_name(name: &str) -> bool {
    name.starts_with("ai-brain-harness")
}

/// The last component of a path, `/` or `\` separated.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or("")
}

/// Is `pid` alive, and is it a program of ours (`ai-brain-harness`)?
pub fn harness_alive(pid: u32) -> bool {
    program_path(pid).is_some_and(|p| is_harness_name(file_name(&p)))
}

/// The program behind `pid`, or `None` if there is no such process or we may
/// not see it.
#[cfg(target_os = "linux")]
fn program_path(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
fn program_path(pid: u32) -> Option<String> {
    // PROC_PIDPATHINFO_MAXSIZE in <sys/proc_info.h>.
    const MAX: u32 = 4 * 1024;

    extern "C" {
        // libproc.h: int proc_pidpath(int pid, void *buffer, uint32_t buffersize);
        fn proc_pidpath(pid: i32, buffer: *mut u8, buffersize: u32) -> i32;
    }

    let pid = i32::try_from(pid).ok()?;
    let mut buffer = [0u8; MAX as usize];

    // SAFETY: `buffer` is a live, writable array of exactly `MAX` bytes, and
    // that size is what we pass; proc_pidpath writes at most that many bytes
    // and returns how many, or <= 0 on error (no such process, no access).
    let length = unsafe { proc_pidpath(pid, buffer.as_mut_ptr(), MAX) };

    let length = usize::try_from(length).ok().filter(|l| *l > 0)?;
    Some(String::from_utf8_lossy(&buffer[..length.min(buffer.len())]).into_owned())
}

#[cfg(windows)]
fn program_path(pid: u32) -> Option<String> {
    use std::ffi::c_void;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const MAX: u32 = 32 * 1024;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    // SAFETY: OpenProcess takes plain values and returns a handle or null; a
    // null handle is checked before any use.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }

    let mut code = 0u32;
    let mut name = vec![0u16; MAX as usize];
    let mut size = MAX;

    // SAFETY: `process` is a valid handle opened above with the access both
    // calls need; `code` is a live u32; `name` holds `size` u16s, and the call
    // writes at most that many and stores the length without terminator in
    // `size`. The handle is closed exactly once, after its last use.
    let found = unsafe {
        let alive = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE;
        let named = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut size) != 0;
        CloseHandle(process);
        alive && named
    };

    found.then(|| String::from_utf16_lossy(&name[..(size as usize).min(name.len())]))
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn program_path(pid: u32) -> Option<String> {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|p| !p.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_harness_name("ai-brain-harness"));
        assert!(is_harness_name("ai-brain-harness (deleted)"));
        assert!(is_harness_name("ai-brain-harness.exe"));
        assert!(!is_harness_name("firefox"));
        assert_eq!(
            file_name("/home/x/.local/bin/ai-brain-harness"),
            "ai-brain-harness"
        );
        assert_eq!(
            file_name(r"C:\Users\x\AppData\Local\ai-brain-harness.exe"),
            "ai-brain-harness.exe"
        );
    }

    /// Foreign PID: alive, but not ours. This test process is alive and is no
    /// relay.
    #[test]
    fn foreign_pid_is_not_a_relay() {
        assert!(
            program_path(std::process::id()).is_some(),
            "we can see ourselves"
        );
        assert!(!harness_alive(std::process::id()));
    }

    /// Alive, then dead: a copy of `sleep` named like the harness.
    #[cfg(unix)]
    #[test]
    fn own_program_alive_then_dead() {
        let dir =
            std::env::temp_dir().join(format!("ai-brain-plattform-alive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("ai-brain-harness");
        let sleep = ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .expect("sleep exists");
        std::fs::copy(sleep, &program).unwrap();

        let mut child = std::process::Command::new(&program)
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();

        assert!(harness_alive(pid), "a living ai-brain-harness counts");

        child.kill().unwrap();
        child.wait().unwrap();

        assert!(!harness_alive(pid), "a reaped process does not");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
