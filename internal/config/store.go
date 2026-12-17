package config

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"

	"sshtunnelmanager/internal/sshcmd"
)

// Tunnel is the persisted tunnel definition, 100% schema-compatible with macOS SSHTunnelManager v2.
type Tunnel struct {
	ID      string `json:"id"`
	Name    string `json:"name,omitempty"`
	Command string `json:"command"`
	Enabled bool   `json:"enabled"`
}

// DisplayName returns custom name if set, otherwise the parsed SSH destination or fallback.
func (t Tunnel) DisplayName() string {
	if trimmed := strings.TrimSpace(t.Name); trimmed != "" {
		return trimmed
	}
	if parsed, err := sshcmd.Parse(t.Command); err == nil && parsed.Destination != "" {
		return parsed.Destination
	}
	return "未命名隧道"
}

// Settings holds Windows application preferences.
type Settings struct {
	Theme          string `json:"theme"`          // "system", "light", "dark"
	MinimizeToTray bool   `json:"minimizeToTray"` // true = close button hides to tray
	LaunchAtLogin  bool   `json:"launchAtLogin"`  // Windows Run registry entry
	SSHExecutable  string `json:"sshExecutable"`  // optional custom path to ssh.exe
}

// DefaultSettings returns polished defaults.
func DefaultSettings() Settings {
	return Settings{
		Theme:          "system",
		MinimizeToTray: true,
		LaunchAtLogin:  false,
	}
}

// Store handles atomic JSON persistence for tunnels and app settings.
type Store struct {
	mu           sync.Mutex
	dir          string
	tunnelsPath  string
	settingsPath string
}

// DefaultDir returns the per-user config directory (%APPDATA%\SSHTunnelManager on Windows).
func DefaultDir() (string, error) {
	if runtime.GOOS == "windows" {
		if appData := os.Getenv("APPDATA"); appData != "" {
			return filepath.Join(appData, "SSHTunnelManager"), nil
		}
	}
	cfgDir, err := os.UserConfigDir()
	if err != nil {
		return "", err
	}
	return filepath.Join(cfgDir, "SSHTunnelManager"), nil
}

// NewStore creates a Store backed by dir.
func NewStore(dir string) (*Store, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	return &Store{
		dir:          dir,
		tunnelsPath:  filepath.Join(dir, "tunnels.json"),
		settingsPath: filepath.Join(dir, "settings.json"),
	}, nil
}

// Dir returns the store's backing directory.
func (s *Store) Dir() string {
	return s.dir
}

// LoadTunnels reads tunnels.json, supporting seamless migration from macOS legacy v1 configs.
func (s *Store) LoadTunnels() ([]Tunnel, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	data, err := os.ReadFile(s.tunnelsPath)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return []Tunnel{}, nil
		}
		return nil, fmt.Errorf("配置加载失败，原文件未改动：%w", err)
	}

	tunnels, migrated, err := DecodeTunnelsJSON(data)
	if err != nil {
		return nil, err
	}

	if migrated {
		backupPath := filepath.Join(s.dir, "tunnels.before-command-ui.json")
		if _, statErr := os.Stat(backupPath); errors.Is(statErr, os.ErrNotExist) {
			_ = os.WriteFile(backupPath, data, 0o600)
		}
		_ = s.saveTunnelsLocked(tunnels)
	}

	return tunnels, nil
}

// SaveTunnels atomically writes tunnels.json.
func (s *Store) SaveTunnels(tunnels []Tunnel) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.saveTunnelsLocked(tunnels)
}

func (s *Store) saveTunnelsLocked(tunnels []Tunnel) error {
	if tunnels == nil {
		tunnels = []Tunnel{}
	}
	if err := checkDuplicateIDs(tunnels); err != nil {
		return err
	}
	data, err := json.MarshalIndent(tunnels, "", "  ")
	if err != nil {
		return fmt.Errorf("无法保存配置：%w", err)
	}
	data = append(data, '\n')
	return writeAtomic(s.tunnelsPath, data)
}

// LoadSettings reads settings.json or returns defaults if missing.
func (s *Store) LoadSettings() Settings {
	s.mu.Lock()
	defer s.mu.Unlock()

	def := DefaultSettings()
	data, err := os.ReadFile(s.settingsPath)
	if err != nil {
		return def
	}
	var loaded Settings
	if err := json.Unmarshal(data, &loaded); err != nil {
		return def
	}
	if loaded.Theme != "system" && loaded.Theme != "light" && loaded.Theme != "dark" {
		loaded.Theme = "system"
	}
	return loaded
}

// SaveSettings atomically persists settings.json.
func (s *Store) SaveSettings(settings Settings) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	data, err := json.MarshalIndent(settings, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')
	return writeAtomic(s.settingsPath, data)
}

// DecodeTunnelsJSON parses either current v2 command-based tunnels.json or legacy v1 macOS configs.
func DecodeTunnelsJSON(data []byte) ([]Tunnel, bool, error) {
	trimmed := strings.TrimSpace(string(data))
	if trimmed == "" {
		return []Tunnel{}, false, nil
	}

	var rawItems []json.RawMessage
	if err := json.Unmarshal(data, &rawItems); err != nil {
		return nil, false, fmt.Errorf("配置加载失败，原文件未改动：%w", err)
	}

	tunnels := make([]Tunnel, 0, len(rawItems))
	migrated := false

	for _, raw := range rawItems {
		var probe map[string]json.RawMessage
		if err := json.Unmarshal(raw, &probe); err != nil {
			return nil, false, fmt.Errorf("配置加载失败，原文件未改动：%w", err)
		}

		// Legacy wrapper item: {"kind": "divider"} or {"kind": "tunnel", "tunnel": {...}}
		if kindRaw, hasKind := probe["kind"]; hasKind {
			var kind string
			_ = json.Unmarshal(kindRaw, &kind)
			if kind == "divider" {
				migrated = true
				continue
			}
			if kind == "tunnel" {
				if inner, ok := probe["tunnel"]; ok {
					raw = inner
					if err := json.Unmarshal(raw, &probe); err != nil {
						return nil, false, fmt.Errorf("配置加载失败，原文件未改动：%w", err)
					}
					migrated = true
				}
			}
		}

		if _, hasCmd := probe["command"]; hasCmd {
			var t Tunnel
			if err := json.Unmarshal(raw, &t); err != nil {
				return nil, false, fmt.Errorf("配置加载失败，原文件未改动：%w", err)
			}
			tunnels = append(tunnels, t)
			continue
		}

		// Legacy v1 tunnel format with host, port, portMappings, etc.
		t, err := decodeLegacyTunnel(raw)
		if err != nil {
			return nil, false, err
		}
		tunnels = append(tunnels, t)
		migrated = true
	}

	if err := checkDuplicateIDs(tunnels); err != nil {
		return nil, false, err
	}
	return tunnels, migrated, nil
}

type legacyPortMapping struct {
	Kind       string `json:"kind"`
	Forward    string `json:"forward"`
	LocalHost  string `json:"localHost"`
	LocalPort  int    `json:"localPort"`
	RemoteHost string `json:"remoteHost"`
	RemotePort int    `json:"remotePort"`
}

type legacyTunnel struct {
	ID                  string              `json:"id"`
	Name                string              `json:"name"`
	Host                string              `json:"host"`
	Port                int                 `json:"port"`
	IdentityFile        string              `json:"identityFile"`
	AutoConnect         bool                `json:"autoConnect"`
	Enabled             *bool               `json:"enabled"`
	PortMappings        []legacyPortMapping `json:"portMappings"`
	Compression         bool                `json:"compression"`
	DisableTCPKeepAlive bool                `json:"disableTCPKeepAlive"`
	SkipHostKeyCheck    bool                `json:"skipHostKeyCheck"`
	ExtraSSHArguments   string              `json:"extraSSHArguments"`
	ProxyJump           string              `json:"proxyJump"`
	ConnectTimeout      int                 `json:"connectTimeout"`
	ServerAliveInterval int                 `json:"serverAliveInterval"`
	ServerAliveCountMax int                 `json:"serverAliveCountMax"`
}

func decodeLegacyTunnel(raw []byte) (Tunnel, error) {
	var lt legacyTunnel
	if err := json.Unmarshal(raw, &lt); err != nil {
		return Tunnel{}, fmt.Errorf("配置加载失败，原文件未改动：%w", err)
	}
	if strings.TrimSpace(lt.Host) == "" {
		return Tunnel{}, errors.New("旧配置缺少 host 字段，原文件未被覆盖。")
	}

	parts := []string{"ssh", "-N"}
	if lt.Port > 0 && lt.Port != 22 {
		parts = append(parts, "-p", fmt.Sprintf("%d", lt.Port))
	}
	if lt.IdentityFile != "" {
		parts = append(parts, "-i", sshcmd.QuoteArg(lt.IdentityFile), "-o", "IdentitiesOnly=yes")
	}
	if lt.ProxyJump != "" {
		parts = append(parts, "-J", sshcmd.QuoteArg(lt.ProxyJump))
	}
	if lt.Compression {
		parts = append(parts, "-C")
	}
	if lt.DisableTCPKeepAlive {
		parts = append(parts, "-o", "TCPKeepAlive=no")
	}
	if lt.SkipHostKeyCheck {
		parts = append(parts, "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null")
	}
	if lt.ConnectTimeout > 0 {
		parts = append(parts, "-o", fmt.Sprintf("ConnectTimeout=%d", lt.ConnectTimeout))
	}
	if lt.ServerAliveInterval > 0 {
		parts = append(parts, "-o", fmt.Sprintf("ServerAliveInterval=%d", lt.ServerAliveInterval))
	}
	if lt.ServerAliveCountMax > 0 {
		parts = append(parts, "-o", fmt.Sprintf("ServerAliveCountMax=%d", lt.ServerAliveCountMax))
	}

	for _, m := range lt.PortMappings {
		kind := strings.ToLower(strings.TrimSpace(m.Kind))
		if kind == "" {
			kind = strings.ToLower(strings.TrimSpace(m.Forward))
		}
		if kind == "" {
			kind = "local"
		}
		switch kind {
		case "local":
			rh := m.RemoteHost
			if rh == "" {
				rh = "localhost"
			}
			spec := fmt.Sprintf("%d:%s:%d", m.LocalPort, rh, m.RemotePort)
			if m.LocalHost != "" && m.LocalHost != "127.0.0.1" && m.LocalHost != "localhost" {
				spec = m.LocalHost + ":" + spec
			}
			parts = append(parts, "-L", spec)
		case "remote":
			lh := m.LocalHost
			if lh == "" {
				lh = "localhost"
			}
			spec := fmt.Sprintf("%d:%s:%d", m.RemotePort, lh, m.LocalPort)
			parts = append(parts, "-R", spec)
		case "dynamic":
			spec := fmt.Sprintf("%d", m.LocalPort)
			if m.LocalHost != "" && m.LocalHost != "127.0.0.1" && m.LocalHost != "localhost" {
				spec = m.LocalHost + ":" + spec
			}
			parts = append(parts, "-D", spec)
		default:
			return Tunnel{}, errors.New("旧配置包含无法识别的转发类型，原文件未被覆盖。")
		}
	}

	if extra := strings.TrimSpace(lt.ExtraSSHArguments); extra != "" {
		parts = append(parts, extra)
	}
	parts = append(parts, sshcmd.QuoteArg(lt.Host))

	enabled := lt.AutoConnect
	if lt.Enabled != nil {
		enabled = *lt.Enabled
	}

	return Tunnel{
		ID:      lt.ID,
		Name:    lt.Name,
		Command: strings.Join(parts, " "),
		Enabled: enabled,
	}, nil
}

func checkDuplicateIDs(tunnels []Tunnel) error {
	seen := make(map[string]bool, len(tunnels))
	for _, t := range tunnels {
		if t.ID == "" {
			continue
		}
		if seen[t.ID] {
			return errors.New("配置中存在重复 ID；为避免覆盖数据，已停止加载。")
		}
		seen[t.ID] = true
	}
	return nil
}

func writeAtomic(path string, data []byte) error {
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	if err := os.Rename(tmp, path); err != nil {
		// On Windows os.Rename may fail if destination exists on older filesystems; replace safely.
		_ = os.Remove(path)
		if err2 := os.Rename(tmp, path); err2 != nil {
			_ = os.Remove(tmp)
			return err2
		}
	}
	return nil
}
