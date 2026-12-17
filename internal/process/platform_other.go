//go:build !windows

package process

import (
	"os"
	"os/exec"
	"strings"
	"syscall"
)

func configureCommand(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{
		Setpgid: true,
	}
}

func attachToJob(cmd *exec.Cmd) {}

func gracefulStopProcess(cmd *exec.Cmd) {
	if cmd.Process != nil {
		_ = cmd.Process.Signal(syscall.SIGTERM)
	}
}

func processCreationTime(pid int) (int64, error) {
	return int64(pid), nil
}

func terminateIfOwned(id ProcessIdentity) error {
	if id.PID <= 0 {
		return nil
	}
	p, err := os.FindProcess(id.PID)
	if err != nil {
		return nil
	}
	_ = p.Signal(syscall.SIGTERM)
	return nil
}

// FindSSHExecutable locates ssh on POSIX systems (for macOS preview & unit tests).
func FindSSHExecutable(custom string) (string, bool) {
	if c := strings.TrimSpace(custom); c != "" {
		if info, err := os.Stat(c); err == nil && !info.IsDir() {
			return c, true
		}
	}
	if p, err := exec.LookPath("ssh"); err == nil {
		return p, true
	}
	return "", false
}

// OpenTerminalWithCommand is a no-op / best-effort helper on non-Windows hosts.
func OpenTerminalWithCommand(cmdStr string) error {
	return nil
}
