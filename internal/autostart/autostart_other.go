//go:build !windows

package autostart

func IsEnabled() bool         { return false }
func SetEnabled(v bool) error { return nil }
