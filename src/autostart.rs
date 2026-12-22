//! Launch-at-login registration.

#[cfg(windows)]
mod imp {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "SSHTunnelManager";

    pub fn is_enabled() -> bool {
        unsafe {
            let mut key: HKEY = null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, KEY_QUERY_VALUE, &mut key) != 0 {
                return false;
            }
            let mut size: u32 = 0;
            let rc = RegQueryValueExW(key, wide(VALUE_NAME).as_ptr(), null(), null_mut(), null_mut(), &mut size);
            RegCloseKey(key);
            rc == 0 && size > 2
        }
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        unsafe {
            let mut key: HKEY = null_mut();
            let rc = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut key,
                null_mut(),
            );
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc as i32).to_string());
            }
            let rc = if enabled {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let value = wide(&format!("\"{}\" --minimized", exe.display()));
                RegSetValueExW(key, wide(VALUE_NAME).as_ptr(), 0, REG_SZ, value.as_ptr() as *const u8, (value.len() * 2) as u32)
            } else {
                match RegDeleteValueW(key, wide(VALUE_NAME).as_ptr()) {
                    ERROR_FILE_NOT_FOUND => 0,
                    rc => rc,
                }
            };
            RegCloseKey(key);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc as i32).to_string());
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;

    const LABEL: &str = "com.yangck.SSHTunnelManager";

    fn plist_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
    }

    pub fn is_enabled() -> bool {
        plist_path().is_some_and(|p| p.exists())
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let path = plist_path().ok_or_else(|| tr!("无法确定用户目录", "Could not find your home folder"))?;
        if !enabled {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // Quarantined apps opened outside /Applications run from a random temporary mount.
        if exe.to_string_lossy().contains("/AppTranslocation/") {
            return Err(tr!(
                "请先将应用移到「应用程序」文件夹，重新打开后再启用",
                "Move the app to the Applications folder and reopen it before turning this on"
            ));
        }
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n    <key>Label</key><string>{LABEL}</string>\n    <key>ProgramArguments</key>\n    <array><string>{}</string><string>--minimized</string></array>\n    <key>RunAtLoad</key><true/>\n    <key>ProcessType</key><string>Interactive</string>\n</dict>\n</plist>\n",
            xml_escape(&exe.to_string_lossy())
        );
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, plist).map_err(|e| e.to_string())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn is_enabled() -> bool {
        false
    }
    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        if enabled { Err(tr!("当前系统不支持", "Not supported on this system")) } else { Ok(()) }
    }
}

pub use imp::{is_enabled, set_enabled};

/// Points an existing registration at this executable, in case the app was moved.
pub fn refresh() {
    if is_enabled() {
        let _ = set_enabled(true);
    }
}
