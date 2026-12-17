package process

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"strings"
	"sync"
	"time"
)

const maxLogLines = 80

// ProcessIdentity uniquely identifies an OS process by PID and start timestamp
// to protect against PID reuse during crash recovery.
type ProcessIdentity struct {
	PID          int   `json:"pid"`
	CreationTime int64 `json:"creationTime"` // Unix nanos (or Windows FILETIME ticks)
}

// ProcessResult captures exit status and captured stderr tail when an ssh process exits.
type ProcessResult struct {
	ExitCode   int
	Err        error
	Stopped    bool
	Tail       []string
	Diagnostic string
}

// TunnelProcess abstracts a running SSH tunnel process for testability.
type TunnelProcess interface {
	Ready() <-chan struct{}
	IsReady() bool
	Wait() ProcessResult
	Stop()
	Logs() []string
	Identity() ProcessIdentity
}

// SSHProcess manages one foreground OpenSSH subprocess with readiness detection.
type SSHProcess struct {
	cmd            *exec.Cmd
	identity       ProcessIdentity
	remoteForwards int
	stopGrace      time.Duration

	readyCh   chan struct{}
	readyOnce sync.Once
	doneCh    chan struct{}

	mu             sync.Mutex
	enteredSession bool
	remoteAcks     int
	isReady        bool
	stopped        bool
	exited         bool
	logs           []string
	result         ProcessResult
	onLog          func(line string)
}

// StartOptions configures spawning a new SSHProcess.
type StartOptions struct {
	Executable     string
	Args           []string
	RemoteForwards int
	StopGrace      time.Duration
	OnLog          func(line string)
}

// StartSSH launches ssh with no console window and begins monitoring stderr for readiness.
func StartSSH(opts StartOptions) (*SSHProcess, error) {
	exe, ok := FindSSHExecutable(opts.Executable)
	if !ok {
		return nil, errors.New("未找到 ssh.exe，请安装 Windows OpenSSH 客户端或在设置中指定 ssh.exe 路径")
	}
	if opts.StopGrace <= 0 {
		opts.StopGrace = 2 * time.Second
	}

	cmd := exec.Command(exe, opts.Args...)
	configureCommand(cmd)

	// OpenSSH should never read from our stdin.
	cmd.Stdin = nil

	stderr, err := cmd.StderrPipe()
	if err != nil {
		return nil, fmt.Errorf("无法创建 SSH 输出管道：%w", err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, fmt.Errorf("无法创建 SSH 输出管道：%w", err)
	}

	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("无法启动 SSH：%w", err)
	}

	attachToJob(cmd)

	pid := cmd.Process.Pid
	ctime, _ := processCreationTime(pid)

	p := &SSHProcess{
		cmd:            cmd,
		identity:       ProcessIdentity{PID: pid, CreationTime: ctime},
		remoteForwards: opts.RemoteForwards,
		stopGrace:      opts.StopGrace,
		readyCh:        make(chan struct{}),
		doneCh:         make(chan struct{}),
		logs:           make([]string, 0, 32),
		onLog:          opts.OnLog,
	}

	var readWG sync.WaitGroup
	readWG.Add(2)
	go func() {
		defer readWG.Done()
		p.readStream(stderr, true)
	}()
	go func() {
		defer readWG.Done()
		p.readStream(stdout, false)
	}()

	go func() {
		readWG.Wait()
		waitErr := cmd.Wait()

		exitCode := 0
		if waitErr != nil {
			var ee *exec.ExitError
			if errors.As(waitErr, &ee) {
				exitCode = ee.ExitCode()
			} else {
				exitCode = -1
			}
		}

		p.mu.Lock()
		p.exited = true
		tail := make([]string, len(p.logs))
		copy(tail, p.logs)
		stopped := p.stopped
		res := ProcessResult{
			ExitCode: exitCode,
			Err:      waitErr,
			Stopped:  stopped,
			Tail:     tail,
		}
		if !stopped {
			res.Diagnostic = DiagnoseFailure(res)
		}
		p.result = res
		p.mu.Unlock()

		close(p.doneCh)
	}()

	return p, nil
}

func (p *SSHProcess) readStream(r io.Reader, checkReady bool) {
	scanner := bufio.NewScanner(r)
	buf := make([]byte, 0, 16*1024)
	scanner.Buffer(buf, 128*1024)

	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" {
			continue
		}
		tsLine := fmt.Sprintf("[%s] %s", time.Now().Format("15:04:05"), line)

		var markReady bool
		p.mu.Lock()
		if len(p.logs) >= maxLogLines {
			copy(p.logs, p.logs[1:])
			p.logs[len(p.logs)-1] = tsLine
		} else {
			p.logs = append(p.logs, tsLine)
		}

		if checkReady && !p.isReady {
			if strings.Contains(line, "Entering interactive session.") {
				p.enteredSession = true
			}
			if strings.Contains(line, "remote forward success for:") {
				p.remoteAcks++
			}
			if p.enteredSession && p.remoteAcks >= p.remoteForwards {
				p.isReady = true
				markReady = true
			}
		}
		cb := p.onLog
		p.mu.Unlock()

		if cb != nil {
			cb(tsLine)
		}
		if markReady {
			p.readyOnce.Do(func() { close(p.readyCh) })
		}
	}
}

func (p *SSHProcess) Ready() <-chan struct{} { return p.readyCh }

func (p *SSHProcess) IsReady() bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.isReady
}

func (p *SSHProcess) Wait() ProcessResult {
	<-p.doneCh
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.result
}

func (p *SSHProcess) Logs() []string {
	p.mu.Lock()
	defer p.mu.Unlock()
	out := make([]string, len(p.logs))
	copy(out, p.logs)
	return out
}

func (p *SSHProcess) Identity() ProcessIdentity {
	return p.identity
}

// Stop terminates the ssh process cleanly and waits up to StopGrace before force-killing.
func (p *SSHProcess) Stop() {
	p.mu.Lock()
	if p.exited {
		p.mu.Unlock()
		return
	}
	p.stopped = true
	p.mu.Unlock()

	gracefulStopProcess(p.cmd)

	ctx, cancel := context.WithTimeout(context.Background(), p.stopGrace)
	defer cancel()

	select {
	case <-p.doneCh:
	case <-ctx.Done():
		if p.cmd.Process != nil {
			_ = p.cmd.Process.Kill()
		}
		<-p.doneCh
	}
}

// DiagnoseFailure maps OpenSSH stderr lines to concise, actionable Chinese diagnostics.
func DiagnoseFailure(res ProcessResult) string {
	joined := strings.ToLower(strings.Join(res.Tail, "\n"))

	switch {
	case strings.Contains(joined, "address already in use") ||
		strings.Contains(joined, "cannot listen to port") ||
		strings.Contains(joined, "only one usage of each socket address"):
		return "端口已被占用（未终止其他程序）"
	case strings.Contains(joined, "remote port forwarding failed"):
		return "服务器上的转发端口被占用或未获允许"
	case strings.Contains(joined, "host key verification failed") ||
		strings.Contains(joined, "remote host identification has changed"):
		return "请先在终端确认 SSH 主机密钥"
	case strings.Contains(joined, "permission denied") ||
		strings.Contains(joined, "no more authentication methods"):
		return "SSH 认证失败，请检查密钥或 ssh-agent"
	case strings.Contains(joined, "could not resolve hostname") ||
		strings.Contains(joined, "no such host is known"):
		return "无法解析服务器地址，请检查主机名或网络"
	case strings.Contains(joined, "connection refused"):
		return "服务器拒绝连接，请检查 SSH 端口和服务状态"
	case strings.Contains(joined, "connection timed out") ||
		strings.Contains(joined, "operation timed out"):
		return "SSH 连接超时"
	case strings.Contains(joined, "network is unreachable") ||
		strings.Contains(joined, "no route to host"):
		return "网络不可达，等待网络恢复"
	}

	// Fall back to the last non-debug line if informative.
	for i := len(res.Tail) - 1; i >= 0; i-- {
		line := stripTimestamp(res.Tail[i])
		lower := strings.ToLower(line)
		if strings.HasPrefix(lower, "debug1:") || strings.HasPrefix(lower, "debug2:") || strings.HasPrefix(lower, "debug3:") {
			continue
		}
		if len(line) > 0 {
			if len(line) > 120 {
				line = line[:120] + "…"
			}
			return line
		}
	}

	if res.ExitCode != 0 {
		return fmt.Sprintf("SSH 已断开（退出码 %d）", res.ExitCode)
	}
	return "SSH 连接已断开"
}

func stripTimestamp(line string) string {
	if len(line) > 11 && line[0] == '[' && line[9] == ']' && line[10] == ' ' {
		return strings.TrimSpace(line[11:])
	}
	return strings.TrimSpace(line)
}
