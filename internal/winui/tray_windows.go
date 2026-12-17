//go:build windows

package winui

import (
	"fmt"
	"syscall"
	"unsafe"

	"sshtunnelmanager/internal/manager"
)

const (
	nimAdd    = 0x00000000
	nimModify = 0x00000001
	nimDelete = 0x00000002

	nifMessage = 0x00000001
	nifIcon    = 0x00000002
	nifTip     = 0x00000004

	wmLButtonUp     = 0x0202
	wmLButtonDblClk = 0x0203
	wmRButtonUp     = 0x0205
	wmContextMenu   = 0x007B

	mfString    = 0x00000000
	mfChecked   = 0x00000008
	mfGrayed    = 0x00000001
	mfDisabled  = 0x00000002
	mfSeparator = 0x00000800

	tpmRightButton = 0x0002
	tpmReturnCmd   = 0x0100
	tpmNonotify    = 0x0080

	cmdOpenWindow    = 1001
	cmdConnectAll    = 1002
	cmdDisconnectAll = 1003
	cmdQuit          = 1004
	cmdTunnelBase    = 2000
)

var (
	procShellNotifyIconW = shell32.NewProc("Shell_NotifyIconW")
	procCreatePopupMenu  = user32.NewProc("CreatePopupMenu")
	procAppendMenuW      = user32.NewProc("AppendMenuW")
	procDestroyMenu      = user32.NewProc("DestroyMenu")
	procTrackPopupMenuEx = user32.NewProc("TrackPopupMenuEx")
	procGetCursorPos     = user32.NewProc("GetCursorPos")
	procSetMenuDefault   = user32.NewProc("SetMenuDefaultItem")
)

type guid struct {
	Data1 uint32
	Data2 uint16
	Data3 uint16
	Data4 [8]byte
}

type notifyIconDataW struct {
	CbSize           uint32
	Hwnd             uintptr
	UID              uint32
	UFlags           uint32
	UCallbackMessage uint32
	HIcon            uintptr
	SzTip            [128]uint16
	DwState          uint32
	DwStateMask      uint32
	SzInfo           [256]uint16
	UVersion         uint32
	SzInfoTitle      [64]uint16
	DwInfoFlags      uint32
	GuidItem         guid
	HBalloonIcon     uintptr
}

// Tray manages the native Windows notification area icon and dynamic context menu.
type Tray struct {
	hwnd  uintptr
	hIcon uintptr
	app   *App
	added bool
}

// NewTray creates a Windows System Tray controller bound to hwnd.
func NewTray(hwnd, hIcon uintptr, app *App) *Tray {
	return &Tray{
		hwnd:  hwnd,
		hIcon: hIcon,
		app:   app,
	}
}

func (t *Tray) makeData(tip string) notifyIconDataW {
	var nid notifyIconDataW
	nid.CbSize = uint32(unsafe.Sizeof(nid))
	nid.Hwnd = t.hwnd
	nid.UID = 1
	nid.UFlags = nifMessage | nifIcon | nifTip
	nid.UCallbackMessage = wmAppTray
	nid.HIcon = t.hIcon
	setUTF16Slice(nid.SzTip[:], tip)
	return nid
}

// Add registers the icon in the Windows notification area.
func (t *Tray) Add() {
	nid := t.makeData("SSH Tunnel Manager")
	ret, _, _ := procShellNotifyIconW.Call(nimAdd, uintptr(unsafe.Pointer(&nid)))
	if ret != 0 {
		t.added = true
	}
}

// UpdateTooltip refreshes the hover tooltip with live connection count.
func (t *Tray) UpdateTooltip(snap manager.Snapshot) {
	if !t.added {
		return
	}
	tip := "SSH Tunnel Manager"
	if !snap.Online {
		tip = "SSH Tunnel Manager · 网络已断开"
	} else if snap.ConnectedCount > 0 {
		tip = fmt.Sprintf("SSH Tunnel Manager · %d/%d 已连接", snap.ConnectedCount, len(snap.Tunnels))
	} else if len(snap.Tunnels) > 0 {
		tip = fmt.Sprintf("SSH Tunnel Manager · %d 条隧道已停止", len(snap.Tunnels))
	}
	nid := t.makeData(tip)
	procShellNotifyIconW.Call(nimModify, uintptr(unsafe.Pointer(&nid)))
}

// Remove deletes the icon cleanly from the Windows notification area.
func (t *Tray) Remove() {
	if !t.added {
		return
	}
	var nid notifyIconDataW
	nid.CbSize = uint32(unsafe.Sizeof(nid))
	nid.Hwnd = t.hwnd
	nid.UID = 1
	procShellNotifyIconW.Call(nimDelete, uintptr(unsafe.Pointer(&nid)))
	t.added = false
}

// HandleMessage processes tray mouse callbacks from WndProc.
func (t *Tray) HandleMessage(lParam uintptr) {
	ev := uint32(lParam & 0xFFFF)
	switch ev {
	case wmLButtonUp, wmLButtonDblClk:
		t.app.ShowWindow()
	case wmRButtonUp, wmContextMenu:
		t.showContextMenu()
	}
}

func (t *Tray) showContextMenu() {
	hMenu, _, _ := procCreatePopupMenu.Call()
	if hMenu == 0 {
		return
	}
	defer procDestroyMenu.Call(hMenu)

	snap := t.app.opts.Manager.Snapshot()

	header := "SSH Tunnel Manager · 无隧道"
	if !snap.Online {
		header = "SSH Tunnel Manager · 等待网络恢复"
	} else if len(snap.Tunnels) > 0 {
		header = fmt.Sprintf("SSH Tunnel Manager · %d/%d 已连接", snap.ConnectedCount, len(snap.Tunnels))
	}
	appendMenuItem(hMenu, mfString|mfDisabled|mfGrayed, 0, header)
	appendMenuItem(hMenu, mfSeparator, 0, "")

	for i, tun := range snap.Tunnels {
		if i >= 24 {
			break
		}
		flags := uintptr(mfString)
		if tun.Enabled {
			flags |= mfChecked
		}
		statusLabel := "已停止"
		switch tun.Status.Phase {
		case manager.PhaseConnected:
			statusLabel = "已连接"
		case manager.PhaseConnecting:
			statusLabel = "连接中"
		case manager.PhaseWaiting:
			statusLabel = "等待重试"
		case manager.PhaseStopping:
			statusLabel = "停止中"
		}
		label := fmt.Sprintf("%s  (%s)", tun.DisplayName, statusLabel)
		appendMenuItem(hMenu, flags, uintptr(cmdTunnelBase+i), label)
	}

	if len(snap.Tunnels) > 0 {
		appendMenuItem(hMenu, mfSeparator, 0, "")
		if snap.ActiveCount > 0 {
			appendMenuItem(hMenu, mfString, cmdDisconnectAll, "全部断开")
		} else {
			appendMenuItem(hMenu, mfString, cmdConnectAll, "全部连接")
		}
	}

	appendMenuItem(hMenu, mfSeparator, 0, "")
	appendMenuItem(hMenu, mfString, cmdOpenWindow, "打开主窗口")
	appendMenuItem(hMenu, mfString, cmdQuit, "退出")
	procSetMenuDefault.Call(hMenu, cmdOpenWindow, 0)

	var pt point
	procGetCursorPos.Call(uintptr(unsafe.Pointer(&pt)))

	// Required by Win32 shell guidelines so clicking outside dismisses the tray menu cleanly.
	procSetForegroundWindow.Call(t.hwnd)
	cmd, _, _ := procTrackPopupMenuEx.Call(
		hMenu,
		tpmRightButton|tpmReturnCmd|tpmNonotify,
		uintptr(pt.X),
		uintptr(pt.Y),
		t.hwnd,
		0,
	)
	procPostMessageW.Call(t.hwnd, wmNull, 0, 0)

	switch {
	case cmd == cmdOpenWindow:
		t.app.ShowWindow()
	case cmd == cmdConnectAll:
		go func() { _ = t.app.opts.Manager.ConnectAll() }()
	case cmd == cmdDisconnectAll:
		go func() { _ = t.app.opts.Manager.DisconnectAll() }()
	case cmd == cmdQuit:
		t.app.quitNow()
	case cmd >= cmdTunnelBase:
		idx := int(cmd - cmdTunnelBase)
		if idx >= 0 && idx < len(snap.Tunnels) {
			tun := snap.Tunnels[idx]
			go func() { _ = t.app.opts.Manager.SetEnabled(tun.ID, !tun.Enabled) }()
		}
	}
}

func appendMenuItem(hMenu, flags, id uintptr, text string) {
	if flags == mfSeparator {
		procAppendMenuW.Call(hMenu, flags, 0, 0)
		return
	}
	ptr, _ := syscall.UTF16PtrFromString(text)
	procAppendMenuW.Call(hMenu, flags, id, uintptr(unsafe.Pointer(ptr)))
}

func setUTF16Slice(dst []uint16, s string) {
	u, err := syscall.UTF16FromString(s)
	if err != nil {
		return
	}
	if len(u) > len(dst) {
		u = u[:len(dst)]
		u[len(u)-1] = 0
	}
	copy(dst, u)
}
