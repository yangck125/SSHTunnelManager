//! Start-menu shortcut for the portable build.
//!
//! v1.0 started PowerShell on every launch (hundreds of ms of CPU). Now the shortcut is
//! only (re)written when it is missing or the executable moved since the last write.

use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::time::Duration;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$target = $env:SSH_TUNNEL_MANAGER_SHORTCUT_TARGET
$programs = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs, [Environment+SpecialFolderOption]::Create)
$linkPath = Join-Path $programs 'SSH Tunnel Manager.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($linkPath)
if ($shortcut.TargetPath -ne $target) {
    $shortcut.TargetPath = $target
    $shortcut.WorkingDirectory = [IO.Path]::GetDirectoryName($target)
    $shortcut.IconLocation = "$target,0"
    $shortcut.Description = 'SSH Tunnel Manager'
    $shortcut.Save()
}
"#;

fn link_path() -> Option<PathBuf> {
    let app_data = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(app_data).join(r"Microsoft\Windows\Start Menu\Programs\SSH Tunnel Manager.lnk"))
}

pub fn ensure_start_menu_shortcut() {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.to_string_lossy().into_owned();
    let Ok(dir) = crate::config::default_dir() else { return };
    let marker = dir.join("shortcut-target.txt");
    let up_to_date = link_path().is_some_and(|p| p.exists())
        && std::fs::read_to_string(&marker).is_ok_and(|t| t == exe);
    if up_to_date {
        return;
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let powershell = format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe");
    let child = std::process::Command::new(powershell)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("SSH_TUNNEL_MANAGER_SHORTCUT_TARGET", &exe)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let Ok(mut child) = child else { return };
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    let _ = crate::config::write_atomic(&marker, exe.as_bytes());
                }
                return;
            }
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                return;
            }
        }
    }
}
