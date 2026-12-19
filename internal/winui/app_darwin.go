//go:build darwin

package winui

/*
#cgo darwin CFLAGS: -fobjc-arc
#cgo darwin LDFLAGS: -framework Cocoa -framework WebKit
#include <stdlib.h>
#include "macos.h"
*/
import "C"

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"runtime/cgo"
	"syscall"
	"unsafe"

	"sshtunnelmanager/internal/config"
	"sshtunnelmanager/internal/manager"
)

// AppKit must run on the process's initial thread.
func init() {
	runtime.LockOSThread()
}

type Options struct {
	URL            string
	Manager        *manager.TunnelManager
	StartMinimized bool
}

var instanceLock *os.File

// Hold the lock before the manager starts recovering previous SSH processes.
func AcquireSingleInstance() bool {
	dir, err := config.DefaultDir()
	if err == nil {
		err = os.MkdirAll(dir, 0700)
	}
	if err == nil {
		instanceLock, err = os.OpenFile(filepath.Join(dir, "instance.lock"), os.O_CREATE|os.O_RDWR, 0600)
	}
	if err == nil {
		err = syscall.Flock(int(instanceLock.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
		if err == nil {
			return true
		}
		ReleaseSingleInstance()
	}
	if !errors.Is(err, syscall.EWOULDBLOCK) {
		fmt.Fprintf(os.Stderr, "SSHTunnelManager: %v\n", err)
	}
	return false
}

func ReleaseSingleInstance() {
	if instanceLock != nil {
		_ = instanceLock.Close()
		instanceLock = nil
	}
}

func EnsureStartMenuShortcut() error { return nil }
func NotifyThemeChanged(string)      {}
func RequestQuit()                   { C.macRequestQuit() }

//export macHideOnClose
func macHideOnClose(handle C.uintptr_t) C.int {
	mgr := cgo.Handle(handle).Value().(*manager.TunnelManager)
	if mgr.Snapshot().Settings.MinimizeToTray {
		return 1
	}
	return 0
}

//export macShutdown
func macShutdown(handle C.uintptr_t) {
	cgo.Handle(handle).Value().(*manager.TunnelManager).Shutdown()
}

func Run(opts Options) error {
	handle := cgo.NewHandle(opts.Manager)
	defer handle.Delete()
	url := C.CString(opts.URL)
	defer C.free(unsafe.Pointer(url))
	minimized := C.int(0)
	if opts.StartMinimized {
		minimized = 1
	}
	C.macRunURL(url, minimized, C.uintptr_t(handle))
	return nil
}
