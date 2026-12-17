package manager

import (
	"net"
	"sync"
	"testing"
	"time"

	"sshtunnelmanager/internal/config"
	"sshtunnelmanager/internal/process"
	"sshtunnelmanager/internal/sshcmd"
)

type fakeProcess struct {
	readyCh chan struct{}
	doneCh  chan struct{}
	once    sync.Once
	res     process.ProcessResult
}

func newFakeProcess(autoReady bool, exitAfter time.Duration, res process.ProcessResult) *fakeProcess {
	fp := &fakeProcess{
		readyCh: make(chan struct{}),
		doneCh:  make(chan struct{}),
		res:     res,
	}
	go func() {
		if autoReady {
			close(fp.readyCh)
		}
		if exitAfter > 0 {
			time.Sleep(exitAfter)
			fp.once.Do(func() { close(fp.doneCh) })
		}
	}()
	return fp
}

func (f *fakeProcess) Ready() <-chan struct{} { return f.readyCh }
func (f *fakeProcess) IsReady() bool {
	select {
	case <-f.readyCh:
		return true
	default:
		return false
	}
}
func (f *fakeProcess) Wait() process.ProcessResult {
	<-f.doneCh
	return f.res
}
func (f *fakeProcess) Stop() {
	f.once.Do(func() {
		f.res.Stopped = true
		close(f.doneCh)
	})
}
func (f *fakeProcess) Logs() []string                  { return nil }
func (f *fakeProcess) Identity() process.ProcessIdentity { return process.ProcessIdentity{} }

type drainingTestTunnel struct {
	*fakeProcess
	listener net.Listener
	release  <-chan struct{}
	stopping chan struct{}
}

func (tunnel *drainingTestTunnel) Stop() {
	close(tunnel.stopping)
	<-tunnel.release
	_ = tunnel.listener.Close()
	tunnel.fakeProcess.Stop()
}

func TestShutdownReleasesPortsAndRestartRestoresEnabledTunnels(t *testing.T) {
	store, err := config.NewStore(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	release := make(chan struct{})
	released := sync.OnceFunc(func() { close(release) })
	started := make(chan *drainingTestTunnel, 2)
	factory := func(command *sshcmd.SSHCommand, _ string, _ time.Duration, _ func(string)) (process.TunnelProcess, error) {
		listener, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			return nil, err
		}
		gate := release
		if command.Destination == "second" {
			gate = make(chan struct{})
			close(gate)
		}
		tunnel := &drainingTestTunnel{newFakeProcess(true, 0, process.ProcessResult{}), listener, gate, make(chan struct{})}
		started <- tunnel
		return tunnel, nil
	}
	mgr := NewWithOptions(store, nil, DefaultTiming(), factory, "test")
	if err := mgr.Start(); err != nil {
		t.Fatal(err)
	}
	defer mgr.Shutdown()
	defer released()
	enabled := true
	start := func(name string) (string, *drainingTestTunnel) {
		t.Helper()
		id, err := mgr.Save("ssh -N -D 1080 "+name, name, "", &enabled)
		if err != nil {
			t.Fatal(err)
		}
		select {
		case tunnel := <-started:
			return id, tunnel
		case <-time.After(3 * time.Second):
			t.Fatal("worker did not start")
			return "", nil
		}
	}
	firstID, first := start("first")
	_, second := start("second")
	if err := mgr.SetEnabled(firstID, false); err != nil {
		t.Fatal(err)
	}
	done := make(chan struct{})
	go func() {
		mgr.Shutdown()
		close(done)
	}()
	for _, tunnel := range []*drainingTestTunnel{first, second} {
		select {
		case <-tunnel.stopping:
		case <-time.After(3 * time.Second):
			t.Fatal("stop was not requested")
		}
	}
	<-second.doneCh
	select {
	case <-done:
		t.Fatal("shutdown returned before detached worker released its port")
	case <-time.After(40 * time.Millisecond):
	}
	released()
	<-done
	for _, tunnel := range []*drainingTestTunnel{first, second} {
		listener, err := net.Listen("tcp", tunnel.listener.Addr().String())
		if err != nil {
			t.Fatalf("port still occupied after shutdown: %v", err)
		}
		listener.Close()
	}
	saved, err := store.LoadTunnels()
	if err != nil || len(saved) != 2 || saved[0].Enabled || !saved[1].Enabled {
		t.Fatalf("unexpected tunnel switches after quit: %v, %v", saved, err)
	}
	launched := make(chan string, 2)
	restarted := NewWithOptions(store, nil, DefaultTiming(), func(command *sshcmd.SSHCommand, _ string, _ time.Duration, _ func(string)) (process.TunnelProcess, error) {
		launched <- command.Destination
		return newFakeProcess(true, 0, process.ProcessResult{}), nil
	}, "test")
	if err := restarted.Start(); err != nil {
		t.Fatal(err)
	}
	defer restarted.Shutdown()
	select {
	case host := <-launched:
		if host != "second" {
			t.Fatalf("unexpected tunnel started: %q", host)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("enabled tunnel did not restart")
	}
	restarted.Shutdown()
	if len(launched) != 0 {
		t.Fatal("additional tunnel launched on restart")
	}
}

func TestManagerLifecycleAndReconnect(t *testing.T) {
	store, err := config.NewStore(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}

	var mu sync.Mutex
	launches := 0
	factory := func(cmd *sshcmd.SSHCommand, sshExe string, stopGrace time.Duration, onLog func(string)) (process.TunnelProcess, error) {
		mu.Lock()
		launches++
		n := launches
		mu.Unlock()
		if n == 1 {
			// First attempt fails quickly with auth error
			return newFakeProcess(false, 10*time.Millisecond, process.ProcessResult{
				ExitCode:   255,
				Diagnostic: "SSH 认证失败，请检查密钥或 ssh-agent",
			}), nil
		}
		// Second attempt stays connected until Stop()
		return newFakeProcess(true, 0, process.ProcessResult{}), nil
	}

	timing := Timing{
		StartupTimeout: 500 * time.Millisecond,
		StopGrace:      100 * time.Millisecond,
		RetrySchedule:  []time.Duration{30 * time.Millisecond},
		StableDuration: 200 * time.Millisecond,
	}

	mgr := NewWithOptions(store, nil, timing, factory, "test")
	if err := mgr.Start(); err != nil {
		t.Fatal(err)
	}
	defer mgr.Shutdown()

	enabled := true
	id, err := mgr.Save("ssh -N -L 8080:localhost:80 user@host", "Web", "", &enabled)
	if err != nil {
		t.Fatalf("Save: %v", err)
	}

	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		snap := mgr.Snapshot()
		if len(snap.Tunnels) == 1 && snap.Tunnels[0].Status.Phase == PhaseConnected {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}

	snap := mgr.Snapshot()
	if snap.ConnectedCount != 1 {
		t.Fatalf("expected 1 connected tunnel after retry, got %+v", snap.Tunnels)
	}

	// Test sleep pauses connection, wake restores it.
	mgr.SetSleeping(true)
	time.Sleep(50 * time.Millisecond)
	if mgr.Snapshot().ConnectedCount != 0 {
		t.Fatalf("expected 0 connected while sleeping")
	}

	mgr.SetSleeping(false)
	deadline = time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		if mgr.Snapshot().ConnectedCount == 1 {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	if mgr.Snapshot().ConnectedCount != 1 {
		t.Fatalf("expected reconnect after wake")
	}

	if err := mgr.Delete(id); err != nil {
		t.Fatalf("Delete: %v", err)
	}
	if len(mgr.Snapshot().Tunnels) != 0 {
		t.Fatalf("expected 0 tunnels after delete")
	}
}
