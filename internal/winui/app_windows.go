//go:build windows

package winui

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"syscall"
	"unsafe"

	"github.com/wailsapp/go-webview2/pkg/edge"
	"github.com/wailsapp/go-webview2/webviewloader"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"

	"sshtunnelmanager/internal/manager"
)

const (
	windowClassName = "SSHTunnelManagerMainWnd"
	windowTitleText = "SSH Tunnel Manager"
	mutexName       = "Local\\SSHTunnelManager_SingleInstance_v2"

	wmAppBase       = 0x8000
	wmAppTray       = wmAppBase + 1
	wmAppShow       = wmAppBase + 2
	wmAppQuit       = wmAppBase + 3
	wmAppTheme      = wmAppBase + 4
	wmAppTrayUpdate = wmAppBase + 5

	wmDestroy        = 0x0002
	wmMove           = 0x0003
	wmSize           = 0x0005
	wmClose          = 0x0010
	wmSettingChange  = 0x001A
	wmGetMinMaxInfo  = 0x0024
	wmSetIcon        = 0x0080
	wmDpiChanged     = 0x02E0
	wmPowerBroadcast = 0x0218
	wmMoving         = 0x0216
	wmNull           = 0x0000

	pbtApmSuspend         = 0x0004
	pbtApmResumeSuspend   = 0x0007
	pbtApmResumeAutomatic = 0x0012

	wsOverlappedWindow = 0x00CF0000
	wsClipChildren     = 0x02000000

	swHide    = 0
	swShow    = 5
	swRestore = 9

	spiGetWorkArea = 0x0030
	idcArrow       = 32512

	dwmwaUseImmersiveDarkModeOld = 19
	dwmwaUseImmersiveDarkMode    = 20
	dwmwaCaptionColor            = 35
)

var (
	user32                     = syscall.NewLazyDLL("user32.dll")
	kernel32                   = syscall.NewLazyDLL("kernel32.dll")
	ole32                      = syscall.NewLazyDLL("ole32.dll")
	dwmapi                     = syscall.NewLazyDLL("dwmapi.dll")
	shell32                    = syscall.NewLazyDLL("shell32.dll")
	gdi32                      = syscall.NewLazyDLL("gdi32.dll")

	procRegisterClassExW          = user32.NewProc("RegisterClassExW")
	procCreateWindowExW           = user32.NewProc("CreateWindowExW")
	procDefWindowProcW            = user32.NewProc("DefWindowProcW")
	procDestroyWindow             = user32.NewProc("DestroyWindow")
	procShowWindow                = user32.NewProc("ShowWindow")
	procUpdateWindow              = user32.NewProc("UpdateWindow")
	procSetForegroundWindow       = user32.NewProc("SetForegroundWindow")
	procIsWindowVisible           = user32.NewProc("IsWindowVisible")
	procIsIconic                  = user32.NewProc("IsIconic")
	procGetMessageW               = user32.NewProc("GetMessageW")
	procTranslateMessage          = user32.NewProc("TranslateMessage")
	procDispatchMessageW          = user32.NewProc("DispatchMessageW")
	procPostMessageW              = user32.NewProc("PostMessageW")
	procPostQuitMessage           = user32.NewProc("PostQuitMessage")
	procFindWindowW               = user32.NewProc("FindWindowW")
	procLoadCursorW               = user32.NewProc("LoadCursorW")
	procLoadIconW                 = user32.NewProc("LoadIconW")
	procLoadImageW                = user32.NewProc("LoadImageW")
	procSendMessageW              = user32.NewProc("SendMessageW")
	procDestroyIcon               = user32.NewProc("DestroyIcon")
	procSystemParametersInfoW     = user32.NewProc("SystemParametersInfoW")
	procGetDpiForSystem           = user32.NewProc("GetDpiForSystem")
	procGetDpiForWindow           = user32.NewProc("GetDpiForWindow")
	procSetProcessDpiAwarenessCtx = user32.NewProc("SetProcessDpiAwarenessContext")
	procSetProcessDPIAware        = user32.NewProc("SetProcessDPIAware")
	procRegisterWindowMessageW    = user32.NewProc("RegisterWindowMessageW")
	procSetWindowPos              = user32.NewProc("SetWindowPos")

	procGetModuleHandleW        = kernel32.NewProc("GetModuleHandleW")
	procCoInitializeEx          = ole32.NewProc("CoInitializeEx")
	procCoUninitialize          = ole32.NewProc("CoUninitialize")
	procDwmSetWindowAttribute   = dwmapi.NewProc("DwmSetWindowAttribute")
	procShellExecuteW           = shell32.NewProc("ShellExecuteW")
	procCreateSolidBrush        = gdi32.NewProc("CreateSolidBrush")
)

type wndClassExW struct {
	CbSize        uint32
	Style         uint32
	LpfnWndProc   uintptr
	CbClsExtra    int32
	CbWndExtra    int32
	HInstance     uintptr
	HIcon         uintptr
	HCursor       uintptr
	HbrBackground uintptr
	LpszMenuName  *uint16
	LpszClassName *uint16
	HIconSm       uintptr
}

type point struct {
	X, Y int32
}

type rect struct {
	Left, Top, Right, Bottom int32
}

type minMaxInfo struct {
	Reserved     point
	MaxSize      point
	MaxPosition  point
	MinTrackSize point
	MaxTrackSize point
}

type winMsg struct {
	Hwnd    uintptr
	Message uint32
	WParam  uintptr
	LParam  uintptr
	Time    uint32
	Pt      point
}

// Options configures the native Windows application host.
type Options struct {
	URL            string
	Manager        *manager.TunnelManager
	StartMinimized bool
}

// App manages the Win32 main window, WebView2 host, and System Tray icon.
type App struct {
	opts              Options
	hwnd              uintptr
	hInst             uintptr
	captionIcon       uintptr
	chromium          *edge.Chromium
	tray              *Tray
	taskbarCreatedMsg uint32
	browserFallback   bool

	mu       sync.Mutex
	quitting bool
	theme    string
	snap     manager.Snapshot
}

var (
	activeAppMu sync.Mutex
	activeApp   *App
	mutexHandle windows.Handle
)

// AcquireSingleInstance ensures only one instance of SSHTunnelManager runs per user session.
// If another instance is already running, it brings that instance's window to the front and returns false.
func AcquireSingleInstance() bool {
	namePtr, _ := windows.UTF16PtrFromString(mutexName)
	h, err := windows.CreateMutex(nil, false, namePtr)
	if err == windows.ERROR_ALREADY_EXISTS {
		if h != 0 {
			_ = windows.CloseHandle(h)
		}
		clsPtr, _ := syscall.UTF16PtrFromString(windowClassName)
		existing, _, _ := procFindWindowW.Call(uintptr(unsafe.Pointer(clsPtr)), 0)
		if existing != 0 {
			procPostMessageW.Call(existing, wmAppShow, 0, 0)
		}
		return false
	}
	if err == nil {
		mutexHandle = h
	}
	return true
}

// ReleaseSingleInstance closes the single-instance mutex on exit.
func ReleaseSingleInstance() {
	if mutexHandle != 0 {
		_ = windows.CloseHandle(mutexHandle)
		mutexHandle = 0
	}
}

// Run launches the native Windows host window, WebView2 UI, and System Tray, blocking until exit.
func Run(opts Options) error {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()

	enableDPIAwareness()
	// COINIT_APARTMENTTHREADED = 0x2
	procCoInitializeEx.Call(0, 0x2)
	defer procCoUninitialize.Call()

	hInst, _, _ := procGetModuleHandleW.Call(0)
	app := &App{
		opts:  opts,
		hInst: hInst,
		snap:  opts.Manager.Snapshot(),
		theme: opts.Manager.Snapshot().Settings.Theme,
	}

	activeAppMu.Lock()
	activeApp = app
	activeAppMu.Unlock()
	defer func() {
		activeAppMu.Lock()
		activeApp = nil
		activeAppMu.Unlock()
	}()

	tbMsgStr, _ := syscall.UTF16PtrFromString("TaskbarCreated")
	tbMsg, _, _ := procRegisterWindowMessageW.Call(uintptr(unsafe.Pointer(tbMsgStr)))
	app.taskbarCreatedMsg = uint32(tbMsg)

	// Load embedded multi-resolution application icon (Resource ID 1).
	hIconBig, _, _ := procLoadImageW.Call(hInst, 1, 1, 48, 48, 0)
	smallSize := uintptr(scaleDPI(16, getSystemDPI()))
	hIconSm, _, _ := procLoadImageW.Call(hInst, 1, 1, smallSize, smallSize, 0)
	if hIconBig == 0 {
		hIconBig, _, _ = procLoadIconW.Call(hInst, 1)
	}
	cursor, _, _ := procLoadCursorW.Call(0, idcArrow)

	bgColor := uint32(0x00F7F5F5) // BGR for #F5F5F7
	if app.isDarkEffective() {
		bgColor = 0x001E1C1C // BGR for #1C1C1E
	}
	bgBrush, _, _ := procCreateSolidBrush.Call(uintptr(bgColor))

	clsPtr, _ := syscall.UTF16PtrFromString(windowClassName)
	titlePtr, _ := syscall.UTF16PtrFromString(windowTitleText)

	wc := wndClassExW{
		CbSize:        uint32(unsafe.Sizeof(wndClassExW{})),
		LpfnWndProc:   syscall.NewCallback(wndProc),
		HInstance:     hInst,
		HIcon:         hIconBig,
		HIconSm:       hIconSm,
		HCursor:       cursor,
		HbrBackground: bgBrush,
		LpszClassName: clsPtr,
	}
	procRegisterClassExW.Call(uintptr(unsafe.Pointer(&wc)))

	// Compute DPI-scaled centered window rectangle (760x620 DIPs).
	dpi := getSystemDPI()
	width := scaleDPI(760, dpi)
	height := scaleDPI(620, dpi)
	x, y := centeredPos(width, height)

	hwnd, _, _ := procCreateWindowExW.Call(
		0,
		uintptr(unsafe.Pointer(clsPtr)),
		uintptr(unsafe.Pointer(titlePtr)),
		wsOverlappedWindow|wsClipChildren,
		uintptr(x), uintptr(y),
		uintptr(width), uintptr(height),
		0, 0, hInst, 0,
	)
	if hwnd == 0 {
		return fmt.Errorf("failed to create main window")
	}
	app.hwnd = hwnd
	app.updateCaptionIcon(hwnd, getWindowDPI(hwnd))
	app.applyWindowTheme()

	// Initialize System Tray icon.
	trayIcon := hIconSm
	if trayIcon == 0 {
		trayIcon = hIconBig
	}
	app.tray = NewTray(hwnd, trayIcon, app)
	app.tray.Add()
	app.tray.UpdateTooltip(app.snap)

	// Subscribe to tunnel manager updates to keep tray tooltip/menu synchronized.
	unsub := opts.Manager.Subscribe(func(snap manager.Snapshot) {
		app.mu.Lock()
		app.snap = snap
		app.mu.Unlock()
		procPostMessageW.Call(hwnd, wmAppTrayUpdate, 0, 0)
	})
	defer unsub()

	// Check WebView2 availability before embedding so missing runtime never crashes.
	if ver, err := webviewloader.GetAvailableCoreWebView2BrowserVersionString(""); err == nil && ver != "" {
		app.initWebView2()
	} else {
		app.browserFallback = true
	}

	if !opts.StartMinimized {
		app.ShowWindow()
	}

	// Standard Win32 message loop.
	var m winMsg
	for {
		ret, _, _ := procGetMessageW.Call(uintptr(unsafe.Pointer(&m)), 0, 0, 0)
		if int32(ret) <= 0 {
			break
		}
		procTranslateMessage.Call(uintptr(unsafe.Pointer(&m)))
		procDispatchMessageW.Call(uintptr(unsafe.Pointer(&m)))
	}

	if app.tray != nil {
		app.tray.Remove()
	}
	if app.captionIcon != 0 {
		procDestroyIcon.Call(app.captionIcon)
	}
	return nil
}

func (a *App) updateCaptionIcon(hwnd uintptr, dpi int32) {
	size := uintptr(scaleDPI(16, dpi))
	icon, _, _ := procLoadImageW.Call(a.hInst, 1, 1, size, size, 0)
	if icon == 0 {
		return
	}
	procSendMessageW.Call(hwnd, wmSetIcon, 0, icon)
	if a.captionIcon != 0 {
		procDestroyIcon.Call(a.captionIcon)
	}
	a.captionIcon = icon
}

// NotifyThemeChanged triggers a thread-safe titlebar & WebView2 background sync.
func NotifyThemeChanged(theme string) {
	activeAppMu.Lock()
	app := activeApp
	activeAppMu.Unlock()
	if app == nil {
		return
	}
	app.mu.Lock()
	app.theme = theme
	app.mu.Unlock()
	if app.hwnd != 0 {
		procPostMessageW.Call(app.hwnd, wmAppTheme, 0, 0)
	}
}

// RequestQuit signals the Win32 message loop to exit cleanly from any goroutine.
func RequestQuit() {
	activeAppMu.Lock()
	app := activeApp
	activeAppMu.Unlock()
	if app != nil && app.hwnd != 0 {
		procPostMessageW.Call(app.hwnd, wmAppQuit, 0, 0)
	}
}

func (a *App) initWebView2() {
	dataDir := filepath.Join(os.Getenv("LOCALAPPDATA"), "SSHTunnelManager", "WebView2")
	_ = os.MkdirAll(dataDir, 0o700)

	c := edge.NewChromium()
	c.DataPath = dataDir
	c.SetErrorCallback(func(err error) {
		// Prevent go-webview2's default error handler from printing to nonexistent console.
	})

	if !c.Embed(a.hwnd) {
		a.browserFallback = true
		return
	}
	a.chromium = c

	if settings, err := c.GetSettings(); err == nil && settings != nil {
		_ = settings.PutIsStatusBarEnabled(false)
		_ = settings.PutAreDevToolsEnabled(false)
		_ = settings.PutAreDefaultContextMenusEnabled(false)
		_ = settings.PutIsZoomControlEnabled(false)
	}

	a.syncWebViewBackground()
	c.Resize()
	c.Navigate(a.opts.URL)
}

// ShowWindow brings the main window to the foreground (or opens default browser in fallback mode).
func (a *App) ShowWindow() {
	if a.browserFallback {
		openInDefaultBrowser(a.opts.URL)
		return
	}
	if a.hwnd == 0 {
		return
	}
	iconic, _, _ := procIsIconic.Call(a.hwnd)
	if iconic != 0 {
		procShowWindow.Call(a.hwnd, swRestore)
	} else {
		procShowWindow.Call(a.hwnd, swShow)
	}
	procUpdateWindow.Call(a.hwnd)
	procSetForegroundWindow.Call(a.hwnd)
	if a.chromium != nil {
		a.chromium.Resize()
		if err := a.chromium.Show(); err != nil {
			a.browserFallback = true
			procShowWindow.Call(a.hwnd, swHide)
			openInDefaultBrowser(a.opts.URL)
		}
	}
}

// ToggleWindow shows or hides the main window when clicking the tray icon.
func (a *App) ToggleWindow() {
	if a.browserFallback {
		openInDefaultBrowser(a.opts.URL)
		return
	}
	vis, _, _ := procIsWindowVisible.Call(a.hwnd)
	iconic, _, _ := procIsIconic.Call(a.hwnd)
	if vis != 0 && iconic == 0 {
		procShowWindow.Call(a.hwnd, swHide)
	} else {
		a.ShowWindow()
	}
}

func (a *App) quitNow() {
	a.mu.Lock()
	if a.quitting {
		a.mu.Unlock()
		return
	}
	a.quitting = true
	a.mu.Unlock()

	if a.chromium != nil {
		a.chromium.ShuttingDown()
	}
	if a.tray != nil {
		a.tray.Remove()
	}
	procDestroyWindow.Call(a.hwnd)
}

func (a *App) isDarkEffective() bool {
	a.mu.Lock()
	pref := a.theme
	a.mu.Unlock()

	switch pref {
	case "dark":
		return true
	case "light":
		return false
	default:
		return isWindowsDarkTheme()
	}
}

func (a *App) applyWindowTheme() {
	if a.hwnd == 0 {
		return
	}
	dark := a.isDarkEffective()
	var val int32
	if dark {
		val = 1
	}
	// Windows 10 20H1+ & Windows 11 dark titlebar attribute
	hr, _, _ := procDwmSetWindowAttribute.Call(a.hwnd, dwmwaUseImmersiveDarkMode, uintptr(unsafe.Pointer(&val)), 4)
	if hr != 0 {
		procDwmSetWindowAttribute.Call(a.hwnd, dwmwaUseImmersiveDarkModeOld, uintptr(unsafe.Pointer(&val)), 4)
	}
	var captionColor uint32 = 0x00FFFFFF
	if dark {
		captionColor = 0x001E1C1C // COLORREF for #1C1C1E
	}
	procDwmSetWindowAttribute.Call(a.hwnd, dwmwaCaptionColor, uintptr(unsafe.Pointer(&captionColor)), 4)
	a.syncWebViewBackground()
}

func (a *App) syncWebViewBackground() {
	if a.chromium == nil {
		return
	}
	if a.isDarkEffective() {
		a.chromium.SetBackgroundColour(28, 28, 30, 255)
	} else {
		a.chromium.SetBackgroundColour(245, 245, 247, 255)
	}
}

func wndProc(hwnd uintptr, msg uint32, wParam, lParam uintptr) uintptr {
	activeAppMu.Lock()
	app := activeApp
	activeAppMu.Unlock()

	if app == nil {
		ret, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
		return ret
	}

	if app.taskbarCreatedMsg != 0 && msg == app.taskbarCreatedMsg {
		if app.tray != nil {
			app.tray.Add()
		}
		return 0
	}

	switch msg {
	case wmSize:
		if app.chromium != nil {
			app.chromium.Resize()
		}
		return 0

	case wmMove, wmMoving:
		if app.chromium != nil {
			_ = app.chromium.NotifyParentWindowPositionChanged()
		}

	case wmGetMinMaxInfo:
		mmi := (*minMaxInfo)(unsafe.Pointer(lParam))
		dpi := getWindowDPI(hwnd)
		mmi.MinTrackSize.X = scaleDPI(520, dpi)
		mmi.MinTrackSize.Y = scaleDPI(420, dpi)
		return 0

	case wmDpiChanged:
		app.updateCaptionIcon(hwnd, int32(wParam&0xffff))
		suggested := (*rect)(unsafe.Pointer(lParam))
		procSetWindowPos.Call(
			hwnd, 0,
			uintptr(suggested.Left), uintptr(suggested.Top),
			uintptr(suggested.Right-suggested.Left), uintptr(suggested.Bottom-suggested.Top),
			0x0004|0x0010, // SWP_NOZORDER | SWP_NOACTIVATE
		)
		if app.chromium != nil {
			app.chromium.Resize()
		}
		return 0

	case wmSettingChange:
		app.applyWindowTheme()

	case wmPowerBroadcast:
		switch wParam {
		case pbtApmSuspend:
			app.opts.Manager.SetSleeping(true)
		case pbtApmResumeAutomatic, pbtApmResumeSuspend:
			app.opts.Manager.SetSleeping(false)
		}
		return 1

	case wmClose:
		app.mu.Lock()
		quitting := app.quitting
		minimize := app.snap.Settings.MinimizeToTray
		app.mu.Unlock()
		if !quitting && minimize {
			procShowWindow.Call(hwnd, swHide)
			return 0
		}
		app.quitNow()
		return 0

	case wmAppTray:
		if app.tray != nil {
			app.tray.HandleMessage(lParam)
		}
		return 0

	case wmAppShow:
		app.ShowWindow()
		return 0

	case wmAppTheme:
		app.applyWindowTheme()
		return 0

	case wmAppTrayUpdate:
		if app.tray != nil {
			app.mu.Lock()
			snap := app.snap
			app.mu.Unlock()
			app.tray.UpdateTooltip(snap)
		}
		return 0

	case wmAppQuit:
		app.quitNow()
		return 0

	case wmDestroy:
		procPostQuitMessage.Call(0)
		return 0
	}

	ret, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
	return ret
}

func (a *App) quittingState(app *App) bool {
	return app.quitting
}

func enableDPIAwareness() {
	// DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (HANDLE)-4
	const perMonitorV2 = ^uintptr(3)
	if procSetProcessDpiAwarenessCtx.Find() == nil {
		procSetProcessDpiAwarenessCtx.Call(perMonitorV2)
		return
	}
	if procSetProcessDPIAware.Find() == nil {
		procSetProcessDPIAware.Call()
	}
}

func getSystemDPI() int32 {
	if procGetDpiForSystem.Find() == nil {
		if d, _, _ := procGetDpiForSystem.Call(); d > 0 {
			return int32(d)
		}
	}
	return 96
}

func getWindowDPI(hwnd uintptr) int32 {
	if hwnd != 0 && procGetDpiForWindow.Find() == nil {
		if d, _, _ := procGetDpiForWindow.Call(hwnd); d > 0 {
			return int32(d)
		}
	}
	return getSystemDPI()
}

func scaleDPI(px int32, dpi int32) int32 {
	return (px * dpi) / 96
}

func centeredPos(w, h int32) (int32, int32) {
	var wa rect
	ret, _, _ := procSystemParametersInfoW.Call(spiGetWorkArea, 0, uintptr(unsafe.Pointer(&wa)), 0)
	if ret == 0 {
		return 120, 80
	}
	x := wa.Left + (wa.Right-wa.Left-w)/2
	y := wa.Top + (wa.Bottom-wa.Top-h)/2
	if x < wa.Left {
		x = wa.Left
	}
	if y < wa.Top {
		y = wa.Top
	}
	return x, y
}

func isWindowsDarkTheme() bool {
	k, err := registry.OpenKey(registry.CURRENT_USER, `Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`, registry.QUERY_VALUE)
	if err != nil {
		return false
	}
	defer k.Close()
	val, _, err := k.GetIntegerValue("AppsUseLightTheme")
	if err != nil {
		return false
	}
	return val == 0
}

func openInDefaultBrowser(url string) {
	verb, _ := syscall.UTF16PtrFromString("open")
	target, _ := syscall.UTF16PtrFromString(url)
	procShellExecuteW.Call(0, uintptr(unsafe.Pointer(verb)), uintptr(unsafe.Pointer(target)), 0, 0, swShow)
}
