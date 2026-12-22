//! OS-specific process helpers.

use super::ProcessIdentity;
use std::path::{Path, PathBuf};
use tokio::process::{Child, Command};

#[cfg(windows)]
pub fn ssh_missing() -> String {
    tr!(
        "未找到 ssh.exe，请安装 Windows OpenSSH 客户端或在设置中指定 ssh.exe 路径",
        "ssh.exe was not found. Install the Windows OpenSSH client or set the path to ssh.exe in Settings"
    )
}
#[cfg(not(windows))]
pub fn ssh_missing() -> String {
    tr!(
        "未找到 ssh，请安装 OpenSSH 客户端或在设置中指定 ssh 路径",
        "ssh was not found. Install the OpenSSH client or set the path to ssh in Settings"
    )
}

fn is_file(p: &Path) -> bool {
    p.metadata().map(|m| !m.is_dir()).unwrap_or(false)
}

fn search_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(name))
        .find(|candidate| is_file(candidate))
}

/// Locates ssh: the custom path, then PATH, then well-known install locations.
pub fn find_ssh_executable(custom: &str) -> Option<String> {
    let custom = custom.trim();
    if !custom.is_empty() && is_file(Path::new(custom)) {
        return Some(custom.to_string());
    }
    #[cfg(windows)]
    {
        if let Some(p) = search_path("ssh.exe") {
            return Some(p.to_string_lossy().into_owned());
        }
        let root = std::env::var("SystemRoot").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| r"C:\Windows".into());
        let candidates = [
            format!(r"{root}\System32\OpenSSH\ssh.exe"),
            format!(r"{root}\Sysnative\OpenSSH\ssh.exe"),
            r"C:\Program Files\Git\usr\bin\ssh.exe".to_string(),
            r"C:\Program Files (x86)\Git\usr\bin\ssh.exe".to_string(),
        ];
        candidates.into_iter().find(|c| is_file(Path::new(c)))
    }
    #[cfg(not(windows))]
    {
        if let Some(p) = search_path("ssh") {
            return Some(p.to_string_lossy().into_owned());
        }
        ["/usr/bin/ssh", "/usr/local/bin/ssh", "/opt/homebrew/bin/ssh"]
            .into_iter()
            .find(|c| is_file(Path::new(c)))
            .map(str::to_string)
    }
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt as _;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        TerminateProcess,
    };

    struct Job(HANDLE);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    /// A job object that kills every child ssh process when this app exits, even on a crash.
    fn job() -> Option<HANDLE> {
        static JOB: OnceLock<Option<Job>> = OnceLock::new();
        JOB.get_or_init(|| unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                CloseHandle(h);
                return None;
            }
            Some(Job(h))
        })
        .as_ref()
        .map(|j| j.0)
    }

    pub fn configure_command(cmd: &mut Command) {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    pub fn attach_to_job(child: &Child) {
        if let (Some(job), Some(handle)) = (job(), child.raw_handle()) {
            unsafe {
                AssignProcessToJobObject(job, handle as HANDLE);
            }
        }
    }

    /// Windows has no SIGTERM for console-less children; terminate directly.
    pub fn graceful_stop(child: &mut Child) {
        let _ = child.start_kill();
    }

    /// Creation time in Unix nanoseconds (same encoding the Go version stored).
    pub fn process_creation_time(pid: i64) -> Option<i64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if h.is_null() {
                return None;
            }
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
            let ok = GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            let ticks = ((creation.dwHighDateTime as i64) << 32) | creation.dwLowDateTime as i64;
            Some((ticks - 116_444_736_000_000_000) * 100)
        }
    }

    pub fn terminate_if_owned(id: ProcessIdentity) {
        if id.pid <= 0 {
            return;
        }
        let Some(ctime) = process_creation_time(id.pid) else { return };
        if id.creation_time != 0 && ctime != id.creation_time {
            return;
        }
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, id.pid as u32);
            if !h.is_null() {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }

    /// Opens an interactive console running the login check command.
    pub fn open_terminal_with_command(cmd: &str) -> Result<(), String> {
        // raw_arg keeps the command line verbatim so cmd.exe sees exactly what the UI showed.
        let mut c = if let Some(wt) = search_path("wt.exe") {
            let mut c = std::process::Command::new(wt);
            c.raw_arg(format!("cmd.exe /k {cmd}"));
            c
        } else {
            let mut c = std::process::Command::new("cmd.exe");
            c.raw_arg(format!("/c start \"SSH Tunnel Login Check\" cmd.exe /k {cmd}"));
            c.creation_flags(CREATE_NO_WINDOW);
            c
        };
        c.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Unix (macOS, Linux)
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod imp {
    use super::*;

    pub fn configure_command(cmd: &mut Command) {
        cmd.process_group(0);
    }

    pub fn attach_to_job(_child: &Child) {}

    pub fn graceful_stop(child: &mut Child) {
        match child.id() {
            Some(pid) => unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            },
            None => {
                let _ = child.start_kill();
            }
        }
    }

    /// Process start time, used to avoid signalling an unrelated process that reused a PID.
    #[cfg(target_os = "linux")]
    pub fn process_creation_time(pid: i64) -> Option<i64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // Field 22 (starttime) counted after the parenthesised command name.
        let after = &stat[stat.rfind(')')? + 2..];
        after.split_whitespace().nth(19)?.parse().ok()
    }

    #[cfg(target_os = "macos")]
    pub fn process_creation_time(pid: i64) -> Option<i64> {
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let n = libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size);
            if n != size {
                return None;
            }
            Some(info.pbi_start_tvsec as i64 * 1_000_000_000 + info.pbi_start_tvusec as i64 * 1_000)
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn process_creation_time(_pid: i64) -> Option<i64> {
        None
    }

    pub fn terminate_if_owned(id: ProcessIdentity) {
        if id.pid <= 0 {
            return;
        }
        // Only signal when the start time still matches what we recorded.
        match process_creation_time(id.pid) {
            Some(ctime) if ctime == id.creation_time => unsafe {
                libc::kill(id.pid as libc::pid_t, libc::SIGTERM);
            },
            _ => {}
        }
    }

    #[cfg(target_os = "macos")]
    pub fn open_terminal_with_command(cmd: &str) -> Result<(), String> {
        let escaped = cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell");
        let out = std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        // errAEEventNotPermitted: the user declined to let the app control Terminal.
        if stderr.contains("-1743") {
            return Err(tr!(
                "没有控制「终端」的权限，请在「系统设置 → 隐私与安全性 → 自动化」中允许",
                "No permission to control Terminal. Allow it in System Settings → Privacy & Security → Automation"
            ));
        }
        Err(tr!("无法打开终端：{}", "Could not open a terminal: {}", stderr.trim()))
    }

    #[cfg(not(target_os = "macos"))]
    pub fn open_terminal_with_command(_cmd: &str) -> Result<(), String> {
        Err(tr!(
            "当前系统不支持自动打开终端，请复制登录命令手动运行",
            "Opening a terminal is not supported on this system. Copy the login command and run it yourself"
        ))
    }
}

pub use imp::*;
