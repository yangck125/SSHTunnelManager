//! Coordinates persistence, ssh workers, reconnects and change notifications.

use crate::autostart;
use crate::config::{Settings, Store, Tunnel};
use crate::i18n::{self, Text};
use crate::process::{self, LogFn, ProcessIdentity, Registry, StartOptions, TunnelProcess, wait_done};
use crate::sshcmd::{self, SshCommand, Summary};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

const MAX_LOG_LINES: usize = 120;
const SSH_LOOKUP_TTL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Stopped,
    Connecting,
    Connected,
    Waiting,
    Stopping,
}

/// Live runtime state of one tunnel.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStatus {
    pub phase: Phase,
    #[serde(skip_serializing_if = "Text::is_empty")]
    pub message: Text,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    /// Unix milliseconds.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub connected_at: i64,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub retry_count: u32,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl TunnelStatus {
    fn new(phase: Phase, message: Text) -> Self {
        TunnelStatus { phase, message, ..Default::default() }
    }
    fn error(phase: Phase, message: Text, retry_count: u32) -> Self {
        TunnelStatus { phase, message, is_error: true, retry_count, connected_at: 0 }
    }
}

/// Persisted data, parsed summary and live status of a tunnel.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelView {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub command: String,
    pub enabled: bool,
    pub summary: Arc<Summary>,
    pub status: TunnelStatus,
    pub log_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SshInfo {
    pub available: bool,
    pub path: String,
}

/// Complete state sent to the UI and the tray.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub tunnels: Vec<TunnelView>,
    pub settings: Settings,
    pub ssh: SshInfo,
    pub online: bool,
    pub connected_count: usize,
    pub active_count: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    pub config_dir: String,
    pub version: String,
    /// "windows", "macos" or "linux"; the UI words its labels accordingly.
    pub platform: &'static str,
    /// Language in use, "zh" or "en" (the setting may be "system").
    pub language: &'static str,
}

#[derive(Debug, Clone)]
pub struct Timing {
    pub startup_timeout: Duration,
    pub stop_grace: Duration,
    pub retry_schedule: Vec<Duration>,
    pub stable_duration: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            startup_timeout: Duration::from_secs(15),
            stop_grace: Duration::from_secs(2),
            retry_schedule: [1, 2, 4, 8, 15, 30].into_iter().map(Duration::from_secs).collect(),
            stable_duration: Duration::from_secs(15),
        }
    }
}

/// Spawns a tunnel process for a parsed command (swappable for tests).
pub type Factory =
    Arc<dyn Fn(&SshCommand, &str, Duration, LogFn) -> Result<Box<dyn TunnelProcess>, String> + Send + Sync>;

pub fn default_factory() -> Factory {
    Arc::new(|cmd, ssh_exe, stop_grace, on_log| {
        let proc = process::start_ssh(StartOptions {
            executable: ssh_exe.to_string(),
            args: cmd.execution_args(),
            remote_forwards: cmd.remote_count,
            stop_grace,
            on_log,
        })?;
        Ok(Box::new(proc) as Box<dyn TunnelProcess>)
    })
}

struct WorkerHandle {
    generation: u64,
    cancel: CancellationToken,
    done: CancellationToken,
}

#[derive(Default)]
struct State {
    tunnels: Vec<Tunnel>,
    settings: Settings,
    statuses: HashMap<String, TunnelStatus>,
    logs: HashMap<String, VecDeque<String>>,
    workers: HashMap<String, WorkerHandle>,
    next_generation: u64,
    online: bool,
    sleeping: bool,
    shutting_down: bool,
    is_loaded: bool,
    error_message: String,
    /// Parsed summaries keyed by command text, so snapshots never re-parse.
    summaries: HashMap<String, Arc<Summary>>,
}

fn summary_of(cache: &mut HashMap<String, Arc<Summary>>, command: &str) -> Arc<Summary> {
    if let Some(s) = cache.get(command) {
        return s.clone();
    }
    let s = Arc::new(sshcmd::summarize(command));
    cache.insert(command.to_string(), s.clone());
    s
}

fn idle_status(valid: bool, enabled: bool, sleeping: bool, online: bool) -> TunnelStatus {
    if !valid {
        return TunnelStatus::error(Phase::Stopped, text!("命令需要检查", "Check the command"), 0);
    }
    if enabled {
        if sleeping {
            return TunnelStatus::new(Phase::Waiting, text!("系统休眠中", "System is asleep"));
        }
        if !online {
            return TunnelStatus::new(Phase::Waiting, text!("等待网络恢复", "Waiting for the network"));
        }
    }
    TunnelStatus::default()
}

impl State {
    fn find(&self, id: &str) -> Option<usize> {
        self.tunnels.iter().position(|t| t.id == id)
    }

    fn wants_connection(&self, enabled: bool) -> bool {
        enabled && self.online && !self.sleeping && !self.shutting_down
    }

    fn prune_summaries(&mut self) {
        if self.summaries.len() > self.tunnels.len() {
            let tunnels = &self.tunnels;
            self.summaries.retain(|cmd, _| tunnels.iter().any(|t| &t.command == cmd));
        }
    }
}

struct SshCache {
    custom: String,
    checked: Option<Instant>,
    info: SshInfo,
}

struct Inner {
    state: Mutex<State>,
    store: Store,
    registry: Option<Registry>,
    factory: Factory,
    timing: Timing,
    version: String,
    tracker: TaskTracker,
    rt: Handle,
    changes: watch::Sender<u64>,
    ssh_cache: Mutex<SshCache>,
}

/// Thread-safe handle to the tunnel manager.
#[derive(Clone)]
pub struct Manager(Arc<Inner>);

fn not_loaded() -> String {
    tr!("配置尚未加载。", "The configuration has not been loaded.")
}

fn not_found() -> String {
    tr!("未找到该隧道。", "The tunnel was not found.")
}

fn timestamp() -> String {
    process::timestamp()
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn new_uuid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

impl Manager {
    /// Creates a manager with the production process factory and crash registry.
    pub fn new(store: Store, version: &str, rt: Handle) -> std::io::Result<Manager> {
        let registry = Registry::new(store.dir())?;
        Ok(Self::with_options(store, Some(registry), Timing::default(), default_factory(), version, rt))
    }

    pub fn with_options(
        store: Store,
        registry: Option<Registry>,
        mut timing: Timing,
        factory: Factory,
        version: &str,
        rt: Handle,
    ) -> Manager {
        let defaults = Timing::default();
        if timing.retry_schedule.is_empty() {
            timing.retry_schedule = defaults.retry_schedule;
        }
        if timing.startup_timeout.is_zero() {
            timing.startup_timeout = defaults.startup_timeout;
        }
        if timing.stop_grace.is_zero() {
            timing.stop_grace = defaults.stop_grace;
        }
        if timing.stable_duration.is_zero() {
            timing.stable_duration = defaults.stable_duration;
        }
        let state = State { online: true, settings: Settings::defaults(), ..Default::default() };
        Manager(Arc::new(Inner {
            state: Mutex::new(state),
            store,
            registry,
            factory,
            timing,
            version: version.to_string(),
            tracker: TaskTracker::new(),
            rt,
            changes: watch::channel(0).0,
            ssh_cache: Mutex::new(SshCache { custom: String::new(), checked: None, info: SshInfo::default() }),
        }))
    }

    /// Recovers orphaned processes, loads configuration and starts enabled tunnels.
    pub fn start(&self) -> Result<(), String> {
        let inner = &self.0;
        if let Some(reg) = &inner.registry {
            reg.recover();
        }
        let mut settings = inner.store.load_settings();
        i18n::apply(&settings.language);
        // The OS registration is the truth; it can be removed outside the app.
        settings.launch_at_login = autostart::is_enabled();
        let loaded = inner.store.load_tunnels();

        let mut st = inner.lock();
        st.settings = settings;
        let mut tunnels = match loaded {
            Ok(t) => t,
            Err(e) => {
                st.error_message = e.clone();
                st.is_loaded = false;
                drop(st);
                inner.notify();
                return Err(e);
            }
        };
        let mut changed = false;
        for t in tunnels.iter_mut().filter(|t| t.id.trim().is_empty()) {
            t.id = new_uuid();
            changed = true;
        }
        if changed {
            let _ = inner.store.save_tunnels(&tunnels);
        }
        st.tunnels = tunnels;
        st.is_loaded = true;
        st.error_message.clear();
        inner.reconcile_all(&mut st);
        drop(st);
        inner.notify();
        Ok(())
    }

    /// A receiver that changes whenever the snapshot may have changed (bursts are coalesced).
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.0.changes.subscribe()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0.snapshot()
    }

    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub fn settings(&self) -> Settings {
        self.0.lock().settings.clone()
    }

    /// Calls `f` (on a runtime thread) after every burst of state changes.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub fn on_change(&self, f: impl Fn() + Send + 'static) {
        let mut rx = self.subscribe();
        self.0.rt.spawn(async move {
            while rx.changed().await.is_ok() {
                f();
            }
        });
    }

    pub fn logs(&self, id: &str) -> Vec<String> {
        self.0.lock().logs.get(id).map(|l| l.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn clear_logs(&self, id: &str) {
        self.0.lock().logs.remove(id);
        self.0.notify();
    }

    /// Creates (`replacing_id == None`) or updates a tunnel after validating its command.
    pub fn save(&self, command: &str, name: &str, replacing_id: Option<&str>, enable: Option<bool>) -> Result<String, String> {
        let inner = &self.0;
        let command = command.trim();
        sshcmd::parse(command).map_err(|e| e.0)?;
        let name = name.trim();

        let mut st = inner.lock();
        if !st.is_loaded || st.shutting_down {
            return Err(not_loaded());
        }

        let mut restart_after: Option<CancellationToken> = None;
        let target_id = match replacing_id {
            Some(id) => {
                let idx = st.find(id).ok_or_else(|| tr!("未找到要更新的隧道。", "The tunnel to update was not found."))?;
                let old_command = st.tunnels[idx].command.clone();
                let mut next = st.tunnels.clone();
                let updated = &mut next[idx];
                updated.name = name.to_string();
                updated.command = command.to_string();
                if let Some(e) = enable {
                    updated.enabled = e;
                }
                inner.store.save_tunnels(&next)?;
                st.tunnels = next;
                // A changed command restarts the running worker with the new arguments.
                if old_command != command {
                    if let Some(w) = st.workers.remove(id) {
                        w.cancel.cancel();
                        restart_after = Some(w.done);
                    }
                    st.logs.remove(id);
                    st.prune_summaries();
                }
                id.to_string()
            }
            None => {
                let tunnel = Tunnel {
                    id: new_uuid(),
                    name: name.to_string(),
                    command: command.to_string(),
                    enabled: enable.unwrap_or(false),
                };
                let mut next = st.tunnels.clone();
                next.push(tunnel.clone());
                inner.store.save_tunnels(&next)?;
                st.tunnels = next;
                tunnel.id
            }
        };

        if let Some(done) = restart_after {
            st.statuses.insert(target_id.clone(), TunnelStatus::new(Phase::Stopping, text!(
                "正在应用新配置…",
                "Applying changes…"
            )));
            drop(st);
            inner.notify();
            inner.reconcile_when_done(done, target_id.clone());
            return Ok(target_id);
        }
        inner.reconcile(&mut st, &target_id);
        drop(st);
        inner.notify();
        Ok(target_id)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), String> {
        let inner = &self.0;
        let mut st = inner.lock();
        if !st.is_loaded || st.shutting_down {
            return Err(not_loaded());
        }
        let idx = st.find(id).ok_or_else(not_found)?;
        if st.tunnels[idx].enabled != enabled {
            let mut next = st.tunnels.clone();
            next[idx].enabled = enabled;
            inner.store.save_tunnels(&next)?;
            st.tunnels = next;
        }
        inner.reconcile(&mut st, id);
        drop(st);
        inner.notify();
        Ok(())
    }

    /// Restarts an enabled tunnel immediately (enabling it if needed).
    pub fn reconnect(&self, id: &str) -> Result<(), String> {
        let inner = &self.0;
        let mut st = inner.lock();
        if st.shutting_down {
            return Err(tr!("程序正在退出。", "The app is quitting."));
        }
        let idx = st.find(id).ok_or_else(not_found)?;
        if !st.tunnels[idx].enabled {
            st.tunnels[idx].enabled = true;
            let _ = inner.store.save_tunnels(&st.tunnels);
        }
        if let Some(old) = st.workers.remove(id) {
            old.cancel.cancel();
            st.statuses.insert(id.to_string(), TunnelStatus::new(Phase::Stopping, text!("正在重新连接…", "Reconnecting…")));
            drop(st);
            inner.notify();
            inner.reconcile_when_done(old.done, id.to_string());
            return Ok(());
        }
        inner.reconcile(&mut st, id);
        drop(st);
        inner.notify();
        Ok(())
    }

    /// Enables every tunnel whose command is valid.
    pub fn connect_all(&self) -> Result<(), String> {
        let inner = &self.0;
        let mut st = inner.lock();
        if !st.is_loaded || st.shutting_down {
            return Err(not_loaded());
        }
        let mut next = st.tunnels.clone();
        for t in next.iter_mut() {
            if summary_of(&mut st.summaries, &t.command).valid {
                t.enabled = true;
            }
        }
        inner.store.save_tunnels(&next)?;
        st.tunnels = next;
        inner.reconcile_all(&mut st);
        drop(st);
        inner.notify();
        Ok(())
    }

    /// Disables every tunnel and releases their ports.
    pub fn disconnect_all(&self) -> Result<(), String> {
        let inner = &self.0;
        let mut st = inner.lock();
        if !st.is_loaded {
            return Err(not_loaded());
        }
        let mut next = st.tunnels.clone();
        next.iter_mut().for_each(|t| t.enabled = false);
        inner.store.save_tunnels(&next)?;
        st.tunnels = next;
        inner.reconcile_all(&mut st);
        drop(st);
        inner.notify();
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let inner = &self.0;
        let mut st = inner.lock();
        if !st.is_loaded {
            return Err(not_loaded());
        }
        let Some(idx) = st.find(id) else { return Ok(()) };
        let mut next = st.tunnels.clone();
        next.remove(idx);
        inner.store.save_tunnels(&next)?;
        st.tunnels = next;
        if let Some(w) = st.workers.remove(id) {
            w.cancel.cancel();
        }
        st.statuses.remove(id);
        st.logs.remove(id);
        st.prune_summaries();
        drop(st);
        inner.notify();
        Ok(())
    }

    /// Moves `id` before (or after) `target_id`.
    pub fn move_tunnel(&self, id: &str, target_id: &str, after: bool) -> Result<(), String> {
        let inner = &self.0;
        let mut st = inner.lock();
        let (Some(from), Some(mut to)) = (st.find(id), st.find(target_id)) else {
            return Err(tr!("隧道列表已变更，请重新排序。", "The tunnel list has changed. Please reorder it again."));
        };
        if !st.is_loaded {
            return Err(tr!("隧道列表已变更，请重新排序。", "The tunnel list has changed. Please reorder it again."));
        }
        if from != to {
            if after {
                to += 1;
            }
            if from < to {
                to -= 1;
            }
        }
        if from == to {
            return Ok(());
        }
        let mut next = st.tunnels.clone();
        let moved = next.remove(from);
        next.insert(to, moved);
        inner.store.save_tunnels(&next)?;
        st.tunnels = next;
        drop(st);
        inner.notify();
        Ok(())
    }

    /// Saves preferences and applies launch-at-login when it changed.
    pub fn update_settings(&self, mut next: Settings) -> Result<(), String> {
        let inner = &self.0;
        next.normalize();
        next.ssh_executable = next.ssh_executable.trim().to_string();
        let prev_auto = inner.lock().settings.launch_at_login;
        if next.launch_at_login != prev_auto {
            autostart::set_enabled(next.launch_at_login).map_err(|e| tr!(
                "无法更新开机自启设置：{e}",
                "Could not change the launch-at-login setting: {e}"
            ))?;
        }
        inner.store.save_settings(&next)?;
        i18n::apply(&next.language);
        {
            let mut st = inner.lock();
            st.settings = next;
            // Summaries contain translated labels.
            st.summaries.clear();
        }
        inner.ssh_cache.lock().unwrap_or_else(|e| e.into_inner()).checked = None;
        inner.notify();
        Ok(())
    }

    /// Imports a tunnels.json payload (v1 or v2). Imported tunnels start disabled.
    pub fn import_tunnels(&self, data: &[u8], replace: bool) -> Result<usize, String> {
        let inner = &self.0;
        let (imported, _) = crate::config::decode_tunnels_json(data)?;
        let count = imported.len();

        let mut st = inner.lock();
        let mut next: Vec<Tunnel> = Vec::new();
        let mut existing: std::collections::HashSet<String> = std::collections::HashSet::new();
        if !replace {
            next = st.tunnels.clone();
            existing.extend(st.tunnels.iter().map(|t| t.id.clone()));
        }
        for mut t in imported {
            if t.id.is_empty() || existing.contains(&t.id) {
                t.id = new_uuid();
            }
            existing.insert(t.id.clone());
            // Imported tunnels start disabled to avoid surprise port grabs.
            t.enabled = false;
            next.push(t);
        }
        // Save first: a failed import must leave the running tunnels alone.
        inner.store.save_tunnels(&next)?;
        if replace {
            for (_, w) in st.workers.drain() {
                w.cancel.cancel();
            }
            st.statuses.clear();
            st.logs.clear();
        }
        st.tunnels = next;
        st.is_loaded = true;
        st.error_message.clear();
        st.prune_summaries();
        inner.reconcile_all(&mut st);
        drop(st);
        inner.notify();
        Ok(count)
    }

    /// Pretty JSON of the current tunnel list.
    pub fn export_tunnels(&self) -> Result<Vec<u8>, String> {
        let tunnels = self.0.lock().tunnels.clone();
        serde_json::to_vec_pretty(&tunnels).map_err(|e| e.to_string())
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set_online(&self, online: bool) {
        let inner = &self.0;
        let mut st = inner.lock();
        if st.online == online {
            return;
        }
        st.online = online;
        inner.reconcile_all(&mut st);
        drop(st);
        inner.notify();
    }

    /// Pauses tunnels before system sleep and restores them on wake.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn set_sleeping(&self, sleeping: bool) {
        let inner = &self.0;
        let mut st = inner.lock();
        if st.sleeping == sleeping {
            return;
        }
        st.sleeping = sleeping;
        inner.reconcile_all(&mut st);
        drop(st);
        inner.notify();
    }

    /// Stops every ssh process and waits until all of them (including detached ones) exited.
    pub async fn shutdown(&self) {
        let inner = &self.0;
        {
            let mut st = inner.lock();
            if !st.shutting_down {
                st.shutting_down = true;
                let ids: Vec<String> = st.workers.keys().cloned().collect();
                for id in ids {
                    st.statuses.insert(id.clone(), TunnelStatus::new(Phase::Stopping, text!(
                        "正在释放端口…",
                        "Releasing the port…"
                    )));
                    st.workers[&id].cancel.cancel();
                }
            }
        }
        inner.notify();
        inner.tracker.close();
        inner.tracker.wait().await;
        if let Some(reg) = &inner.registry {
            reg.flush();
        }
    }

    /// Blocking variant for UI threads that are not inside the runtime.
    pub fn shutdown_blocking(&self) {
        let this = self.clone();
        self.0.rt.block_on(async move { this.shutdown().await });
    }

    /// Fills sample tunnels and states for `--preview-demo`.
    pub fn seed_demo_data(&self) {
        let inner = &self.0;
        let now = now_millis();
        let mut st = inner.lock();
        st.settings = Settings::defaults();
        let t = |id: &str, name: String, command: &str, enabled: bool| Tunnel {
            id: id.into(),
            name,
            command: command.into(),
            enabled,
        };
        st.tunnels = vec![
            t("demo-1", tr!("生产数据库", "Production database"), "ssh -N -L 15432:10.0.2.18:5432 ops@prod-bastion", true),
            t("demo-2", tr!("日本节点代理", "Tokyo proxy"), "ssh -N -D 1080 tokyo-edge", true),
            t("demo-3", tr!(
                "内网 Webhook 调试",
                "Webhook debugging"
            ), "ssh -N -p 2222 -R 9000:localhost:3000 dev@staging.example.com", true),
            t("demo-4", tr!(
                "测试环境 Redis & Grafana",
                "Staging Redis & Grafana"
            ), "ssh -N -L 6379:localhost:6379 -L 3001:localhost:3000 qa-cluster", false),
        ];
        st.is_loaded = true;
        let connected = |minutes_ago: i64| TunnelStatus {
            phase: Phase::Connected,
            message: text!("已连接", "Connected"),
            connected_at: now - minutes_ago * 60_000,
            ..Default::default()
        };
        st.statuses = HashMap::from([
            ("demo-1".to_string(), connected(42)),
            ("demo-2".to_string(), connected(180)),
            (
                "demo-3".to_string(),
                TunnelStatus::error(Phase::Waiting, text!(
                    "SSH 认证失败，请检查密钥或 ssh-agent · 自动重试中",
                    "SSH authentication failed. Check your key or ssh-agent · Retrying"
                ), 2),
            ),
            ("demo-4".to_string(), TunnelStatus::default()),
        ]);
        let lines = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<VecDeque<_>>();
        st.logs = HashMap::from([
            (
                "demo-1".to_string(),
                lines(&[
                    "[20:18:02] debug1: Connecting to prod-bastion [198.51.100.12] port 22.",
                    "[20:18:02] debug1: Authentication succeeded (publickey).",
                    "[20:18:03] debug1: Local connections to LOCALHOST:15432 forwarded to remote address 10.0.2.18:5432",
                    "[20:18:03] debug1: Entering interactive session.",
                ]),
            ),
            (
                "demo-3".to_string(),
                lines(&[
                    "[21:01:10] debug1: Connecting to staging.example.com port 2222.",
                    "[21:01:11] debug1: Authentications that can continue: publickey",
                    "[21:01:11] Permission denied (publickey).",
                ]),
            ),
        ]);
        drop(st);
        inner.notify();
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        self.changes.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn ssh_info(&self, custom: &str) -> SshInfo {
        let mut cache = self.ssh_cache.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = cache.checked.is_some_and(|t| t.elapsed() < SSH_LOOKUP_TTL);
        if !fresh || cache.custom != custom {
            let found = process::find_ssh_executable(custom);
            cache.info = SshInfo { available: found.is_some(), path: found.unwrap_or_default() };
            cache.custom = custom.to_string();
            cache.checked = Some(Instant::now());
        }
        cache.info.clone()
    }

    fn snapshot(&self) -> Snapshot {
        let mut guard = self.lock();
        let st = &mut *guard;
        let ssh = self.ssh_info(&st.settings.ssh_executable);
        let mut connected_count = 0;
        let mut active_count = 0;
        let mut views = Vec::with_capacity(st.tunnels.len());
        for t in &st.tunnels {
            let summary = summary_of(&mut st.summaries, &t.command);
            let status = st
                .statuses
                .get(&t.id)
                .cloned()
                .unwrap_or_else(|| idle_status(summary.valid, t.enabled, st.sleeping, st.online));
            if status.phase == Phase::Connected {
                connected_count += 1;
            }
            if t.enabled {
                active_count += 1;
            }
            let trimmed = t.name.trim();
            let display_name = if !trimmed.is_empty() {
                trimmed.to_string()
            } else if summary.valid {
                summary.destination.clone()
            } else {
                tr!("未命名隧道", "Untitled tunnel")
            };
            views.push(TunnelView {
                id: t.id.clone(),
                name: t.name.clone(),
                display_name,
                command: t.command.clone(),
                enabled: t.enabled,
                summary,
                status,
                log_count: st.logs.get(&t.id).map_or(0, VecDeque::len),
            });
        }
        Snapshot {
            tunnels: views,
            settings: st.settings.clone(),
            ssh,
            online: st.online,
            connected_count,
            active_count,
            error_message: st.error_message.clone(),
            config_dir: self.store.dir().to_string_lossy().into_owned(),
            version: self.version.clone(),
            platform: std::env::consts::OS,
            language: i18n::code(),
        }
    }

    fn reconcile_all(self: &Arc<Self>, st: &mut State) {
        let ids: Vec<String> = st.tunnels.iter().map(|t| t.id.clone()).collect();
        for id in ids {
            self.reconcile(st, &id);
        }
    }

    /// Converges one tunnel's worker to its desired state.
    fn reconcile(self: &Arc<Self>, st: &mut State, id: &str) {
        let Some(idx) = st.find(id) else { return };
        let enabled = st.tunnels[idx].enabled;
        let valid = summary_of(&mut st.summaries, &st.tunnels[idx].command).valid;

        if st.wants_connection(enabled) {
            if !valid {
                if let Some(w) = st.workers.remove(id) {
                    w.cancel.cancel();
                }
                st.statuses.insert(id.to_string(), TunnelStatus::error(Phase::Stopped, text!(
                    "命令需要检查",
                    "Check the command"
                ), 0));
                return;
            }
            if !st.workers.contains_key(id) {
                self.launch_worker(st, id);
            }
            return;
        }

        if let Some(w) = st.workers.remove(id) {
            st.statuses.insert(id.to_string(), TunnelStatus::new(Phase::Stopping, text!(
                "正在释放端口…",
                "Releasing the port…"
            )));
            w.cancel.cancel();
            return;
        }
        let idle = idle_status(valid, enabled, st.sleeping, st.online);
        st.statuses.insert(id.to_string(), idle);
    }

    fn reconcile_when_done(self: &Arc<Self>, done: CancellationToken, id: String) {
        let inner = self.clone();
        self.rt.spawn(async move {
            done.cancelled().await;
            let mut st = inner.lock();
            inner.reconcile(&mut st, &id);
            drop(st);
            inner.notify();
        });
    }

    fn launch_worker(self: &Arc<Self>, st: &mut State, id: &str) {
        st.next_generation += 1;
        let generation = st.next_generation;
        let cancel = CancellationToken::new();
        let done = CancellationToken::new();
        st.workers.insert(
            id.to_string(),
            WorkerHandle { generation, cancel: cancel.clone(), done: done.clone() },
        );
        st.statuses.insert(id.to_string(), TunnelStatus::new(Phase::Connecting, text!(
            "正在建立隧道…",
            "Starting the tunnel…"
        )));
        let inner = self.clone();
        let id = id.to_string();
        self.tracker.spawn_on(
            async move {
                inner.worker_loop(&id, generation, &cancel).await;
                {
                    let mut guard = inner.lock();
                    let st = &mut *guard;
                    if st.workers.get(&id).is_some_and(|w| w.generation == generation) {
                        st.workers.remove(&id);
                    }
                    if let Some(idx) = st.find(&id) {
                        if !st.workers.contains_key(&id) {
                            let enabled = st.tunnels[idx].enabled;
                            let valid = summary_of(&mut st.summaries, &st.tunnels[idx].command).valid;
                            let idle = idle_status(valid, enabled, st.sleeping, st.online);
                            st.statuses.insert(id.clone(), idle);
                        }
                    }
                }
                inner.notify();
                done.cancel();
            },
            &self.rt,
        );
    }

    async fn worker_loop(self: &Arc<Self>, id: &str, generation: u64, cancel: &CancellationToken) {
        let mut attempt: u32 = 0;
        loop {
            if cancel.is_cancelled() {
                return;
            }
            let (command, ssh_exe) = {
                let st = self.lock();
                let Some(idx) = st.find(id) else { return };
                if !st.wants_connection(st.tunnels[idx].enabled) {
                    return;
                }
                (st.tunnels[idx].command.clone(), st.settings.ssh_executable.clone())
            };
            let Ok(parsed) = sshcmd::parse(&command) else {
                self.set_status_if_current(id, generation, TunnelStatus::error(Phase::Stopped, text!(
                    "命令需要检查",
                    "Check the command"
                ), 0));
                return;
            };

            let message = if attempt > 0 {
                text!("正在重连（第 {attempt} 次）…", "Reconnecting (attempt {attempt})…")
            } else {
                text!("正在连接…", "Connecting…")
            };
            self.set_status_if_current(
                id,
                generation,
                TunnelStatus { phase: Phase::Connecting, message, retry_count: attempt, ..Default::default() },
            );

            let on_log: LogFn = {
                let inner = Arc::downgrade(self);
                let id = id.to_string();
                Arc::new(move |line| {
                    if let Some(inner) = inner.upgrade() {
                        inner.append_log(&id, line);
                    }
                })
            };
            let proc = match (self.factory)(&parsed, &ssh_exe, self.timing.stop_grace, on_log) {
                Ok(p) => p,
                Err(e) => {
                    self.append_log(id, tr!("[{}] 启动失败: {e}", "[{}] Failed to start: {e}", timestamp()));
                    attempt += 1;
                    if !self.backoff_wait(cancel, id, generation, attempt, text!(
                        "无法启动 SSH：{e}",
                        "Could not start SSH: {e}"
                    )).await {
                        return;
                    }
                    continue;
                }
            };

            let identity = proc.identity();
            if let Some(reg) = &self.registry {
                reg.register(identity);
            }
            let mut ready = proc.ready();
            let mut done = proc.done();
            let mut connected_at: Option<Instant> = None;
            let mut early = None;
            let mut timed_out = false;

            tokio::select! {
                _ = cancel.cancelled() => {
                    self.stop_and_forget(&*proc, &mut done, identity).await;
                    return;
                }
                Some(()) = async { ready.wait_for(|r| *r).await.ok().map(|_| ()) } => {
                    connected_at = Some(Instant::now());
                    self.set_status_if_current(id, generation, TunnelStatus {
                        phase: Phase::Connected,
                        message: text!("已连接", "Connected"),
                        connected_at: now_millis(),
                        ..Default::default()
                    });
                }
                res = wait_done(&mut done) => early = Some(res),
                _ = tokio::time::sleep(self.timing.startup_timeout) => {
                    timed_out = true;
                    proc.request_stop();
                    early = Some(wait_done(&mut done).await);
                }
            }

            let result = match early {
                Some(r) => r,
                None => tokio::select! {
                    _ = cancel.cancelled() => {
                        self.stop_and_forget(&*proc, &mut done, identity).await;
                        return;
                    }
                    res = wait_done(&mut done) => res,
                },
            };
            if let Some(reg) = &self.registry {
                reg.remove(identity);
            }
            if cancel.is_cancelled() {
                return;
            }
            // A connection that stayed up long enough resets the backoff.
            if connected_at.is_some_and(|t| t.elapsed() >= self.timing.stable_duration) {
                attempt = 0;
            }
            let mut diagnostic = result.diagnostic;
            if timed_out {
                diagnostic = text!("SSH 连接超时", "SSH connection timed out");
            }
            if diagnostic.is_empty() {
                diagnostic = text!("SSH 连接已断开", "SSH connection closed");
            }
            attempt += 1;
            if !self.backoff_wait(cancel, id, generation, attempt, diagnostic).await {
                return;
            }
        }
    }

    async fn stop_and_forget(
        &self,
        proc: &dyn TunnelProcess,
        done: &mut watch::Receiver<Option<process::ProcessResult>>,
        identity: ProcessIdentity,
    ) {
        proc.request_stop();
        wait_done(done).await;
        if let Some(reg) = &self.registry {
            reg.remove(identity);
        }
    }

    async fn backoff_wait(&self, cancel: &CancellationToken, id: &str, generation: u64, attempt: u32, reason: Text) -> bool {
        let schedule = &self.timing.retry_schedule;
        let idx = (attempt.saturating_sub(1) as usize).min(schedule.len() - 1);
        let delay = schedule[idx];
        self.set_status_if_current(
            id,
            generation,
            TunnelStatus::error(Phase::Waiting, reason.then(text!(" · 自动重试中", " · Retrying")), attempt),
        );
        tokio::select! {
            _ = cancel.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
        }
    }

    fn set_status_if_current(&self, id: &str, generation: u64, status: TunnelStatus) {
        {
            let mut st = self.lock();
            if !st.workers.get(id).is_some_and(|w| w.generation == generation) {
                return;
            }
            st.statuses.insert(id.to_string(), status);
        }
        self.notify();
    }

    fn append_log(&self, id: &str, line: String) {
        let mut st = self.lock();
        let logs = st.logs.entry(id.to_string()).or_default();
        if logs.len() >= MAX_LOG_LINES {
            logs.pop_front();
        }
        logs.push_back(line);
    }
}

#[cfg(test)]
mod tests;
