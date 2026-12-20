//! Single-instance lock. A second launch asks the running instance to show its window
//! through the local API (port and token are kept in a private file next to the lock).

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

pub struct InstanceLock {
    _file: File,
    info_path: PathBuf,
}

/// Takes the per-user lock, or returns `None` when another instance holds it.
pub fn acquire() -> Option<InstanceLock> {
    let dir = crate::config::default_dir().ok()?;
    crate::config::create_private_dir(&dir).ok()?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = match options.open(dir.join("instance.lock")) {
        Ok(f) => f,
        // Without a lock file we still run rather than refusing to start.
        Err(_) => return Some(InstanceLock { _file: File::open(std::env::current_exe().ok()?).ok()?, info_path: dir.join("instance.json") }),
    };
    match file.try_lock() {
        Ok(()) => Some(InstanceLock { _file: file, info_path: dir.join("instance.json") }),
        Err(_) => None,
    }
}

impl InstanceLock {
    /// Records how a later launch can reach this instance.
    pub fn publish(&self, port: u16, token: &str) {
        let body = serde_json::json!({ "port": port, "token": token }).to_string();
        let _ = crate::config::write_atomic(&self.info_path, body.as_bytes());
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.info_path);
    }
}

/// Asks the running instance to bring its window to the front.
pub fn activate_existing() {
    let Some(dir) = crate::config::default_dir().ok() else { return };
    let Ok(text) = std::fs::read_to_string(dir.join("instance.json")) else { return };
    let Ok(info) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let (Some(port), Some(token)) = (info["port"].as_u64(), info["token"].as_str()) else { return };
    let Ok(mut stream) = TcpStream::connect_timeout(&([127, 0, 0, 1], port as u16).into(), Duration::from_secs(2)) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let req = format!(
        "POST /api/app/show HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Session-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_ok() {
        let mut sink = [0u8; 256];
        let _ = stream.read(&mut sink);
    }
}
