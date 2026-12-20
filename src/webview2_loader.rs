//! Replacement for Microsoft's `WebView2Loader.dll` (which Windows does not ship).
//!
//! It finds the installed Evergreen WebView2 runtime via the EdgeUpdate registry keys,
//! loads its `EmbeddedBrowserWebView.dll` and calls `CreateWebViewEnvironmentWithOptionsInternal`.
//! This mirrors go-webview2's pure-Go loader that v1.0 used, so the app stays a single .exe.
//! The vendored webview2-com-sys declares these two functions without a DLL import.

use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{E_FAIL, E_POINTER, ERROR_FILE_NOT_FOUND, GetLastError, S_OK};
use windows_sys::Win32::System::Com::CoTaskMemAlloc;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RegGetValueW,
};
use windows_sys::core::{HRESULT, PCWSTR, PWSTR};

/// Stable, Beta, Dev and Canary runtime channels, in preference order.
const CHANNELS: [&str; 4] = [
    "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    "{2CD8A007-E189-409D-A2C8-9AF4EF3C72AA}",
    "{0D50BFEC-CD6A-4F9A-964C-C7416E3ACB10}",
    "{65C35B14-6C1D-4122-AC46-7148CC9D6497}",
];
const MIN_VERSION: [u32; 4] = [86, 0, 616, 0];

#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "arm64";
#[cfg(target_arch = "x86")]
const ARCH: &str = "x86";

type CreateInternal = unsafe extern "system" fn(
    unknown: usize,
    runtime_type: i32,
    user_data_folder: PCWSTR,
    options: *mut c_void,
    handler: *mut c_void,
) -> HRESULT;

fn hresult_from_win32(code: u32) -> HRESULT {
    if code == 0 { S_OK } else { ((code & 0xFFFF) | 0x8007_0000) as HRESULT }
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// A non-empty path argument, or `None` for null / empty strings.
unsafe fn path_arg(p: PCWSTR) -> Option<PathBuf> {
    if p.is_null() {
        return None;
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    if len == 0 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(p, len) };
    Some(PathBuf::from(OsString::from_wide(slice)))
}

fn parse_version(s: &str) -> Option<[u32; 4]> {
    let mut out = [0u32; 4];
    let mut parts = s.split('.');
    for slot in out.iter_mut() {
        *slot = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn reg_string(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    let (subkey, value) = (wide(OsStr::new(subkey)), wide(OsStr::new(value)));
    let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY;
    let mut size: u32 = 0;
    unsafe {
        if RegGetValueW(root, subkey.as_ptr(), value.as_ptr(), flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) != 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        if RegGetValueW(root, subkey.as_ptr(), value.as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut size) != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn client_dll_in(folder: &Path) -> Option<PathBuf> {
    let dll = folder.join("EBWebView").join(ARCH).join("EmbeddedBrowserWebView.dll");
    dll.is_file().then_some(dll)
}

/// The installed runtime's client DLL and version (machine-wide first, then per-user).
fn find_installed() -> Option<(PathBuf, String)> {
    for guid in CHANNELS {
        let subkey = format!(r"Software\Microsoft\EdgeUpdate\ClientState\{guid}");
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let Some(folder) = reg_string(root, &subkey, "EBWebView").filter(|f| !f.is_empty()) else { continue };
            let folder = PathBuf::from(folder);
            let Some(version) = folder.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            match parse_version(&version) {
                Some(v) if v >= MIN_VERSION => {}
                _ => continue,
            }
            if let Some(dll) = client_dll_in(&folder) {
                return Some((dll, version));
            }
        }
    }
    None
}

fn fixed_runtime_folder(folder: PathBuf) -> PathBuf {
    if folder.is_absolute() {
        return folder;
    }
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    exe_dir.map_or(folder.clone(), |dir| dir.join(folder))
}

fn default_user_data_folder() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("SSHTunnelManager").join("WebView2")
}

/// # Safety
/// Same contract as the function of this name in Microsoft's WebView2 loader.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(
    browser_executable_folder: PCWSTR,
    user_data_folder: PCWSTR,
    environment_options: *mut c_void,
    environment_created_handler: *mut c_void,
) -> HRESULT {
    if environment_created_handler.is_null() {
        return E_POINTER;
    }
    // Runtime type 1 = fixed-version runtime next to the app, 0 = installed Evergreen runtime.
    let located = match unsafe { path_arg(browser_executable_folder) } {
        Some(folder) => client_dll_in(&fixed_runtime_folder(folder)).map(|dll| (dll, 1)),
        None => find_installed().map(|(dll, _)| (dll, 0)),
    };
    let Some((dll, runtime_type)) = located else {
        return hresult_from_win32(ERROR_FILE_NOT_FOUND);
    };

    let user_data = match unsafe { path_arg(user_data_folder) } {
        Some(p) => p,
        None => default_user_data_folder(),
    };
    let _ = std::fs::create_dir_all(&user_data);
    let user_data = wide(user_data.as_os_str());

    unsafe {
        // The module stays loaded for the lifetime of the process, like the official loader.
        let module = LoadLibraryExW(wide(dll.as_os_str()).as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
        if module.is_null() {
            return hresult_from_win32(GetLastError());
        }
        let Some(proc) = GetProcAddress(module, c"CreateWebViewEnvironmentWithOptionsInternal".as_ptr() as *const u8) else {
            return E_FAIL;
        };
        let create: CreateInternal = std::mem::transmute(proc);
        create(1, runtime_type, user_data.as_ptr(), environment_options, environment_created_handler)
    }
}

/// # Safety
/// Same contract as the function of this name in Microsoft's WebView2 loader.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(
    browser_executable_folder: PCWSTR,
    version_info: *mut PWSTR,
) -> HRESULT {
    if version_info.is_null() {
        return E_POINTER;
    }
    unsafe { *version_info = std::ptr::null_mut() };
    let version = match unsafe { path_arg(browser_executable_folder) } {
        Some(folder) => {
            let folder = fixed_runtime_folder(folder);
            client_dll_in(&folder).and_then(|_| folder.file_name().map(|n| n.to_string_lossy().into_owned()))
        }
        None => find_installed().map(|(_, v)| v),
    };
    let Some(version) = version else {
        return hresult_from_win32(ERROR_FILE_NOT_FOUND);
    };
    let text: Vec<u16> = version.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mem = CoTaskMemAlloc(text.len() * 2) as *mut u16;
        if mem.is_null() {
            return hresult_from_win32(8); // ERROR_NOT_ENOUGH_MEMORY
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), mem, text.len());
        *version_info = mem;
    }
    S_OK
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert_eq!(super::parse_version("120.0.2210.91"), Some([120, 0, 2210, 91]));
        assert!(super::parse_version("86.0.616.0").unwrap() >= super::MIN_VERSION);
        assert!(super::parse_version("85.9.1.1").unwrap() < super::MIN_VERSION);
        assert_eq!(super::parse_version("1.2.3"), None);
    }
}
