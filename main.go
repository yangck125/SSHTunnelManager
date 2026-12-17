package main

import (
	"flag"
	"fmt"
	"os"

	"sshtunnelmanager/internal/config"
	"sshtunnelmanager/internal/manager"
	"sshtunnelmanager/internal/server"
	"sshtunnelmanager/internal/winui"
	"sshtunnelmanager/web"
)

const appVersion = "1.0.0"

func main() {
	os.Exit(run())
}

func run() int {
	minimized := flag.Bool("minimized", false, "start hidden in the system tray")
	previewDemo := flag.Bool("preview-demo", false, "populate sample tunnels in an isolated temp dir for UI preview")
	configDirFlag := flag.String("config-dir", "", "override config directory")
	flag.Parse()

	if !*previewDemo && !winui.AcquireSingleInstance() {
		return 0
	}
	if !*previewDemo {
		defer winui.ReleaseSingleInstance()
		if *configDirFlag == "" {
			go func() {
				if err := winui.EnsureStartMenuShortcut(); err != nil {
					fmt.Fprintf(os.Stderr, "failed to register Start menu shortcut: %v\n", err)
				}
			}()
		}
	}

	var cfgDir string
	var err error
	if *previewDemo {
		cfgDir, err = os.MkdirTemp("", "sshtunnel-preview-*")
		if err != nil {
			fmt.Fprintf(os.Stderr, "failed to create preview dir: %v\n", err)
			return 1
		}
		defer os.RemoveAll(cfgDir)
	} else if *configDirFlag != "" {
		cfgDir = *configDirFlag
	} else {
		cfgDir, err = config.DefaultDir()
		if err != nil {
			fmt.Fprintf(os.Stderr, "failed to resolve config dir: %v\n", err)
			return 1
		}
	}

	store, err := config.NewStore(cfgDir)
	if err != nil {
		fmt.Fprintf(os.Stderr, "failed to initialize config store: %v\n", err)
		return 1
	}

	mgr, err := manager.New(store, appVersion)
	if err != nil {
		fmt.Fprintf(os.Stderr, "failed to initialize tunnel manager: %v\n", err)
		return 1
	}
	defer mgr.Shutdown()

	if *previewDemo {
		mgr.SeedDemoData()
	} else {
		// Load error is intentionally surfaced inside the UI banner rather than crashing.
		_ = mgr.Start()
	}

	netMon := manager.StartNetworkMonitor(func(online bool) {
		mgr.SetOnline(online)
	})
	defer netMon.Stop()

	srv, err := server.Start(mgr, web.Assets, server.Hooks{
		OnThemeChanged: winui.NotifyThemeChanged,
		OnQuitRequest:  winui.RequestQuit,
	})
	if err != nil {
		fmt.Fprintf(os.Stderr, "failed to start local UI server: %v\n", err)
		return 1
	}
	defer srv.Close()

	if err := winui.Run(winui.Options{
		URL:            srv.URL(),
		Manager:        mgr,
		StartMinimized: *minimized,
	}); err != nil {
		fmt.Fprintf(os.Stderr, "app error: %v\n", err)
		return 1
	}
	return 0
}
