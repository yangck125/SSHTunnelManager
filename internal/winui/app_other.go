//go:build !windows && !darwin

package winui

import (
	"fmt"
	"os"
	"os/signal"
	"syscall"

	"sshtunnelmanager/internal/manager"
)

type Options struct {
	URL            string
	Manager        *manager.TunnelManager
	StartMinimized bool
}

var quitCh = make(chan struct{}, 1)

func AcquireSingleInstance() bool    { return true }
func ReleaseSingleInstance()         {}
func EnsureStartMenuShortcut() error { return nil }
func NotifyThemeChanged(string)      {}
func RequestQuit() {
	select {
	case quitCh <- struct{}{}:
	default:
	}
}

// Run runs the preview server cleanly on macOS/Linux until interrupted.
func Run(opts Options) error {
	fmt.Printf("SSH Tunnel Manager Preview URL: %s\n", opts.URL)
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, syscall.SIGINT, syscall.SIGTERM)
	select {
	case <-sig:
	case <-quitCh:
	}
	return nil
}
