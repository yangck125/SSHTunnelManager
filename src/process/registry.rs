use super::ProcessIdentity;
use super::platform::terminate_if_owned;
use crate::config::{create_private_dir, write_atomic};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

/// Persists owned ssh process identities in owned-processes.json so processes left
/// behind by a crash can be terminated safely on the next start.
///
/// Writes are coalesced on a background thread: starting or stopping 30 tunnels at once
/// produces a couple of file writes instead of 30 synchronous ones.
pub struct Registry {
    shared: Arc<Shared>,
}

struct Shared {
    path: PathBuf,
    state: Mutex<RegState>,
    wake: Condvar,
}

#[derive(Default)]
struct RegState {
    records: HashMap<i64, ProcessIdentity>,
    /// Bumped on every change; `written` trails it until the writer catches up.
    version: u64,
    written: u64,
    writer_running: bool,
}

impl Registry {
    pub fn new(dir: &Path) -> io::Result<Registry> {
        create_private_dir(dir)?;
        Ok(Registry {
            shared: Arc::new(Shared {
                path: dir.join("owned-processes.json"),
                state: Mutex::new(RegState::default()),
                wake: Condvar::new(),
            }),
        })
    }

    /// Terminates still-running processes recorded by a previous run.
    pub fn recover(&self) {
        let path = &self.shared.path;
        let Ok(data) = std::fs::read(path) else { return };
        match serde_json::from_slice::<Option<Vec<ProcessIdentity>>>(&data) {
            Ok(saved) => {
                for id in saved.unwrap_or_default() {
                    terminate_if_owned(id);
                }
            }
            Err(_) => {
                let _ = std::fs::remove_file(path);
                return;
            }
        }
        let mut st = self.lock();
        st.records.clear();
        Self::write(path, &st.records);
    }

    pub fn register(&self, id: ProcessIdentity) {
        if id.pid > 0 {
            let mut st = self.lock();
            st.records.insert(id.pid, id);
            self.schedule(st);
        }
    }

    pub fn remove(&self, id: ProcessIdentity) {
        if id.pid > 0 {
            let mut st = self.lock();
            if st.records.remove(&id.pid).is_some() {
                self.schedule(st);
            }
        }
    }

    /// Blocks until every change so far is on disk.
    pub fn flush(&self) {
        let mut st = self.lock();
        while st.written != st.version {
            st = self.shared.wake.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RegState> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn schedule(&self, mut st: std::sync::MutexGuard<'_, RegState>) {
        st.version += 1;
        if st.writer_running {
            return;
        }
        st.writer_running = true;
        drop(st);
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new().name("registry-writer".into()).spawn(move || {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while st.written != st.version {
                let (version, records) = (st.version, st.records.clone());
                drop(st);
                Self::write(&shared.path, &records);
                st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                st.written = version;
                shared.wake.notify_all();
            }
            st.writer_running = false;
        });
        if spawned.is_err() {
            // Fall back to writing inline.
            let mut st = self.lock();
            Self::write(&self.shared.path, &st.records);
            st.written = st.version;
            st.writer_running = false;
            self.shared.wake.notify_all();
        }
    }

    fn write(path: &Path, records: &HashMap<i64, ProcessIdentity>) {
        let list: Vec<&ProcessIdentity> = records.values().collect();
        if let Ok(data) = serde_json::to_vec_pretty(&list) {
            let _ = write_atomic(path, &data);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_coalescing() {
        let dir = crate::config::temp_dir("registry");
        let reg = Registry::new(&dir).unwrap();
        for pid in 1..=50 {
            reg.register(ProcessIdentity { pid: 1_000_000 + pid, creation_time: 123_456 });
        }
        reg.flush();
        let text = std::fs::read_to_string(dir.join("owned-processes.json")).unwrap();
        assert_eq!(text.matches("\"creationTime\": 123456").count(), 50, "{text}");
        for pid in 1..=50 {
            reg.remove(ProcessIdentity { pid: 1_000_000 + pid, creation_time: 123_456 });
        }
        reg.flush();
        assert_eq!(std::fs::read_to_string(dir.join("owned-processes.json")).unwrap().trim(), "[]");
        reg.recover();
        let _ = std::fs::remove_dir_all(dir);
    }
}
