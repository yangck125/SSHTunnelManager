//! Atomic JSON persistence for tunnels and settings (schema-compatible with v1.0.0).

use crate::sshcmd::quote_arg;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A persisted tunnel definition.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tunnel {
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub command: String,
    pub enabled: bool,
}

impl Tunnel {
    /// Custom name when set, otherwise the parsed SSH destination.
    #[cfg(test)]
    pub fn display_name(&self) -> String {
        let trimmed = self.name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        match crate::sshcmd::parse(&self.command) {
            Ok(parsed) => parsed.destination,
            Err(_) => tr!("未命名隧道", "Untitled tunnel"),
        }
    }
}

/// Application preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// "system", "zh" or "en".
    pub language: String,
    /// "system", "light" or "dark".
    pub theme: String,
    /// Closing the window hides it to the tray/menu bar.
    pub minimize_to_tray: bool,
    pub launch_at_login: bool,
    /// Optional custom path to the ssh executable.
    pub ssh_executable: String,
}

impl Settings {
    pub fn defaults() -> Settings {
        Settings {
            language: "system".into(),
            theme: "system".into(),
            minimize_to_tray: true,
            launch_at_login: false,
            ssh_executable: String::new(),
        }
    }

    /// Replaces unknown or missing choices with "system".
    pub fn normalize(&mut self) {
        if !matches!(self.language.as_str(), "system" | "zh" | "en") {
            self.language = "system".into();
        }
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            self.theme = "system".into();
        }
    }
}

fn load_failed(e: impl std::fmt::Display) -> String {
    tr!("配置加载失败，原文件未改动：{e}", "Could not load the configuration. The original file was not changed: {e}")
}

fn not_an_object() -> String {
    load_failed(tr!("条目不是 JSON 对象", "an entry is not a JSON object"))
}

pub struct Store {
    lock: Mutex<()>,
    dir: PathBuf,
    tunnels_path: PathBuf,
    settings_path: PathBuf,
}

/// Per-user config directory (`%APPDATA%\SSHTunnelManager` on Windows).
pub fn default_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(app_data) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(app_data).join("SSHTunnelManager"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home).join("Library/Application Support/SSHTunnelManager"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(xdg).join("SSHTunnelManager"));
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home).join(".config/SSHTunnelManager"));
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "no configuration directory"))
}

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Store> {
        let dir = dir.into();
        create_private_dir(&dir)?;
        Ok(Store {
            lock: Mutex::new(()),
            tunnels_path: dir.join("tunnels.json"),
            settings_path: dir.join("settings.json"),
            dir,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reads tunnels.json, migrating legacy macOS v1 configs (with a one-time backup).
    pub fn load_tunnels(&self) -> Result<Vec<Tunnel>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = match fs::read(&self.tunnels_path) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(load_failed(e)),
        };
        let (tunnels, migrated) = decode_tunnels_json(&data)?;
        if migrated {
            let backup = self.dir.join("tunnels.before-command-ui.json");
            if !backup.exists() {
                let _ = write_private(&backup, &data);
            }
            let _ = self.save_tunnels_locked(&tunnels);
        }
        Ok(tunnels)
    }

    pub fn save_tunnels(&self, tunnels: &[Tunnel]) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.save_tunnels_locked(tunnels)
    }

    fn save_tunnels_locked(&self, tunnels: &[Tunnel]) -> Result<(), String> {
        check_duplicate_ids(tunnels)?;
        let mut data = serde_json::to_vec_pretty(tunnels).map_err(|e| tr!(
            "无法保存配置：{e}",
            "Could not save the configuration: {e}"
        ))?;
        data.push(b'\n');
        write_atomic(&self.tunnels_path, &data).map_err(|e| tr!(
            "无法保存配置：{e}",
            "Could not save the configuration: {e}"
        ))
    }

    /// Reads settings.json, or defaults when missing or unreadable.
    pub fn load_settings(&self) -> Settings {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(data) = fs::read(&self.settings_path) else {
            return Settings::defaults();
        };
        match serde_json::from_slice::<Settings>(&data) {
            Ok(mut loaded) => {
                loaded.normalize();
                loaded
            }
            Err(_) => Settings::defaults(),
        }
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
        data.push(b'\n');
        write_atomic(&self.settings_path, &data).map_err(|e| e.to_string())
    }
}

/// Parses current command-based tunnels.json or legacy v1 configs. The flag reports migration.
pub fn decode_tunnels_json(data: &[u8]) -> Result<(Vec<Tunnel>, bool), String> {
    if data.iter().all(u8::is_ascii_whitespace) {
        return Ok((Vec::new(), false));
    }
    let items: Option<Vec<Value>> = serde_json::from_slice(data).map_err(load_failed)?;
    let items = items.unwrap_or_default();
    let mut tunnels = Vec::with_capacity(items.len());
    let mut migrated = false;

    for mut raw in items {
        if raw.is_null() {
            raw = Value::Object(Default::default());
        }
        if !raw.is_object() {
            return Err(not_an_object());
        }
        // Legacy wrapper items: {"kind":"divider"} or {"kind":"tunnel","tunnel":{...}}.
        match raw.get("kind").and_then(Value::as_str) {
            Some("divider") => {
                migrated = true;
                continue;
            }
            Some("tunnel") => {
                if let Some(inner) = raw.get("tunnel") {
                    let inner = if inner.is_null() { Value::Object(Default::default()) } else { inner.clone() };
                    if !inner.is_object() {
                        return Err(not_an_object());
                    }
                    raw = inner;
                    migrated = true;
                }
            }
            _ => {}
        }

        if raw.get("command").is_some() {
            let tunnel: Tunnel = serde_json::from_value(raw).map_err(load_failed)?;
            tunnels.push(tunnel);
            continue;
        }
        tunnels.push(decode_legacy_tunnel(raw)?);
        migrated = true;
    }

    check_duplicate_ids(&tunnels)?;
    Ok((tunnels, migrated))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct LegacyPortMapping {
    kind: String,
    forward: String,
    local_host: String,
    local_port: i64,
    remote_host: String,
    remote_port: i64,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct LegacyTunnel {
    id: String,
    name: String,
    host: String,
    port: i64,
    identity_file: String,
    auto_connect: bool,
    enabled: Option<bool>,
    port_mappings: Vec<LegacyPortMapping>,
    compression: bool,
    #[serde(rename = "disableTCPKeepAlive")]
    disable_tcp_keep_alive: bool,
    skip_host_key_check: bool,
    #[serde(rename = "extraSSHArguments")]
    extra_ssh_arguments: String,
    proxy_jump: String,
    connect_timeout: i64,
    server_alive_interval: i64,
    server_alive_count_max: i64,
}

fn decode_legacy_tunnel(raw: Value) -> Result<Tunnel, String> {
    let lt: LegacyTunnel = serde_json::from_value(raw).map_err(load_failed)?;
    if lt.host.trim().is_empty() {
        return Err(tr!(
            "旧配置缺少 host 字段，原文件未被覆盖。",
            "The old configuration has no host field. The original file was not changed."
        ));
    }
    let mut parts: Vec<String> = vec!["ssh".into(), "-N".into()];
    let mut push = |items: &[&str]| parts.extend(items.iter().map(|s| s.to_string()));
    if lt.port > 0 && lt.port != 22 {
        push(&["-p", &lt.port.to_string()]);
    }
    if !lt.identity_file.is_empty() {
        push(&["-i", &quote_arg(&lt.identity_file), "-o", "IdentitiesOnly=yes"]);
    }
    if !lt.proxy_jump.is_empty() {
        push(&["-J", &quote_arg(&lt.proxy_jump)]);
    }
    if lt.compression {
        push(&["-C"]);
    }
    if lt.disable_tcp_keep_alive {
        push(&["-o", "TCPKeepAlive=no"]);
    }
    if lt.skip_host_key_check {
        push(&["-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null"]);
    }
    if lt.connect_timeout > 0 {
        push(&["-o", &format!("ConnectTimeout={}", lt.connect_timeout)]);
    }
    if lt.server_alive_interval > 0 {
        push(&["-o", &format!("ServerAliveInterval={}", lt.server_alive_interval)]);
    }
    if lt.server_alive_count_max > 0 {
        push(&["-o", &format!("ServerAliveCountMax={}", lt.server_alive_count_max)]);
    }

    let is_default_local = |h: &str| h.is_empty() || h == "127.0.0.1" || h == "localhost";
    for m in &lt.port_mappings {
        let mut kind = m.kind.trim().to_lowercase();
        if kind.is_empty() {
            kind = m.forward.trim().to_lowercase();
        }
        if kind.is_empty() {
            kind = "local".into();
        }
        match kind.as_str() {
            "local" => {
                let rh = if m.remote_host.is_empty() { "localhost" } else { &m.remote_host };
                let mut spec = format!("{}:{}:{}", m.local_port, rh, m.remote_port);
                if !is_default_local(&m.local_host) {
                    spec = format!("{}:{spec}", m.local_host);
                }
                push(&["-L", &spec]);
            }
            "remote" => {
                let lh = if m.local_host.is_empty() { "localhost" } else { &m.local_host };
                push(&["-R", &format!("{}:{}:{}", m.remote_port, lh, m.local_port)]);
            }
            "dynamic" => {
                let mut spec = m.local_port.to_string();
                if !is_default_local(&m.local_host) {
                    spec = format!("{}:{spec}", m.local_host);
                }
                push(&["-D", &spec]);
            }
            _ => return Err(tr!(
                "旧配置包含无法识别的转发类型，原文件未被覆盖。",
                "The old configuration contains an unknown forwarding type. The original file was not changed."
            )),
        }
    }
    let extra = lt.extra_ssh_arguments.trim();
    if !extra.is_empty() {
        push(&[extra]);
    }
    push(&[&quote_arg(&lt.host)]);

    Ok(Tunnel {
        id: lt.id,
        name: lt.name,
        command: parts.join(" "),
        enabled: lt.enabled.unwrap_or(lt.auto_connect),
    })
}

fn check_duplicate_ids(tunnels: &[Tunnel]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::with_capacity(tunnels.len());
    for t in tunnels {
        if !t.id.is_empty() && !seen.insert(t.id.as_str()) {
            return Err(tr!(
                "配置中存在重复 ID；为避免覆盖数据，已停止加载。",
                "The configuration contains duplicate IDs. Loading was stopped to avoid overwriting data."
            ));
        }
    }
    Ok(())
}

pub(crate) fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    io::Write::write_all(&mut options.open(path)?, data)
}

/// Writes to a temp file then renames over the target (replace-existing on Windows too).
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    write_private(&tmp, data)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use tests::temp_dir;

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn temp_dir(tag: &str) -> PathBuf {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        let dir = std::env::temp_dir().join(format!("stm-test-{tag}-{:x}", u64::from_le_bytes(bytes)));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn store_save_and_load() {
        let dir = temp_dir("store");
        let store = Store::new(&dir).unwrap();
        let input = vec![
            Tunnel { id: "1111".into(), name: "Prod DB".into(), command: "ssh -N -L 15432:localhost:5432 ops@prod".into(), enabled: true },
            Tunnel { id: "2222".into(), name: String::new(), command: "ssh -N -D 1080 jump".into(), enabled: false },
        ];
        store.save_tunnels(&input).unwrap();
        let out = store.load_tunnels().unwrap();
        assert_eq!(out, input);
        assert_eq!(out[1].display_name(), "jump");
        // Same on-disk shape as before: name omitted when empty, two-space indent.
        let text = fs::read_to_string(dir.join("tunnels.json")).unwrap();
        assert!(text.contains("  {\n    \"id\": \"2222\",\n    \"command\""), "{text}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_migration() {
        let dir = temp_dir("legacy");
        let legacy = r#"[
          {"kind":"divider"},
          {"kind":"tunnel","tunnel":{
            "id":"abc-1","name":"Legacy Web","host":"dev@example.com","port":2222,"autoConnect":true,
            "portMappings":[{"kind":"local","localPort":8080,"remoteHost":"127.0.0.1","remotePort":3000}]
          }}
        ]"#;
        fs::write(dir.join("tunnels.json"), legacy).unwrap();
        let store = Store::new(&dir).unwrap();
        let tunnels = store.load_tunnels().unwrap();
        assert_eq!(tunnels.len(), 1);
        assert_eq!(tunnels[0].command, "ssh -N -p 2222 -L 8080:127.0.0.1:3000 dev@example.com");
        assert!(tunnels[0].enabled);
        assert!(dir.join("tunnels.before-command-ui.json").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_duplicate_ids_and_bad_json() {
        assert!(decode_tunnels_json(br#"[{"id":"a","command":"x"},{"id":"a","command":"y"}]"#).is_err());
        assert!(decode_tunnels_json(b"{").is_err());
        assert_eq!(decode_tunnels_json(b"null").unwrap().0.len(), 0);
        assert_eq!(decode_tunnels_json(b"  ").unwrap().0.len(), 0);
    }

    #[test]
    fn settings_defaults_and_partial_files() {
        let dir = temp_dir("settings");
        let store = Store::new(&dir).unwrap();
        assert_eq!(store.load_settings(), Settings::defaults());
        fs::write(dir.join("settings.json"), r#"{"theme":"neon"}"#).unwrap();
        let loaded = store.load_settings();
        assert_eq!(loaded.theme, "system");
        assert!(!loaded.minimize_to_tray);
        let _ = fs::remove_dir_all(dir);
    }
}

