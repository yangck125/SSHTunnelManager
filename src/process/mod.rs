//! Supervision of individual OpenSSH child processes.

mod platform;
mod registry;

pub use platform::{find_ssh_executable, open_terminal_with_command};
pub use registry::Registry;

use crate::i18n::Text;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

const MAX_TAIL_LINES: usize = 80;

/// Identifies an OS process by PID and start time to survive PID reuse during crash recovery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProcessIdentity {
    pub pid: i64,
    pub creation_time: i64,
}

/// Exit status and captured stderr tail of a finished ssh process.
#[derive(Debug, Clone, Default)]
pub struct ProcessResult {
    pub exit_code: i32,
    #[allow(dead_code)]
    pub stopped: bool,
    pub tail: Vec<String>,
    pub diagnostic: Text,
}

/// A running tunnel process. Implemented by the real ssh wrapper and by test fakes.
pub trait TunnelProcess: Send + Sync {
    fn identity(&self) -> ProcessIdentity;
    /// Flips to `true` once all forwards are established.
    fn ready(&self) -> watch::Receiver<bool>;
    /// Becomes `Some` exactly once, when the process has exited.
    fn done(&self) -> watch::Receiver<Option<ProcessResult>>;
    /// Starts a graceful stop that escalates to a kill after the grace period. Non-blocking.
    fn request_stop(&self);
}

/// Waits for a process to finish and returns its result.
pub async fn wait_done(rx: &mut watch::Receiver<Option<ProcessResult>>) -> ProcessResult {
    let result = rx.wait_for(Option::is_some).await.ok().and_then(|r| r.clone());
    result.or_else(|| rx.borrow().clone()).unwrap_or_default()
}

pub type LogFn = Arc<dyn Fn(String) + Send + Sync>;

pub struct StartOptions {
    pub executable: String,
    pub args: Vec<String>,
    pub remote_forwards: usize,
    pub stop_grace: Duration,
    pub on_log: LogFn,
}

/// One foreground OpenSSH subprocess with readiness detection.
pub struct SshProcess {
    identity: ProcessIdentity,
    ready_tx: watch::Sender<bool>,
    done_tx: watch::Sender<Option<ProcessResult>>,
    stop_tx: mpsc::UnboundedSender<()>,
}

struct ReadState {
    entered_session: bool,
    remote_acks: usize,
    tail: VecDeque<String>,
}

pub fn timestamp() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// Launches ssh without a console window and begins monitoring its output.
/// Must be called within a Tokio runtime.
pub fn start_ssh(opts: StartOptions) -> Result<SshProcess, String> {
    let Some(exe) = find_ssh_executable(&opts.executable) else {
        return Err(platform::ssh_missing());
    };
    let stop_grace = if opts.stop_grace.is_zero() { Duration::from_secs(2) } else { opts.stop_grace };

    let mut cmd = Command::new(&exe);
    cmd.args(&opts.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    platform::configure_command(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    platform::attach_to_job(&child);
    let pid = child.id().map(i64::from).unwrap_or(0);
    let identity = ProcessIdentity { pid, creation_time: platform::process_creation_time(pid).unwrap_or(0) };

    let (ready_tx, _) = watch::channel(false);
    let (done_tx, _) = watch::channel(None);
    let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();

    let state = Arc::new(Mutex::new(ReadState { entered_session: false, remote_acks: 0, tail: VecDeque::with_capacity(32) }));
    let stderr = child.stderr.take();
    let stdout = child.stdout.take();
    let remote_forwards = opts.remote_forwards;

    let readers = {
        let mut handles = Vec::new();
        if let Some(stderr) = stderr {
            handles.push(tokio::spawn(read_stream(stderr, true, remote_forwards, state.clone(), ready_tx.clone(), opts.on_log.clone())));
        }
        if let Some(stdout) = stdout {
            handles.push(tokio::spawn(read_stream(stdout, false, remote_forwards, state.clone(), ready_tx.clone(), opts.on_log.clone())));
        }
        handles
    };

    let done = done_tx.clone();
    tokio::spawn(async move {
        let mut stopped = false;
        let mut kill_deadline: Option<tokio::time::Instant> = None;
        let status = loop {
            let deadline = kill_deadline;
            tokio::select! {
                status = child.wait() => break status,
                Some(()) = stop_rx.recv(), if !stopped => {
                    stopped = true;
                    platform::graceful_stop(&mut child);
                    kill_deadline = Some(tokio::time::Instant::now() + stop_grace);
                }
                _ = async { tokio::time::sleep_until(deadline.unwrap()).await }, if deadline.is_some() => {
                    kill_deadline = None;
                    let _ = child.start_kill();
                }
            }
        };
        // Give the readers a moment to drain the last lines without hanging on inherited pipes.
        for handle in readers {
            let _ = tokio::time::timeout(Duration::from_millis(500), handle).await;
        }
        let exit_code = match &status {
            Ok(s) => s.code().unwrap_or(-1),
            Err(_) => -1,
        };
        let tail: Vec<String> = state.lock().unwrap_or_else(|e| e.into_inner()).tail.iter().cloned().collect();
        let mut result = ProcessResult { exit_code, stopped, tail, diagnostic: Text::default() };
        if !stopped {
            result.diagnostic = diagnose_failure(&result);
        }
        done.send_replace(Some(result));
    });

    Ok(SshProcess { identity, ready_tx, done_tx, stop_tx })
}

async fn read_stream(
    stream: impl AsyncRead + Unpin,
    check_ready: bool,
    remote_forwards: usize,
    state: Arc<Mutex<ReadState>>,
    ready_tx: watch::Sender<bool>,
    on_log: LogFn,
) {
    let mut reader = BufReader::with_capacity(16 * 1024, stream);
    let mut buf = Vec::with_capacity(256);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buf.len() > 128 * 1024 {
            buf.truncate(128 * 1024);
        }
        // ssh on Windows may print OEM code-page text; never fail on invalid UTF-8.
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim();
        if line.is_empty() {
            continue;
        }
        let stamped = format!("[{}] {}", timestamp(), line);
        let mut mark_ready = false;
        {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if st.tail.len() >= MAX_TAIL_LINES {
                st.tail.pop_front();
            }
            st.tail.push_back(stamped.clone());
            if check_ready && !*ready_tx.borrow() {
                if line.contains("Entering interactive session.") {
                    st.entered_session = true;
                }
                if line.contains("remote forward success for:") {
                    st.remote_acks += 1;
                }
                mark_ready = st.entered_session && st.remote_acks >= remote_forwards;
            }
        }
        on_log(stamped);
        if mark_ready {
            ready_tx.send_replace(true);
        }
    }
}

impl TunnelProcess for SshProcess {
    fn identity(&self) -> ProcessIdentity {
        self.identity
    }
    fn ready(&self) -> watch::Receiver<bool> {
        self.ready_tx.subscribe()
    }
    fn done(&self) -> watch::Receiver<Option<ProcessResult>> {
        self.done_tx.subscribe()
    }
    fn request_stop(&self) {
        let _ = self.stop_tx.send(());
    }
}

/// Maps OpenSSH stderr to a concise, actionable diagnostic.
pub fn diagnose_failure(res: &ProcessResult) -> Text {
    let joined = res.tail.join("\n").to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| joined.contains(n));

    // ssh follows this with "cannot listen to port", so it must be checked before "in use".
    let bind_denied = joined
        .lines()
        .any(|l| l.contains("permission denied") && (l.contains("bind [") || l.contains("bind: ")));

    let known = if bind_denied || has(&["privileged ports can only be forwarded by root"]) {
        Some(text!(
            "没有权限监听该端口（小于 1024 或被系统保留），请换一个端口",
            "No permission to listen on this port (below 1024 or reserved by the system). Choose another port"
        ))
    } else if has(&["address already in use", "cannot listen to port", "only one usage of each socket address"]) {
        Some(text!("端口已被占用（未终止其他程序）", "The port is already in use (the other program was left running)"))
    } else if has(&["remote port forwarding failed"]) {
        Some(text!("服务器上的转发端口被占用或未获允许", "The port on the server is in use or not allowed"))
    } else if has(&["host key verification failed", "remote host identification has changed"]) {
        Some(text!("请先在终端确认 SSH 主机密钥", "Confirm the SSH host key in a terminal first"))
    } else if has(&["permission denied", "no more authentication methods"]) {
        Some(text!("SSH 认证失败，请检查密钥或 ssh-agent", "SSH authentication failed. Check your key or ssh-agent"))
    } else if has(&["could not resolve hostname", "no such host is known"]) {
        Some(text!(
            "无法解析服务器地址，请检查主机名或网络",
            "Could not resolve the server address. Check the host name or your network"
        ))
    } else if has(&["connection refused"]) {
        Some(text!(
            "服务器拒绝连接，请检查 SSH 端口和服务状态",
            "The server refused the connection. Check the SSH port and that the service is running"
        ))
    } else if has(&["connection timed out", "operation timed out"]) {
        Some(text!("SSH 连接超时", "SSH connection timed out"))
    } else if has(&["network is unreachable", "no route to host"]) {
        Some(text!("网络不可达，等待网络恢复", "Network unreachable, waiting for it to recover"))
    } else {
        None
    };
    if let Some(msg) = known {
        return msg;
    }

    // Fall back to the last informative non-debug line.
    for raw in res.tail.iter().rev() {
        let line = strip_timestamp(raw);
        let lower = line.to_lowercase();
        if lower.starts_with("debug1:") || lower.starts_with("debug2:") || lower.starts_with("debug3:") {
            continue;
        }
        if !line.is_empty() {
            if line.len() > 120 {
                let mut cut = 120;
                while !line.is_char_boundary(cut) {
                    cut -= 1;
                }
                return format!("{}…", &line[..cut]).into();
            }
            return line.to_string().into();
        }
    }
    if res.exit_code != 0 {
        text!("SSH 已断开（退出码 {}）", "SSH disconnected (exit code {})", res.exit_code)
    } else {
        text!("SSH 连接已断开", "SSH connection closed")
    }
}

fn strip_timestamp(line: &str) -> &str {
    let b = line.as_bytes();
    if b.len() > 11 && b[0] == b'[' && b[9] == b']' && b[10] == b' ' {
        line[11..].trim()
    } else {
        line.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnose_known_failures() {
        let cases = [
            ("[10:00:01] bind [127.0.0.1]:8080: Address already in use", "端口已被占用"),
            (
                "[10:00:01] bind [127.0.0.1]:80: Permission denied\n[10:00:01] channel_setup_fwd_listener_tcpip: cannot listen to port: 80",
                "没有权限监听该端口",
            ),
            ("[10:00:01] Warning: remote port forwarding failed for listen port 9000", "服务器上的转发端口被占用"),
            ("[10:00:01] Permission denied (publickey).", "SSH 认证失败"),
            ("[10:00:01] Host key verification failed.", "主机密钥"),
            ("[10:00:01] ssh: Could not resolve hostname bad.local: No such host is known", "无法解析服务器地址"),
            ("[10:00:01] kex_exchange_identification: read: Connection reset", "kex_exchange_identification"),
        ];
        for (line, want) in cases {
            let got = diagnose_failure(&ProcessResult { exit_code: 255, tail: vec![line.into()], ..Default::default() });
            assert!(got.as_str().contains(want), "{line} => {got}");
        }
        let long = format!("[10:00:01] {}", "错".repeat(100));
        let got = diagnose_failure(&ProcessResult { exit_code: 255, tail: vec![long], ..Default::default() });
        assert!(got.as_str().ends_with('…'));
        let empty = diagnose_failure(&ProcessResult { exit_code: 255, ..Default::default() });
        assert_eq!(empty.as_str(), "SSH 已断开（退出码 255）");
    }

    /// Runs a fake `ssh` script end to end: readiness, logs, graceful stop.
    #[cfg(unix)]
    #[tokio::test]
    async fn real_process_readiness_and_stop() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::config::temp_dir("proc");
        let script = dir.join("ssh");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'debug1: remote forward success for: listen 9000' >&2\necho 'debug1: Entering interactive session.' >&2\nexec sleep 30\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let proc = start_ssh(StartOptions {
            executable: script.to_string_lossy().into_owned(),
            args: vec![],
            remote_forwards: 1,
            stop_grace: Duration::from_millis(500),
            on_log: Arc::new(move |l| sink.lock().unwrap().push(l)),
        })
        .unwrap();
        assert!(proc.identity().pid > 0);
        let mut ready = proc.ready();
        tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|r| *r)).await.unwrap().unwrap();
        proc.request_stop();
        let mut done = proc.done();
        let res = tokio::time::timeout(Duration::from_secs(5), wait_done(&mut done)).await.unwrap();
        assert!(res.stopped);
        assert_eq!(lines.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
