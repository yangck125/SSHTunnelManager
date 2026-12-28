//! Windows (WebView2) and macOS (WKWebView) shell built on tao + wry + tray-icon.

use super::icon::StatusMark;
use super::{OnExit, Options};
use crate::manager::{Manager, Snapshot};
use crate::server::Hooks;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tao::window::{Theme, Window, WindowBuilder};
use tray_icon::menu::{Icon, IconMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

const TITLE: &str = "SSH Tunnel Manager";
const MAX_TRAY_TUNNELS: usize = 24;
/// Pixels of a status mark: Windows menus draw 16×16 bitmaps, macOS shows 18 pt (@2x here).
const MARK_SIZE: u32 = if cfg!(windows) { 16 } else { 36 };

enum UserEvent {
    Show,
    Quit,
    Theme(String),
    StateChanged,
    Tray(TrayIconEvent),
    Menu(MenuEvent),
}

pub struct Gui {
    event_loop: EventLoop<UserEvent>,
    proxy: Arc<Mutex<EventLoopProxy<UserEvent>>>,
}

impl Gui {
    pub fn new() -> Gui {
        let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
        let proxy = Arc::new(Mutex::new(event_loop.create_proxy()));
        Gui { event_loop, proxy }
    }

    fn sender(&self) -> impl Fn(UserEvent) + Send + Sync + Clone + 'static {
        let proxy = self.proxy.clone();
        move |event| {
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(event);
            }
        }
    }

    pub fn hooks(&self) -> Hooks {
        let (show, quit, theme) = (self.sender(), self.sender(), self.sender());
        Hooks {
            on_theme_changed: Some(Arc::new(move |t| theme(UserEvent::Theme(t)))),
            on_quit: Some(Arc::new(move || quit(UserEvent::Quit))),
            on_show: Some(Arc::new(move || show(UserEvent::Show))),
        }
    }

    pub fn run(self, opts: Options, on_exit: OnExit) {
        let send = self.sender();
        #[allow(unused_mut)]
        let Gui { mut event_loop, .. } = self;

        #[cfg(target_os = "macos")]
        {
            use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
            event_loop.set_activation_policy(ActivationPolicy::Accessory);
        }

        let tray_send = send.clone();
        TrayIconEvent::set_event_handler(Some(move |e| tray_send(UserEvent::Tray(e))));
        let menu_send = send.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| menu_send(UserEvent::Menu(e)))));
        let state_send = send.clone();
        opts.manager.on_change(move || state_send(UserEvent::StateChanged));

        let window = Rc::new(build_window(&event_loop));
        let mut web_context = WebContext::new(webview_data_dir());
        let theme = opts.manager.settings().theme;
        let dark = is_dark(&window, &theme);
        let webview = build_webview(&window, &mut web_context, &opts.url, dark);
        #[cfg(windows)]
        let caption = super::caption::Caption::new(&window, dark);

        let mut app = App {
            window,
            webview,
            _web_context: web_context,
            tray: None,
            tray_key: String::new(),
            #[cfg(windows)]
            caption,
            #[cfg(target_os = "macos")]
            menu_language: "",
            url: opts.url,
            mgr: opts.manager,
            theme,
            on_exit,
            quitting: false,
        };
        let start_minimized = opts.start_minimized;

        event_loop.run(move |event, _target, control_flow| {
            *control_flow = ControlFlow::Wait;
            match event {
                Event::NewEvents(StartCause::Init) => {
                    #[cfg(target_os = "macos")]
                    app.refresh_app_menu();
                    app.apply_theme();
                    app.tray = build_tray(&app.mgr.snapshot());
                    app.tray_key.clear();
                    app.refresh_tray();
                    if !start_minimized {
                        app.show();
                    }
                }
                Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                    if !app.quitting && app.mgr.settings().minimize_to_tray {
                        app.hide();
                    } else {
                        app.quit(control_flow);
                    }
                }
                Event::WindowEvent { event: WindowEvent::ThemeChanged(_), .. } => app.apply_theme(),
                #[cfg(target_os = "macos")]
                Event::Reopen { .. } => app.show(),
                Event::UserEvent(UserEvent::Show) => app.show(),
                Event::UserEvent(UserEvent::Quit) => app.quit(control_flow),
                Event::UserEvent(UserEvent::Theme(t)) => {
                    app.theme = t;
                    app.apply_theme();
                }
                Event::UserEvent(UserEvent::StateChanged) => {
                    #[cfg(target_os = "macos")]
                    app.refresh_app_menu();
                    app.refresh_tray();
                }
                Event::UserEvent(UserEvent::Tray(e)) => match e {
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                    | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => app.show(),
                    _ => {}
                },
                Event::UserEvent(UserEvent::Menu(e)) => app.handle_menu(e.id().as_ref(), control_flow),
                Event::LoopDestroyed => (app.on_exit)(),
                _ => {}
            }
            #[cfg(windows)]
            if *control_flow == ControlFlow::Wait
                && let Some(next) = app.caption.follow(&app.window, is_dark(&app.window, &app.theme))
            {
                *control_flow = ControlFlow::WaitUntil(next);
            }
        });
    }
}

struct App {
    window: Rc<Window>,
    webview: Option<WebView>,
    _web_context: WebContext,
    tray: Option<TrayIcon>,
    tray_key: String,
    #[cfg(windows)]
    caption: super::caption::Caption,
    /// Language the macOS application menu was built in.
    #[cfg(target_os = "macos")]
    menu_language: &'static str,
    url: String,
    mgr: Manager,
    theme: String,
    on_exit: OnExit,
    quitting: bool,
}

impl App {
    fn show(&mut self) {
        let Some(webview) = &self.webview else {
            // WebView runtime missing: fall back to the default browser.
            open_external(&self.url);
            return;
        };
        #[cfg(windows)]
        {
            use wry::{MemoryUsageLevel, WebViewExtWindows};
            let _ = webview.set_memory_usage_level(MemoryUsageLevel::Normal);
            let _ = webview.set_visible(true);
        }
        // Give the page the keyboard before the window appears. If AppKit has to pick the first
        // responder itself, WebKit focuses a button in the page and draws a focus ring around it.
        #[cfg(target_os = "macos")]
        let _ = webview.focus();
        self.window.set_visible(true);
        if self.window.is_minimized() {
            self.window.set_minimized(false);
        }
        self.window.set_focus();
    }

    /// Hides to the tray and lets the web engine trim memory while nobody looks at it.
    fn hide(&mut self) {
        self.window.set_visible(false);
        // WKWebView throttles itself with its window; hiding the view too would make it lose the
        // keyboard focus (see `show`).
        #[cfg(windows)]
        if let Some(webview) = &self.webview {
            use wry::{MemoryUsageLevel, WebViewExtWindows};
            let _ = webview.set_visible(false);
            let _ = webview.set_memory_usage_level(MemoryUsageLevel::Low);
        }
    }

    fn quit(&mut self, control_flow: &mut ControlFlow) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.window.set_visible(false);
        self.tray = None;
        // Blocks until every ssh process exited and released its ports.
        (self.on_exit)();
        *control_flow = ControlFlow::Exit;
    }

    fn apply_theme(&self) {
        let pref = match self.theme.as_str() {
            "dark" => Some(Theme::Dark),
            "light" => Some(Theme::Light),
            _ => None,
        };
        self.window.set_theme(pref);
        let dark = is_dark(&self.window, &self.theme);
        if let Some(webview) = &self.webview {
            let _ = webview.set_background_color(background(dark));
        }
    }

    #[cfg(target_os = "macos")]
    fn refresh_app_menu(&mut self) {
        let language = crate::i18n::code();
        if self.menu_language != language {
            self.menu_language = language;
            install_app_menu();
        }
    }

    fn refresh_tray(&mut self) {
        let Some(tray) = &self.tray else { return };
        let snap = self.mgr.snapshot();
        let key = tray_key(&snap);
        if key == self.tray_key {
            return;
        }
        self.tray_key = key;
        let _ = tray.set_tooltip(Some(tooltip(&snap)));
        tray.set_menu(Some(Box::new(tray_menu(&snap))));
    }

    fn handle_menu(&mut self, id: &str, control_flow: &mut ControlFlow) {
        match id {
            "open" => self.show(),
            "hide" => self.hide(),
            "quit" => self.quit(control_flow),
            "connect-all" => {
                let _ = self.mgr.connect_all();
            }
            "disconnect-all" => {
                let _ = self.mgr.disconnect_all();
            }
            _ => {
                if let Some(tunnel_id) = id.strip_prefix("tunnel:") {
                    let enabled = self.mgr.snapshot().tunnels.iter().find(|t| t.id == tunnel_id).map(|t| t.enabled);
                    if let Some(enabled) = enabled {
                        let _ = self.mgr.set_enabled(tunnel_id, !enabled);
                    }
                    self.refresh_tray();
                }
            }
        }
    }
}

fn build_window(event_loop: &EventLoop<UserEvent>) -> Window {
    let builder = WindowBuilder::new().with_title(TITLE).with_visible(false);

    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
        let icon = tao::window::Icon::from_resource(1, None).ok();
        builder
            .with_window_classname("SSHTunnelManagerMainWnd")
            .with_window_icon(icon)
            .with_inner_size(LogicalSize::new(760.0, 620.0))
            .with_min_inner_size(LogicalSize::new(520.0, 420.0))
    };

    #[cfg(target_os = "macos")]
    let builder = {
        use tao::dpi::LogicalPosition;
        use tao::platform::macos::WindowBuilderExtMacOS;
        builder
            .with_inner_size(LogicalSize::new(1040.0, 760.0))
            .with_min_inner_size(LogicalSize::new(760.0, 520.0))
            .with_titlebar_transparent(true)
            .with_title_hidden(true)
            .with_fullsize_content_view(true)
            // Vertically align the traffic lights with the web toolbar buttons.
            .with_traffic_light_inset(LogicalPosition::new(20.0, 22.0))
            .with_automatic_window_tabbing(false)
            // Minimizing would leave a Dock tile for a menu-bar app; Cmd+M hides instead.
            .with_minimizable(false)
    };

    let window = builder.build(event_loop).expect("create main window");
    if let Some(monitor) = window.current_monitor() {
        let (m, pos, w) = (monitor.size(), monitor.position(), window.outer_size());
        let x = pos.x + (m.width as i32 - w.width as i32).max(0) / 2;
        let y = pos.y + (m.height as i32 - w.height as i32).max(0) / 2;
        window.set_outer_position(PhysicalPosition::new(x, y));
    }
    window
}

fn webview_data_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")?;
        let dir = std::path::PathBuf::from(base).join("SSHTunnelManager").join("WebView2");
        let _ = std::fs::create_dir_all(&dir);
        Some(dir)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn is_local(url: &str) -> bool {
    let rest = url.strip_prefix("http://").unwrap_or("");
    rest.starts_with("127.0.0.1:") || rest.starts_with("localhost:") || url.starts_with("about:") || url.starts_with("data:")
}

/// Lets a mouse-down on empty toolbar space drag the window (macOS has no native title bar here).
/// Also replaces WebKit's context menu, which offers to reload the page and is always in the
/// system language: text gets the menu of `show_edit_menu`, everything else none.
#[cfg(target_os = "macos")]
const PAGE_SCRIPT: &str = r#"
document.addEventListener('mousedown', (e) => {
  if (e.button !== 0 || e.detail > 1 || e.clientY > 44) return;
  if (e.target.closest('button, a, input, select, textarea, label, [role="button"], [contenteditable]')) return;
  window.ipc.postMessage('drag');
}, true);
document.addEventListener('contextmenu', (e) => {
  e.preventDefault();
  const field = e.target.closest('input:not([type="checkbox"]), textarea');
  const selected = field
    ? field.selectionStart !== field.selectionEnd
    : getComputedStyle(e.target).webkitUserSelect === 'text' && !getSelection().isCollapsed;
  const items = [...(selected && field ? ['cut'] : []), ...(selected ? ['copy'] : []), ...(field ? ['paste', 'select-all'] : [])];
  if (items.length) window.ipc.postMessage('menu ' + items.join(' '));
});
"#;

fn build_webview(window: &Rc<Window>, context: &mut WebContext, url: &str, dark: bool) -> Option<WebView> {
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_url(url)
        .with_background_color(background(dark))
        .with_devtools(false)
        .with_hotkeys_zoom(false)
        .with_navigation_handler(|target| {
            if is_local(&target) {
                return true;
            }
            open_external(&target);
            false
        })
        .with_new_window_req_handler(|target, _| {
            if !is_local(&target) {
                open_external(&target);
            }
            NewWindowResponse::Deny
        })
        .with_download_started_handler(|_url, path| {
            #[cfg(target_os = "macos")]
            if let Some(dest) = downloads_destination(path) {
                *path = dest;
            }
            let _ = path;
            true
        });

    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_default_context_menus(false)
    };

    #[cfg(target_os = "macos")]
    let builder = {
        let window = window.clone();
        builder.with_initialization_script(PAGE_SCRIPT).with_ipc_handler(move |req| {
            if req.body() == "drag" {
                let _ = window.drag_window();
            } else if let Some(items) = req.body().strip_prefix("menu ") {
                show_edit_menu(&window, items);
            }
        })
    };

    builder.build(&**window).ok()
}

/// ~/Downloads/<name>, numbered so an existing export is never overwritten.
#[cfg(target_os = "macos")]
fn downloads_destination(suggested: &std::path::Path) -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("HOME")?).join("Downloads");
    let name = suggested.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "tunnels.json".into());
    let (stem, ext) = name.rsplit_once('.').map_or((name.clone(), String::new()), |(s, e)| (s.to_string(), format!(".{e}")));
    let mut candidate = dir.join(&name);
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} {n}{ext}"));
        n += 1;
    }
    Some(candidate)
}

fn background(dark: bool) -> (u8, u8, u8, u8) {
    if dark { (28, 28, 30, 255) } else { (245, 245, 247, 255) }
}

fn is_dark(window: &Window, pref: &str) -> bool {
    match pref {
        "dark" => true,
        "light" => false,
        _ => window.theme() == Theme::Dark,
    }
}

pub fn open_external(url: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(url));
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn();
    }
}

fn tooltip(snap: &Snapshot) -> String {
    if !snap.online {
        tr!("{TITLE} · 网络已断开", "{TITLE} · Offline")
    } else if snap.connected_count > 0 {
        tr!("{TITLE} · {}/{} 已连接", "{TITLE} · {}/{} connected", snap.connected_count, snap.tunnels.len())
    } else if !snap.tunnels.is_empty() {
        tr!("{TITLE} · {} 条隧道已停止", "{TITLE} · {} stopped", snap.tunnels.len())
    } else {
        TITLE.to_string()
    }
}

/// Everything the tray shows; the menu is rebuilt only when this changes.
fn tray_key(snap: &Snapshot) -> String {
    let mut key = format!("{}|{}|{}|", snap.language, tooltip(snap), snap.active_count);
    for t in snap.tunnels.iter().take(MAX_TRAY_TUNNELS) {
        key.push_str(&format!("{}\u{1}{}\u{1}{:?}\u{2}", t.id, t.display_name, StatusMark::of(&t.status)));
    }
    key
}

fn tray_menu(snap: &Snapshot) -> Menu {
    let menu = Menu::new();
    if !snap.online {
        let _ = menu.append(&MenuItem::with_id("offline", tr!(
            "网络已断开，等待恢复",
            "Offline, waiting for the network"
        ), false, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    for t in snap.tunnels.iter().take(MAX_TRAY_TUNNELS) {
        let icon = Icon::from_rgba(StatusMark::of(&t.status).rgba(MARK_SIZE), MARK_SIZE, MARK_SIZE).ok();
        // A single "&" would mark a keyboard mnemonic and disappear.
        let label = t.display_name.replace('&', "&&");
        let _ = menu.append(&IconMenuItem::with_id(format!("tunnel:{}", t.id), label, true, icon, None));
    }
    if !snap.tunnels.is_empty() {
        let _ = menu.append(&PredefinedMenuItem::separator());
        if snap.active_count > 0 {
            let _ = menu.append(&MenuItem::with_id("disconnect-all", tr!("全部断开", "Disconnect All"), true, None));
        } else {
            let _ = menu.append(&MenuItem::with_id("connect-all", tr!("全部连接", "Connect All"), true, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    // Short tunnel names would leave the menu cramped, so it gets a minimum width. Win32 menus
    // have no such setting: trailing em spaces widen one item instead.
    let mut open = tr!("打开主窗口", "Open Window");
    if cfg!(windows) {
        open.push_str(&"\u{2003}".repeat(10));
    }
    let _ = menu.append(&MenuItem::with_id("open", open, true, None));
    let _ = menu.append(&MenuItem::with_id("quit", tr!("退出", "Quit"), true, None));
    #[cfg(target_os = "macos")]
    {
        use tray_icon::menu::ContextMenu;
        // SAFETY: ns_menu() returns the NSMenu owned by `menu`, which outlives this borrow.
        let ns_menu = unsafe { &*menu.ns_menu().cast::<objc2_app_kit::NSMenu>() };
        ns_menu.setMinimumWidth(240.0);
    }
    menu
}

fn build_tray(snap: &Snapshot) -> Option<TrayIcon> {
    let builder = TrayIconBuilder::new()
        .with_tooltip(tooltip(snap))
        .with_menu(Box::new(tray_menu(snap)))
        .with_menu_on_left_click(false);

    #[cfg(windows)]
    let builder = match tray_icon::Icon::from_resource(1, None) {
        Ok(icon) => builder.with_icon(icon),
        Err(_) => builder,
    };

    #[cfg(target_os = "macos")]
    let builder = {
        // 18 pt at 2x. Without the scale factor the image counts as 36 pt, is capped to 22 pt and
        // gets resampled, which blurs it on Retina displays.
        const SIZE: u32 = 36;
        match tray_icon::Icon::from_rgba_with_scale(super::icon::tunnel_glyph_rgba(SIZE), SIZE, SIZE, 2.0) {
            Ok(icon) => builder.with_icon_templated(icon).with_autosave_name("SSHTunnelManager"),
            Err(_) => builder,
        }
    };

    builder.build().ok()
}

/// Context menu for text, in the language of the interface.
#[cfg(target_os = "macos")]
fn show_edit_menu(window: &Window, items: &str) {
    use tao::platform::macos::WindowExtMacOS;
    use tray_icon::menu::ContextMenu;
    let menu = Menu::new();
    for item in items.split(' ') {
        let _ = match item {
            "cut" => menu.append(&PredefinedMenuItem::cut(Some(&tr!("剪切", "Cut")))),
            "copy" => menu.append(&PredefinedMenuItem::copy(Some(&tr!("拷贝", "Copy")))),
            "paste" => menu.append(&PredefinedMenuItem::paste(Some(&tr!("粘贴", "Paste")))),
            "select-all" => menu.append(&PredefinedMenuItem::select_all(Some(&tr!("全选", "Select All")))),
            _ => Ok(()),
        };
    }
    // SAFETY: the window is alive, and its content view (wry replaced the one tao knows) is in it.
    unsafe {
        let ns_window = &*window.ns_window().cast::<objc2_app_kit::NSWindow>();
        if let Some(view) = ns_window.contentView() {
            menu.show_context_menu_for_nsview(objc2::rc::Retained::as_ptr(&view).cast(), None);
        }
    }
}

/// macOS application menu: About, Edit (so Cmd+C/V/X/A work in the web view), window and quit items.
#[cfg(target_os = "macos")]
fn install_app_menu() {
    use tray_icon::menu::{AboutMetadata, Submenu, accelerator::Accelerator};
    let app_menu = Submenu::new("SSH Tunnel Manager", true);
    let about = AboutMetadata {
        name: Some(TITLE.into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    };
    let hide: Accelerator = "CmdOrCtrl+M".parse().unwrap();
    let quit: Accelerator = "CmdOrCtrl+Q".parse().unwrap();
    let _ = app_menu.append_items(&[
        &PredefinedMenuItem::about(Some(&tr!("关于 SSH Tunnel Manager", "About SSH Tunnel Manager")), Some(about)),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::close_window(Some(&tr!("关闭窗口", "Close Window"))),
        &MenuItem::with_id("hide", tr!("隐藏窗口", "Hide Window"), true, Some(hide)),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("quit", tr!("退出 SSH Tunnel Manager", "Quit SSH Tunnel Manager"), true, Some(quit)),
    ]);
    let edit = Submenu::new(tr!("编辑", "Edit"), true);
    let _ = edit.append_items(&[
        &PredefinedMenuItem::undo(Some(&tr!("撤销", "Undo"))),
        &PredefinedMenuItem::redo(Some(&tr!("重做", "Redo"))),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::cut(Some(&tr!("剪切", "Cut"))),
        &PredefinedMenuItem::copy(Some(&tr!("拷贝", "Copy"))),
        &PredefinedMenuItem::paste(Some(&tr!("粘贴", "Paste"))),
        &PredefinedMenuItem::select_all(Some(&tr!("全选", "Select All"))),
    ]);
    let menu = Menu::new();
    let _ = menu.append_items(&[&app_menu, &edit]);
    menu.init_for_nsapp();
    // The menu must outlive the event loop.
    std::mem::forget(menu);
}
