package manager

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"

	"sshtunnelmanager/internal/autostart"
	"sshtunnelmanager/internal/config"
	"sshtunnelmanager/internal/process"
	"sshtunnelmanager/internal/sshcmd"
)

// Phase represents the lifecycle state of a tunnel.
type Phase string

const (
	PhaseStopped    Phase = "stopped"
	PhaseConnecting Phase = "connecting"
	PhaseConnected  Phase = "connected"
	PhaseWaiting    Phase = "waiting"
	PhaseStopping   Phase = "stopping"
)

// TunnelStatus describes the live runtime state of one tunnel.
type TunnelStatus struct {
	Phase       Phase  `json:"phase"`
	Message     string `json:"message,omitempty"`
	IsError     bool   `json:"isError,omitempty"`
	ConnectedAt int64  `json:"connectedAt,omitempty"` // unix ms
	RetryCount  int    `json:"retryCount,omitempty"`
}

// TunnelView combines persisted Tunnel data, parsed SSH summary, and live status for the UI & Tray.
type TunnelView struct {
	ID          string         `json:"id"`
	Name        string         `json:"name"`
	DisplayName string         `json:"displayName"`
	Command     string         `json:"command"`
	Enabled     bool           `json:"enabled"`
	Summary     sshcmd.Summary `json:"summary"`
	Status      TunnelStatus   `json:"status"`
	LogCount    int            `json:"logCount"`
}

// SSHInfo reports whether ssh.exe is installed and reachable.
type SSHInfo struct {
	Available bool   `json:"available"`
	Path      string `json:"path"`
}

// Snapshot is the complete state sent to UI clients and Tray subscribers.
type Snapshot struct {
	Tunnels        []TunnelView    `json:"tunnels"`
	Settings       config.Settings `json:"settings"`
	SSH            SSHInfo         `json:"ssh"`
	Online         bool            `json:"online"`
	ConnectedCount int             `json:"connectedCount"`
	ActiveCount    int             `json:"activeCount"`
	ErrorMessage   string          `json:"errorMessage,omitempty"`
	ConfigDir      string          `json:"configDir"`
	Version        string          `json:"version"`
}

// Timing tunes startup timeout and backoff intervals.
type Timing struct {
	StartupTimeout time.Duration
	StopGrace      time.Duration
	RetrySchedule  []time.Duration
	StableDuration time.Duration
}

// DefaultTiming returns production timing parameters.
func DefaultTiming() Timing {
	return Timing{
		StartupTimeout: 15 * time.Second,
		StopGrace:      2 * time.Second,
		RetrySchedule: []time.Duration{
			1 * time.Second,
			2 * time.Second,
			4 * time.Second,
			8 * time.Second,
			15 * time.Second,
			30 * time.Second,
		},
		StableDuration: 15 * time.Second,
	}
}

// ProcessFactory spawns a TunnelProcess for a parsed SSHCommand.
type ProcessFactory func(cmd *sshcmd.SSHCommand, sshExe string, stopGrace time.Duration, onLog func(string)) (process.TunnelProcess, error)

type workerHandle struct {
	gen    uint64
	cancel context.CancelFunc
	done   chan struct{}
}

// TunnelManager coordinates tunnel persistence, subprocesses, reconnects, and live subscribers.
type TunnelManager struct {
	mu           sync.Mutex
	store        *config.Store
	registry     *process.Registry
	factory      ProcessFactory
	timing       Timing
	version      string
	tunnels      []config.Tunnel
	settings     config.Settings
	statuses     map[string]TunnelStatus
	logs         map[string][]string
	workers      map[string]*workerHandle
	workerGroup  sync.WaitGroup
	nextGen      uint64
	online       bool
	sleeping     bool
	shuttingDown bool
	isLoaded     bool
	errorMessage string

	subMu       sync.Mutex
	subscribers map[int]func(Snapshot)
	nextSubID   int
}

// New creates a new TunnelManager backed by store.
func New(store *config.Store, version string) (*TunnelManager, error) {
	reg, err := process.NewRegistry(store.Dir())
	if err != nil {
		return nil, err
	}
	return NewWithOptions(store, reg, DefaultTiming(), defaultFactory, version), nil
}

// NewWithOptions creates a TunnelManager with custom timing and process factory (useful for tests).
func NewWithOptions(store *config.Store, reg *process.Registry, timing Timing, factory ProcessFactory, version string) *TunnelManager {
	if factory == nil {
		factory = defaultFactory
	}
	if len(timing.RetrySchedule) == 0 {
		timing.RetrySchedule = DefaultTiming().RetrySchedule
	}
	if timing.StartupTimeout <= 0 {
		timing.StartupTimeout = 15 * time.Second
	}
	if timing.StopGrace <= 0 {
		timing.StopGrace = 2 * time.Second
	}
	if timing.StableDuration <= 0 {
		timing.StableDuration = 15 * time.Second
	}
	return &TunnelManager{
		store:       store,
		registry:    reg,
		factory:     factory,
		timing:      timing,
		version:     version,
		statuses:    make(map[string]TunnelStatus),
		logs:        make(map[string][]string),
		workers:     make(map[string]*workerHandle),
		online:      true,
		subscribers: make(map[int]func(Snapshot)),
	}
}

func defaultFactory(cmd *sshcmd.SSHCommand, sshExe string, stopGrace time.Duration, onLog func(string)) (process.TunnelProcess, error) {
	return process.StartSSH(process.StartOptions{
		Executable:     sshExe,
		Args:           cmd.ExecutionArgs(),
		RemoteForwards: cmd.RemoteCount,
		StopGrace:      stopGrace,
		OnLog:          onLog,
	})
}

// Start recovers orphaned processes, loads configuration, and starts all enabled tunnels.
func (m *TunnelManager) Start() error {
	if m.registry != nil {
		_ = m.registry.Recover()
	}

	settings := m.store.LoadSettings()
	// Sync registry autostart truth on Windows.
	if autostart.IsEnabled() {
		settings.LaunchAtLogin = true
	}

	tunnels, err := m.store.LoadTunnels()

	m.mu.Lock()
	m.settings = settings
	if err != nil {
		m.errorMessage = err.Error()
		m.isLoaded = false
		m.mu.Unlock()
		m.broadcast()
		return err
	}
	// Ensure every loaded tunnel has a non-empty ID.
	changed := false
	for i := range tunnels {
		if strings.TrimSpace(tunnels[i].ID) == "" {
			tunnels[i].ID = newUUID()
			changed = true
		}
	}
	if changed {
		_ = m.store.SaveTunnels(tunnels)
	}
	m.tunnels = tunnels
	m.isLoaded = true
	m.errorMessage = ""

	for _, t := range m.tunnels {
		m.reconcileLocked(t.ID)
	}
	m.mu.Unlock()

	m.broadcast()
	return nil
}

// Subscribe registers a callback invoked whenever state changes. Returns an unsubscribe func.
func (m *TunnelManager) Subscribe(fn func(Snapshot)) func() {
	m.subMu.Lock()
	id := m.nextSubID
	m.nextSubID++
	m.subscribers[id] = fn
	m.subMu.Unlock()

	return func() {
		m.subMu.Lock()
		delete(m.subscribers, id)
		m.subMu.Unlock()
	}
}

func (m *TunnelManager) broadcast() {
	snap := m.Snapshot()
	m.subMu.Lock()
	cbs := make([]func(Snapshot), 0, len(m.subscribers))
	for _, cb := range m.subscribers {
		cbs = append(cbs, cb)
	}
	m.subMu.Unlock()

	for _, cb := range cbs {
		cb(snap)
	}
}

// Snapshot returns a consistent, UI-ready view of the manager's state.
func (m *TunnelManager) Snapshot() Snapshot {
	m.mu.Lock()
	defer m.mu.Unlock()

	sshPath, sshOK := process.FindSSHExecutable(m.settings.SSHExecutable)

	views := make([]TunnelView, 0, len(m.tunnels))
	connectedCount := 0
	activeCount := 0

	for _, t := range m.tunnels {
		st, ok := m.statuses[t.ID]
		if !ok {
			st = m.idleStatusLocked(t)
		}
		if st.Phase == PhaseConnected {
			connectedCount++
		}
		if t.Enabled {
			activeCount++
		}
		views = append(views, TunnelView{
			ID:          t.ID,
			Name:        t.Name,
			DisplayName: t.DisplayName(),
			Command:     t.Command,
			Enabled:     t.Enabled,
			Summary:     sshcmd.Summarize(t.Command),
			Status:      st,
			LogCount:    len(m.logs[t.ID]),
		})
	}

	return Snapshot{
		Tunnels:        views,
		Settings:       m.settings,
		SSH:            SSHInfo{Available: sshOK, Path: sshPath},
		Online:         m.online,
		ConnectedCount: connectedCount,
		ActiveCount:    activeCount,
		ErrorMessage:   m.errorMessage,
		ConfigDir:      m.store.Dir(),
		Version:        m.version,
	}
}

// Logs returns the recent captured stderr/lifecycle log lines for a tunnel.
func (m *TunnelManager) Logs(id string) []string {
	m.mu.Lock()
	defer m.mu.Unlock()
	src := m.logs[id]
	out := make([]string, len(src))
	copy(out, src)
	return out
}

// ClearLogs clears stored log lines for a tunnel.
func (m *TunnelManager) ClearLogs(id string) {
	m.mu.Lock()
	delete(m.logs, id)
	m.mu.Unlock()
	m.broadcast()
}

// Save creates or updates a tunnel after validating its SSH command.
func (m *TunnelManager) Save(command, name, replacingID string, enableAfterSave *bool) (string, error) {
	trimmedCmd := strings.TrimSpace(command)
	if _, err := sshcmd.Parse(trimmedCmd); err != nil {
		return "", err
	}
	trimmedName := strings.TrimSpace(name)

	m.mu.Lock()
	if !m.isLoaded || m.shuttingDown {
		m.mu.Unlock()
		return "", errors.New("配置尚未加载。")
	}

	var targetID string
	var restartOld *workerHandle

	if replacingID != "" {
		idx := m.findIndexLocked(replacingID)
		if idx < 0 {
			m.mu.Unlock()
			return "", errors.New("未找到要更新的隧道。")
		}
		old := m.tunnels[idx]
		updated := old
		updated.Name = trimmedName
		updated.Command = trimmedCmd
		if enableAfterSave != nil {
			updated.Enabled = *enableAfterSave
		}
		next := make([]config.Tunnel, len(m.tunnels))
		copy(next, m.tunnels)
		next[idx] = updated

		if err := m.store.SaveTunnels(next); err != nil {
			m.mu.Unlock()
			return "", err
		}
		m.tunnels = next
		targetID = updated.ID

		// If command changed while running, cancel existing worker so a fresh one starts.
		if old.Command != updated.Command {
			if w, ok := m.workers[targetID]; ok {
				restartOld = w
				delete(m.workers, targetID)
				w.cancel()
			}
			delete(m.logs, targetID)
		}
	} else {
		enabled := false
		if enableAfterSave != nil {
			enabled = *enableAfterSave
		}
		t := config.Tunnel{
			ID:      newUUID(),
			Name:    trimmedName,
			Command: trimmedCmd,
			Enabled: enabled,
		}
		next := append(append([]config.Tunnel(nil), m.tunnels...), t)
		if err := m.store.SaveTunnels(next); err != nil {
			m.mu.Unlock()
			return "", err
		}
		m.tunnels = next
		targetID = t.ID
	}

	if restartOld != nil {
		m.statuses[targetID] = TunnelStatus{Phase: PhaseStopping, Message: "正在应用新配置…"}
		m.mu.Unlock()
		m.broadcast()
		go func() {
			<-restartOld.done
			m.mu.Lock()
			m.reconcileLocked(targetID)
			m.mu.Unlock()
			m.broadcast()
		}()
		return targetID, nil
	}

	m.reconcileLocked(targetID)
	m.mu.Unlock()
	m.broadcast()
	return targetID, nil
}

// SetEnabled toggles a tunnel on or off and persists the setting.
func (m *TunnelManager) SetEnabled(id string, enabled bool) error {
	m.mu.Lock()
	if !m.isLoaded || m.shuttingDown {
		m.mu.Unlock()
		return errors.New("配置尚未加载。")
	}
	idx := m.findIndexLocked(id)
	if idx < 0 {
		m.mu.Unlock()
		return errors.New("未找到该隧道。")
	}
	if m.tunnels[idx].Enabled == enabled {
		m.reconcileLocked(id)
		m.mu.Unlock()
		m.broadcast()
		return nil
	}

	next := make([]config.Tunnel, len(m.tunnels))
	copy(next, m.tunnels)
	next[idx].Enabled = enabled
	if err := m.store.SaveTunnels(next); err != nil {
		m.mu.Unlock()
		return err
	}
	m.tunnels = next
	m.reconcileLocked(id)
	m.mu.Unlock()
	m.broadcast()
	return nil
}

// Reconnect forces an enabled tunnel to restart immediately.
func (m *TunnelManager) Reconnect(id string) error {
	m.mu.Lock()
	if m.shuttingDown {
		m.mu.Unlock()
		return errors.New("程序正在退出。")
	}
	idx := m.findIndexLocked(id)
	if idx < 0 {
		m.mu.Unlock()
		return errors.New("未找到该隧道。")
	}
	if !m.tunnels[idx].Enabled {
		m.tunnels[idx].Enabled = true
		_ = m.store.SaveTunnels(m.tunnels)
	}
	old := m.workers[id]
	if old != nil {
		delete(m.workers, id)
		old.cancel()
		m.statuses[id] = TunnelStatus{Phase: PhaseStopping, Message: "正在重新连接…"}
		m.mu.Unlock()
		m.broadcast()
		go func() {
			<-old.done
			m.mu.Lock()
			m.reconcileLocked(id)
			m.mu.Unlock()
			m.broadcast()
		}()
		return nil
	}
	m.reconcileLocked(id)
	m.mu.Unlock()
	m.broadcast()
	return nil
}

// ConnectAll enables all valid tunnels.
func (m *TunnelManager) ConnectAll() error {
	m.mu.Lock()
	if !m.isLoaded || m.shuttingDown {
		m.mu.Unlock()
		return errors.New("配置尚未加载。")
	}
	next := make([]config.Tunnel, len(m.tunnels))
	copy(next, m.tunnels)
	for i := range next {
		if _, err := sshcmd.Parse(next[i].Command); err == nil {
			next[i].Enabled = true
		}
	}
	if err := m.store.SaveTunnels(next); err != nil {
		m.mu.Unlock()
		return err
	}
	m.tunnels = next
	for _, t := range m.tunnels {
		m.reconcileLocked(t.ID)
	}
	m.mu.Unlock()
	m.broadcast()
	return nil
}

// DisconnectAll disables all tunnels and releases their ports.
func (m *TunnelManager) DisconnectAll() error {
	m.mu.Lock()
	if !m.isLoaded {
		m.mu.Unlock()
		return errors.New("配置尚未加载。")
	}
	next := make([]config.Tunnel, len(m.tunnels))
	copy(next, m.tunnels)
	for i := range next {
		next[i].Enabled = false
	}
	if err := m.store.SaveTunnels(next); err != nil {
		m.mu.Unlock()
		return err
	}
	m.tunnels = next
	for _, t := range m.tunnels {
		m.reconcileLocked(t.ID)
	}
	m.mu.Unlock()
	m.broadcast()
	return nil
}

// Delete removes a tunnel and terminates its SSH process if active.
func (m *TunnelManager) Delete(id string) error {
	m.mu.Lock()
	if !m.isLoaded {
		m.mu.Unlock()
		return errors.New("配置尚未加载。")
	}
	idx := m.findIndexLocked(id)
	if idx < 0 {
		m.mu.Unlock()
		return nil
	}
	next := make([]config.Tunnel, 0, len(m.tunnels)-1)
	next = append(next, m.tunnels[:idx]...)
	next = append(next, m.tunnels[idx+1:]...)

	if err := m.store.SaveTunnels(next); err != nil {
		m.mu.Unlock()
		return err
	}
	m.tunnels = next
	if w, ok := m.workers[id]; ok {
		delete(m.workers, id)
		w.cancel()
	}
	delete(m.statuses, id)
	delete(m.logs, id)
	m.mu.Unlock()
	m.broadcast()
	return nil
}

func (m *TunnelManager) MoveTunnel(id, targetID string, after bool) error {
	m.mu.Lock()
	from, to := m.findIndexLocked(id), m.findIndexLocked(targetID)
	if !m.isLoaded || from < 0 || to < 0 {
		m.mu.Unlock()
		return errors.New("隧道列表已变更，请重新排序。")
	}
	if from != to {
		if after {
			to++
		}
		if from < to {
			to--
		}
	}
	if from == to {
		m.mu.Unlock()
		return nil
	}
	next := append([]config.Tunnel(nil), m.tunnels...)
	if from < to {
		copy(next[from:to], next[from+1:to+1])
	} else {
		copy(next[to+1:from+1], next[to:from])
	}
	next[to] = m.tunnels[from]
	if err := m.store.SaveTunnels(next); err != nil {
		m.mu.Unlock()
		return err
	}
	m.tunnels = next
	m.mu.Unlock()
	m.broadcast()
	return nil
}

// UpdateSettings saves app preferences and applies Windows autostart if changed.
func (m *TunnelManager) UpdateSettings(next config.Settings) error {
	if next.Theme != "system" && next.Theme != "light" && next.Theme != "dark" {
		next.Theme = "system"
	}
	next.SSHExecutable = strings.TrimSpace(next.SSHExecutable)

	m.mu.Lock()
	prevAuto := m.settings.LaunchAtLogin
	m.mu.Unlock()

	if next.LaunchAtLogin != prevAuto {
		if err := autostart.SetEnabled(next.LaunchAtLogin); err != nil {
			return fmt.Errorf("无法更新开机自启设置：%w", err)
		}
	}

	if err := m.store.SaveSettings(next); err != nil {
		return err
	}

	m.mu.Lock()
	m.settings = next
	m.mu.Unlock()
	m.broadcast()
	return nil
}

// ImportTunnels imports a tunnels.json payload (including macOS v1 or v2 configs).
func (m *TunnelManager) ImportTunnels(data []byte, replace bool) (int, error) {
	imported, _, err := config.DecodeTunnelsJSON(data)
	if err != nil {
		return 0, err
	}

	m.mu.Lock()
	defer func() {
		m.broadcast()
	}()

	var next []config.Tunnel
	existingIDs := make(map[string]bool)
	if !replace {
		next = append(next, m.tunnels...)
		for _, t := range m.tunnels {
			existingIDs[t.ID] = true
		}
	} else {
		for _, w := range m.workers {
			w.cancel()
		}
		m.workers = make(map[string]*workerHandle)
		m.statuses = make(map[string]TunnelStatus)
		m.logs = make(map[string][]string)
	}

	for _, t := range imported {
		if t.ID == "" || existingIDs[t.ID] {
			t.ID = newUUID()
		}
		existingIDs[t.ID] = true
		// Safety: imported tunnels start disabled unless user enables them, preventing port surprises.
		t.Enabled = false
		next = append(next, t)
	}

	if err := m.store.SaveTunnels(next); err != nil {
		m.mu.Unlock()
		return 0, err
	}
	m.tunnels = next
	m.isLoaded = true
	m.errorMessage = ""
	for _, t := range m.tunnels {
		m.reconcileLocked(t.ID)
	}
	m.mu.Unlock()
	return len(imported), nil
}

// ExportTunnels returns formatted JSON of the current tunnel list.
func (m *TunnelManager) ExportTunnels() ([]byte, error) {
	m.mu.Lock()
	tunnels := make([]config.Tunnel, len(m.tunnels))
	copy(tunnels, m.tunnels)
	m.mu.Unlock()
	return json.MarshalIndent(tunnels, "", "  ")
}

// SetOnline updates network availability and reconciles all tunnels.
func (m *TunnelManager) SetOnline(available bool) {
	m.mu.Lock()
	if m.online == available {
		m.mu.Unlock()
		return
	}
	m.online = available
	for _, t := range m.tunnels {
		m.reconcileLocked(t.ID)
	}
	m.mu.Unlock()
	m.broadcast()
}

// SetSleeping pauses tunnels before system sleep and restores them upon wake.
func (m *TunnelManager) SetSleeping(sleeping bool) {
	m.mu.Lock()
	if m.sleeping == sleeping {
		m.mu.Unlock()
		return
	}
	m.sleeping = sleeping
	for _, t := range m.tunnels {
		m.reconcileLocked(t.ID)
	}
	m.mu.Unlock()
	m.broadcast()
}

// Shutdown cleanly stops all active SSH processes and waits for them to exit.
func (m *TunnelManager) Shutdown() {
	m.mu.Lock()
	if !m.shuttingDown {
		m.shuttingDown = true
		for id, worker := range m.workers {
			m.statuses[id] = TunnelStatus{Phase: PhaseStopping, Message: "正在释放端口…"}
			worker.cancel()
		}
	}
	m.mu.Unlock()
	m.workerGroup.Wait()
}

func (m *TunnelManager) findIndexLocked(id string) int {
	for i := range m.tunnels {
		if m.tunnels[i].ID == id {
			return i
		}
	}
	return -1
}

func (m *TunnelManager) wantsConnectionLocked(t config.Tunnel) bool {
	return t.Enabled && m.online && !m.sleeping && !m.shuttingDown
}

func (m *TunnelManager) idleStatusLocked(t config.Tunnel) TunnelStatus {
	if _, err := sshcmd.Parse(t.Command); err != nil {
		return TunnelStatus{Phase: PhaseStopped, Message: "命令需要检查", IsError: true}
	}
	if t.Enabled {
		if m.sleeping {
			return TunnelStatus{Phase: PhaseWaiting, Message: "系统休眠中"}
		}
		if !m.online {
			return TunnelStatus{Phase: PhaseWaiting, Message: "等待网络恢复"}
		}
	}
	return TunnelStatus{Phase: PhaseStopped}
}

func (m *TunnelManager) reconcileLocked(id string) {
	idx := m.findIndexLocked(id)
	if idx < 0 {
		return
	}
	t := m.tunnels[idx]

	if m.wantsConnectionLocked(t) {
		if _, err := sshcmd.Parse(t.Command); err != nil {
			if w, ok := m.workers[id]; ok {
				delete(m.workers, id)
				w.cancel()
			}
			m.statuses[id] = TunnelStatus{Phase: PhaseStopped, Message: "命令需要检查", IsError: true}
			return
		}
		if _, running := m.workers[id]; !running {
			m.launchWorkerLocked(id)
		}
		return
	}

	if w, ok := m.workers[id]; ok {
		delete(m.workers, id)
		m.statuses[id] = TunnelStatus{Phase: PhaseStopping, Message: "正在释放端口…"}
		w.cancel()
		return
	}
	m.statuses[id] = m.idleStatusLocked(t)
}

func (m *TunnelManager) launchWorkerLocked(id string) {
	ctx, cancel := context.WithCancel(context.Background())
	m.nextGen++
	gen := m.nextGen
	done := make(chan struct{})
	m.workers[id] = &workerHandle{gen: gen, cancel: cancel, done: done}
	m.statuses[id] = TunnelStatus{Phase: PhaseConnecting, Message: "正在建立隧道…"}

	m.workerGroup.Add(1)
	go m.runWorker(ctx, id, gen, done)
}

func (m *TunnelManager) runWorker(ctx context.Context, id string, gen uint64, done chan struct{}) {
	defer m.workerGroup.Done()
	defer func() {
		m.mu.Lock()
		if cur, ok := m.workers[id]; ok && cur.gen == gen {
			delete(m.workers, id)
		}
		if idx := m.findIndexLocked(id); idx >= 0 {
			if _, hasNew := m.workers[id]; !hasNew {
				m.statuses[id] = m.idleStatusLocked(m.tunnels[idx])
			}
		}
		m.mu.Unlock()
		m.broadcast()
		close(done)
	}()

	attempt := 0
	for {
		if ctx.Err() != nil {
			return
		}

		m.mu.Lock()
		idx := m.findIndexLocked(id)
		if idx < 0 || !m.wantsConnectionLocked(m.tunnels[idx]) {
			m.mu.Unlock()
			return
		}
		t := m.tunnels[idx]
		sshExe := m.settings.SSHExecutable
		m.mu.Unlock()

		parsed, err := sshcmd.Parse(t.Command)
		if err != nil {
			m.setStatusIfCurrent(id, gen, TunnelStatus{Phase: PhaseStopped, Message: "命令需要检查", IsError: true})
			return
		}

		msg := "正在连接…"
		if attempt > 0 {
			msg = fmt.Sprintf("正在重连（第 %d 次）…", attempt)
		}
		m.setStatusIfCurrent(id, gen, TunnelStatus{Phase: PhaseConnecting, Message: msg, RetryCount: attempt})

		proc, err := m.factory(parsed, sshExe, m.timing.StopGrace, func(line string) {
			m.appendLog(id, line)
		})
		if err != nil {
			m.appendLog(id, fmt.Sprintf("[%s] 启动失败: %v", time.Now().Format("15:04:05"), err))
			attempt++
			if !m.backoffWait(ctx, id, gen, attempt, "无法启动 SSH："+err.Error()) {
				return
			}
			continue
		}

		procID := proc.Identity()
		if m.registry != nil {
			_ = m.registry.Register(procID)
		}

		waitCh := make(chan process.ProcessResult, 1)
		go func() {
			waitCh <- proc.Wait()
		}()

		// Wait until ready, early exit, startup timeout, or cancellation.
		startupTimer := time.NewTimer(m.timing.StartupTimeout)
		var connectedAt time.Time
		var earlyRes *process.ProcessResult
		timedOut := false

		select {
		case <-ctx.Done():
			startupTimer.Stop()
			proc.Stop()
			<-waitCh
			if m.registry != nil {
				m.registry.Remove(procID)
			}
			return
		case <-proc.Ready():
			startupTimer.Stop()
			connectedAt = time.Now()
			m.setStatusIfCurrent(id, gen, TunnelStatus{
				Phase:       PhaseConnected,
				Message:     "已连接",
				ConnectedAt: connectedAt.UnixMilli(),
			})
		case res := <-waitCh:
			startupTimer.Stop()
			earlyRes = &res
		case <-startupTimer.C:
			timedOut = true
			proc.Stop()
			res := <-waitCh
			earlyRes = &res
		}

		var res process.ProcessResult
		if earlyRes != nil {
			res = *earlyRes
		} else {
			// Connected: wait until process exits or context is cancelled.
			select {
			case <-ctx.Done():
				proc.Stop()
				<-waitCh
				if m.registry != nil {
					m.registry.Remove(procID)
				}
				return
			case res = <-waitCh:
			}
		}

		if m.registry != nil {
			m.registry.Remove(procID)
		}

		if ctx.Err() != nil {
			return
		}

		// Reset retry count if connection stayed healthy long enough.
		if !connectedAt.IsZero() && time.Since(connectedAt) >= m.timing.StableDuration {
			attempt = 0
		}

		diag := res.Diagnostic
		if timedOut {
			diag = "SSH 连接超时"
		}
		if diag == "" {
			diag = "SSH 连接已断开"
		}

		attempt++
		if !m.backoffWait(ctx, id, gen, attempt, diag) {
			return
		}
	}
}

func (m *TunnelManager) backoffWait(ctx context.Context, id string, gen uint64, attempt int, reason string) bool {
	idx := attempt - 1
	if idx < 0 {
		idx = 0
	}
	if idx >= len(m.timing.RetrySchedule) {
		idx = len(m.timing.RetrySchedule) - 1
	}
	delay := m.timing.RetrySchedule[idx]

	m.setStatusIfCurrent(id, gen, TunnelStatus{
		Phase:      PhaseWaiting,
		Message:    reason + " · 自动重试中",
		IsError:    true,
		RetryCount: attempt,
	})

	timer := time.NewTimer(delay)
	defer timer.Stop()

	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	}
}

func (m *TunnelManager) setStatusIfCurrent(id string, gen uint64, st TunnelStatus) {
	m.mu.Lock()
	cur, ok := m.workers[id]
	if !ok || cur.gen != gen {
		m.mu.Unlock()
		return
	}
	m.statuses[id] = st
	m.mu.Unlock()
	m.broadcast()
}

func (m *TunnelManager) appendLog(id, line string) {
	m.mu.Lock()
	logs := m.logs[id]
	const maxLogs = 120
	if len(logs) >= maxLogs {
		copy(logs, logs[1:])
		logs[len(logs)-1] = line
	} else {
		logs = append(logs, line)
	}
	m.logs[id] = logs
	m.mu.Unlock()
}

// SeedDemoTunnels populates realistic sample states ONLY in macOS --preview-demo mode.
func (m *TunnelManager) SeedDemoData() {
	m.mu.Lock()
	defer func() {
		m.mu.Unlock()
		m.broadcast()
	}()
	now := time.Now()
	m.settings = config.DefaultSettings()
	m.tunnels = []config.Tunnel{
		{
			ID:      "demo-1",
			Name:    "生产数据库",
			Command: "ssh -N -L 15432:10.0.2.18:5432 ops@prod-bastion",
			Enabled: true,
		},
		{
			ID:      "demo-2",
			Name:    "日本节点代理",
			Command: "ssh -N -D 1080 tokyo-edge",
			Enabled: true,
		},
		{
			ID:      "demo-3",
			Name:    "内网 Webhook 调试",
			Command: "ssh -N -p 2222 -R 9000:localhost:3000 dev@staging.example.com",
			Enabled: true,
		},
		{
			ID:      "demo-4",
			Name:    "测试环境 Redis & Grafana",
			Command: "ssh -N -L 6379:localhost:6379 -L 3001:localhost:3000 qa-cluster",
			Enabled: false,
		},
	}
	m.isLoaded = true
	m.statuses = map[string]TunnelStatus{
		"demo-1": {Phase: PhaseConnected, Message: "已连接", ConnectedAt: now.Add(-42 * time.Minute).UnixMilli()},
		"demo-2": {Phase: PhaseConnected, Message: "已连接", ConnectedAt: now.Add(-3 * time.Hour).UnixMilli()},
		"demo-3": {Phase: PhaseWaiting, Message: "SSH 认证失败，请检查密钥或 ssh-agent · 自动重试中", IsError: true, RetryCount: 2},
		"demo-4": {Phase: PhaseStopped},
	}
	m.logs = map[string][]string{
		"demo-1": {
			"[20:18:02] debug1: Connecting to prod-bastion [198.51.100.12] port 22.",
			"[20:18:02] debug1: Authentication succeeded (publickey).",
			"[20:18:03] debug1: Local connections to LOCALHOST:15432 forwarded to remote address 10.0.2.18:5432",
			"[20:18:03] debug1: Entering interactive session.",
		},
		"demo-3": {
			"[21:01:10] debug1: Connecting to staging.example.com port 2222.",
			"[21:01:11] debug1: Authentications that can continue: publickey",
			"[21:01:11] Permission denied (publickey).",
		},
	}
}

func newUUID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x",
		b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
