//go:build windows

package manager

import (
	"net"
	"sync"
	"syscall"
	"time"
	"unsafe"
)

var (
	iphlpapi                     = syscall.NewLazyDLL("iphlpapi.dll")
	procNotifyIpInterfaceChange  = iphlpapi.NewProc("NotifyIpInterfaceChange")
	procCancelMibChangeNotify2   = iphlpapi.NewProc("CancelMibChangeNotify2")
)

// NetworkMonitor watches Windows IP interface changes with a short settle debounce
// and notifies the TunnelManager when network connectivity changes.
type NetworkMonitor struct {
	mu           sync.Mutex
	onChange     func(online bool)
	notifyHandle uintptr
	timer        *time.Timer
	stopCh       chan struct{}
	stopped      bool
	lastOnline   bool
	cbRef        uintptr
}

// StartNetworkMonitor starts watching Windows network state changes.
func StartNetworkMonitor(onChange func(online bool)) *NetworkMonitor {
	nm := &NetworkMonitor{
		onChange:   onChange,
		stopCh:     make(chan struct{}),
		lastOnline: hasActiveInterface(),
	}

	nm.cbRef = syscall.NewCallback(func(callerCtx, row, notifType uintptr) uintptr {
		nm.scheduleCheck()
		return 0
	})

	var handle uintptr
	// AF_UNSPEC = 0, InitialNotification = 0
	r, _, _ := procNotifyIpInterfaceChange.Call(
		0,
		nm.cbRef,
		0,
		0,
		uintptr(unsafe.Pointer(&handle)),
	)
	if r == 0 && handle != 0 {
		nm.notifyHandle = handle
	}

	// Also run a very light fallback check every 15s in case an adapter silently loses IP.
	go func() {
		ticker := time.NewTicker(15 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-nm.stopCh:
				return
			case <-ticker.C:
				nm.evaluate()
			}
		}
	}()

	return nm
}

func (nm *NetworkMonitor) scheduleCheck() {
	nm.mu.Lock()
	defer nm.mu.Unlock()
	if nm.stopped {
		return
	}
	if nm.timer != nil {
		nm.timer.Stop()
	}
	nm.timer = time.AfterFunc(1200*time.Millisecond, nm.evaluate)
}

func (nm *NetworkMonitor) evaluate() {
	online := hasActiveInterface()
	nm.mu.Lock()
	if nm.stopped || online == nm.lastOnline {
		nm.mu.Unlock()
		return
	}
	nm.lastOnline = online
	cb := nm.onChange
	nm.mu.Unlock()

	if cb != nil {
		cb(online)
	}
}

// Stop unregisters Windows IP change notifications.
func (nm *NetworkMonitor) Stop() {
	nm.mu.Lock()
	if nm.stopped {
		nm.mu.Unlock()
		return
	}
	nm.stopped = true
	if nm.timer != nil {
		nm.timer.Stop()
	}
	handle := nm.notifyHandle
	nm.notifyHandle = 0
	close(nm.stopCh)
	nm.mu.Unlock()

	if handle != 0 {
		procCancelMibChangeNotify2.Call(handle)
	}
}

func hasActiveInterface() bool {
	ifaces, err := net.Interfaces()
	if err != nil {
		return true
	}
	for _, iface := range ifaces {
		if iface.Flags&net.FlagUp == 0 || iface.Flags&net.FlagLoopback != 0 {
			continue
		}
		addrs, err := iface.Addrs()
		if err != nil {
			continue
		}
		for _, addr := range addrs {
			var ip net.IP
			switch v := addr.(type) {
			case *net.IPNet:
				ip = v.IP
			case *net.IPAddr:
				ip = v.IP
			}
			if ip == nil || ip.IsLoopback() || ip.IsLinkLocalUnicast() {
				continue
			}
			return true
		}
	}
	return false
}
