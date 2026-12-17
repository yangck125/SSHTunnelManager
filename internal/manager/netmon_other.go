//go:build !windows

package manager

// NetworkMonitor is a lightweight stub for macOS/Linux preview & tests.
type NetworkMonitor struct{}

func StartNetworkMonitor(onChange func(online bool)) *NetworkMonitor {
	return &NetworkMonitor{}
}

func (nm *NetworkMonitor) Stop() {}
