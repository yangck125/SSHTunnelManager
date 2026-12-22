#![cfg_attr(all(windows, not(debug_assertions), not(test)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;

mod autostart;
mod config;
mod gui;
mod instance;
mod manager;
mod netmon;
mod process;
mod server;
mod sshcmd;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
mod webview2_loader;

use std::path::PathBuf;
use std::process::ExitCode;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

struct Args {
    minimized: bool,
    preview_demo: bool,
    config_dir: Option<PathBuf>,
}

/// Accepts `-flag`, `--flag`, `--flag value` and `--flag=value`, like the Go flag package.
fn parse_args() -> Result<Args, String> {
    let mut args = Args { minimized: false, preview_demo: false, config_dir: None };
    let mut it = std::env::args_os().skip(1);
    while let Some(raw) = it.next() {
        let raw = raw.to_string_lossy().into_owned();
        let name = raw.trim_start_matches('-');
        let (name, inline) = match name.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (name, None),
        };
        match name {
            "minimized" => args.minimized = inline.as_deref() != Some("false"),
            "preview-demo" => args.preview_demo = inline.as_deref() != Some("false"),
            "config-dir" => {
                let value = match inline {
                    Some(v) => v,
                    None => it.next().ok_or_else(|| tr!(
                        "--config-dir 需要一个目录",
                        "--config-dir needs a directory"
                    ))?.to_string_lossy().into_owned(),
                };
                args.config_dir = Some(PathBuf::from(value));
            }
            // macOS may pass a process serial number when launched from Finder.
            n if n.starts_with("psn_") => {}
            _ => return Err(tr!("未知参数：{raw}", "Unknown argument: {raw}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    // The saved language setting is applied once the configuration is loaded.
    i18n::apply("system");
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    // Hold the lock before the manager recovers processes left by a previous run.
    let lock = if args.preview_demo {
        None
    } else {
        match instance::acquire() {
            Some(lock) => Some(lock),
            None => {
                instance::activate_existing();
                return ExitCode::SUCCESS;
            }
        }
    };

    #[cfg(windows)]
    if !args.preview_demo && args.config_dir.is_none() {
        std::thread::spawn(shortcut::ensure_start_menu_shortcut);
    }

    // Debug builds must not take over the installed app's registration.
    if !cfg!(debug_assertions) && !args.preview_demo && args.config_dir.is_none() {
        autostart::refresh();
    }

    let mut preview_dir = None;
    let cfg_dir = if args.preview_demo {
        let dir = std::env::temp_dir().join(format!("sshtunnel-preview-{}", server::random_hex(6)));
        preview_dir = Some(dir.clone());
        dir
    } else if let Some(dir) = args.config_dir.clone() {
        dir
    } else {
        match config::default_dir() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("failed to resolve config dir: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    let store = match config::Store::new(&cfg_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to initialize config store: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Two worker threads are plenty: the work is I/O bound and mostly idle.
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("tunnel-rt")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("failed to start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mgr = match manager::Manager::new(store, APP_VERSION, runtime.handle().clone()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("failed to initialize tunnel manager: {e}");
            return ExitCode::FAILURE;
        }
    };

    let gui = gui::Gui::new();
    {
        let _guard = runtime.enter();
        if args.preview_demo {
            mgr.seed_demo_data();
        } else {
            // A load error is shown in the UI banner instead of aborting.
            let _ = mgr.start();
        }
    }
    let monitors = netmon::start(mgr.clone());

    let server = match runtime.block_on(server::start(mgr.clone(), gui.hooks())) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to start local UI server: {e}");
            runtime.block_on(mgr.shutdown());
            return ExitCode::FAILURE;
        }
    };
    if let Some(lock) = &lock {
        lock.publish(server.port(), server.token());
    }

    let url = server.url();
    let shutdown_mgr = mgr.clone();
    let mut exit_state = Some((server, monitors, lock, preview_dir, runtime));
    let on_exit = move || {
        let Some((mut server, monitors, lock, preview_dir, runtime)) = exit_state.take() else { return };
        // Stop every ssh process and wait until their ports are released.
        shutdown_mgr.shutdown_blocking();
        let _stopped_monitors = monitors;
        server.close();
        drop(lock);
        if let Some(dir) = preview_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        runtime.shutdown_timeout(std::time::Duration::from_secs(1));
    };

    gui.run(gui::Options { url, manager: mgr, start_minimized: args.minimized }, Box::new(on_exit));
    ExitCode::SUCCESS
}
