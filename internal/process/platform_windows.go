//go:build windows

package process

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

var (
	jobOnce   sync.Once
	jobHandle windows.Handle
)

func initJobObject() {
	jobOnce.Do(func() {
		h, err := windows.CreateJobObject(nil, nil)
		if err != nil {
			return
		}
		info := windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION{
			BasicLimitInformation: windows.JOBOBJECT_BASIC_LIMIT_INFORMATION{
				LimitFlags: windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
			},
		}
		_, err = windows.SetInformationJobObject(
			h,
			windows.JobObjectExtendedLimitInformation,
			uintptr(unsafe.Pointer(&info)),
			uint32(unsafe.Sizeof(info)),
		)
		if err != nil {
			_ = windows.CloseHandle(h)
			return
		}
		jobHandle = h
	})
}

func configureCommand(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{
		HideWindow:    true,
		CreationFlags: windows.CREATE_NO_WINDOW,
	}
}

func attachToJob(cmd *exec.Cmd) {
	initJobObject()
	if jobHandle == 0 || cmd.Process == nil {
		return
	}
	pHandle, err := windows.OpenProcess(windows.PROCESS_SET_QUOTA|windows.PROCESS_TERMINATE, false, uint32(cmd.Process.Pid))
	if err != nil {
		return
	}
	defer windows.CloseHandle(pHandle)
	_ = windows.AssignProcessToJobObject(jobHandle, pHandle)
}

func gracefulStopProcess(cmd *exec.Cmd) {
	if cmd.Process != nil {
		_ = cmd.Process.Kill()
	}
}

func processCreationTime(pid int) (int64, error) {
	h, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION, false, uint32(pid))
	if err != nil {
		return 0, err
	}
	defer windows.CloseHandle(h)

	var creation, exit, kernel, user windows.Filetime
	if err := windows.GetProcessTimes(h, &creation, &exit, &kernel, &user); err != nil {
		return 0, err
	}
	return creation.Nanoseconds(), nil
}

func terminateIfOwned(id ProcessIdentity) error {
	if id.PID <= 0 {
		return nil
	}
	ctime, err := processCreationTime(id.PID)
	if err != nil {
		return nil
	}
	if id.CreationTime != 0 && ctime != id.CreationTime {
		return nil
	}
	h, err := windows.OpenProcess(windows.PROCESS_TERMINATE, false, uint32(id.PID))
	if err != nil {
		return err
	}
	defer windows.CloseHandle(h)
	return windows.TerminateProcess(h, 1)
}

// FindSSHExecutable locates ssh.exe on Windows, checking custom path, PATH, System32\OpenSSH, and Git for Windows.
func FindSSHExecutable(custom string) (string, bool) {
	if c := strings.TrimSpace(custom); c != "" {
		if info, err := os.Stat(c); err == nil && !info.IsDir() {
			return c, true
		}
	}
	if p, err := exec.LookPath("ssh.exe"); err == nil {
		return p, true
	}
	sysRoot := os.Getenv("SystemRoot")
	if sysRoot == "" {
		sysRoot = `C:\Windows`
	}
	candidates := []string{
		filepath.Join(sysRoot, "System32", "OpenSSH", "ssh.exe"),
		filepath.Join(sysRoot, "Sysnative", "OpenSSH", "ssh.exe"),
		`C:\Program Files\Git\usr\bin\ssh.exe`,
		`C:\Program Files (x86)\Git\usr\bin\ssh.exe`,
	}
	for _, c := range candidates {
		if info, err := os.Stat(c); err == nil && !info.IsDir() {
			return c, true
		}
	}
	return "", false
}

// OpenTerminalWithCommand launches an interactive Windows terminal running the login check command.
func OpenTerminalWithCommand(cmdStr string) error {
	// Prefer Windows Terminal if available, otherwise fall back to PowerShell or cmd.exe.
	if wt, err := exec.LookPath("wt.exe"); err == nil {
		c := exec.Command(wt, "cmd.exe", "/k", cmdStr)
		return c.Start()
	}
	c := exec.Command("cmd.exe", "/c", "start", "SSH Tunnel Login Check", "cmd.exe", "/k", cmdStr)
	c.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: windows.CREATE_NO_WINDOW}
	return c.Start()
}
