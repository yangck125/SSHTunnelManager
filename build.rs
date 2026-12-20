//! Build script: web icon extraction and Windows PE resources.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico_path = root.join("assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.ico");
    for f in ["index.html", "styles.css", "app.js"] {
        println!("cargo:rerun-if-changed=web/{f}");
    }

    let ico = fs::read(&ico_path).expect("read assets/app.ico");
    fs::write(out.join("app-icon.png"), largest_png(&ico)).expect("write app-icon.png");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources(&root, &out, &ico_path);
    }
}

/// Returns the largest PNG-compressed image stored in an .ico file.
fn largest_png(ico: &[u8]) -> Vec<u8> {
    let u16le = |o: usize| u16::from_le_bytes([ico[o], ico[o + 1]]) as usize;
    let u32le = |o: usize| u32::from_le_bytes([ico[o], ico[o + 1], ico[o + 2], ico[o + 3]]) as usize;
    let count = u16le(4);
    let mut best: Option<(usize, &[u8])> = None;
    for i in 0..count {
        let entry = 6 + 16 * i;
        let width = if ico[entry] == 0 { 256 } else { ico[entry] as usize };
        let (size, offset) = (u32le(entry + 8), u32le(entry + 12));
        let data = &ico[offset..offset + size];
        if data.starts_with(b"\x89PNG") && best.is_none_or(|(w, _)| width > w) {
            best = Some((width, data));
        }
    }
    best.expect("app.ico contains no PNG image").1.to_vec()
}

fn rc_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn windows_resources(root: &Path, out: &Path, ico: &Path) {
    let manifest = out.join("app.manifest");
    fs::write(&manifest, MANIFEST.replace("{VERSION}", &format!("{VERSION}.0"))).unwrap();
    let commas = format!("{},0", VERSION.replace('.', ","));
    let rc = format!(
        r#"1 ICON "{ico}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "SSH Tunnel Manager"
      VALUE "FileDescription", "SSH Tunnel Manager"
      VALUE "FileVersion", "{VERSION}.0"
      VALUE "InternalName", "SSHTunnelManager"
      VALUE "OriginalFilename", "SSHTunnelManager.exe"
      VALUE "ProductName", "SSH Tunnel Manager"
      VALUE "ProductVersion", "{VERSION}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = rc_path(ico),
        manifest = rc_path(&manifest),
    );
    let rc_file = out.join("app.rc");
    fs::write(&rc_file, rc).unwrap();
    let _ = root;
    embed_resource::compile(&rc_file, embed_resource::NONE)
        .manifest_required()
        .expect("compile Windows resources (is llvm-mingw's windres on PATH?)");
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="SSHTunnelManager" version="{VERSION}" processorArchitecture="amd64"/>
  <description>SSH Tunnel Manager</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;
