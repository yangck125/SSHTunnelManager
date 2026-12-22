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
    for f in ["index.html", "styles.css", "app.js", "i18n.js"] {
        println!("cargo:rerun-if-changed=web/{f}");
    }

    let ico = fs::read(&ico_path).expect("read assets/app.ico");
    fs::write(out.join("app-icon.png"), largest_png(&ico)).expect("write app-icon.png");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources(&out, &ico);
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

/// Builds the PE resources (icon, manifest, version info) as a COFF object and links it
/// into the executable. Writing the object directly works the same for MSVC, MinGW and
/// llvm-mingw linkers on any build host, with no rc.exe or windres required.
fn windows_resources(out: &Path, ico: &[u8]) {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const RT_VERSION: u16 = 16;
    const RT_MANIFEST: u16 = 24;

    let mut resources: Vec<(u16, u16, Vec<u8>)> = Vec::new();
    let (images, group) = icon_resources(ico);
    for (i, image) in images.into_iter().enumerate() {
        resources.push((RT_ICON, i as u16 + 1, image));
    }
    resources.push((RT_GROUP_ICON, 1, group));
    resources.push((RT_VERSION, 1, version_info()));
    let manifest = MANIFEST.replace("{VERSION}", &format!("{VERSION}.0"));
    resources.push((RT_MANIFEST, 1, manifest.into_bytes()));

    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let obj = coff::resource_object(&arch, resources);
    let path = out.join("app-resources.o");
    fs::write(&path, obj).expect("write resource object");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

/// Splits an .ico file into RT_ICON images and the RT_GROUP_ICON directory pointing at them.
fn icon_resources(ico: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
    let u16le = |o: usize| u16::from_le_bytes([ico[o], ico[o + 1]]);
    let u32le = |o: usize| u32::from_le_bytes([ico[o], ico[o + 1], ico[o + 2], ico[o + 3]]);
    let count = u16le(4);
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&count.to_le_bytes());
    let mut images = Vec::new();
    for i in 0..count as usize {
        let entry = 6 + 16 * i;
        let (size, offset) = (u32le(entry + 8) as usize, u32le(entry + 12) as usize);
        group.extend_from_slice(&ico[entry..entry + 12]); // width .. bytes in resource
        group.extend_from_slice(&(i as u16 + 1).to_le_bytes());
        images.push(ico[offset..offset + size].to_vec());
    }
    (images, group)
}

/// VS_VERSIONINFO with VS_FIXEDFILEINFO plus the usual string table.
fn version_info() -> Vec<u8> {
    let mut parts = VERSION.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor, patch) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let (ms, ls) = ((major << 16) | minor, patch << 16);
    let mut fixed = Vec::new();
    for v in [0xFEEF04BD, 0x0001_0000, ms, ls, ms, ls, 0, 0, 0x0004_0004, 1, 0, 0, 0u32] {
        fixed.extend_from_slice(&v.to_le_bytes());
    }
    let file_version = format!("{VERSION}.0");
    let strings = [
        ("CompanyName", "SSH Tunnel Manager"),
        ("FileDescription", "SSH Tunnel Manager"),
        ("FileVersion", file_version.as_str()),
        ("InternalName", "SSHTunnelManager"),
        ("OriginalFilename", "SSHTunnelManager.exe"),
        ("ProductName", "SSH Tunnel Manager"),
        ("ProductVersion", VERSION),
    ];
    let string_nodes = strings.iter().map(|(k, v)| {
        let value = utf16z(v);
        version_node(k, 1, (value.len() / 2) as u16, &value, &[])
    });
    let table = version_node("040904b0", 1, 0, &[], &string_nodes.collect::<Vec<_>>());
    let string_info = version_node("StringFileInfo", 1, 0, &[], &[table]);
    let translation = version_node("Translation", 0, 4, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let var_info = version_node("VarFileInfo", 1, 0, &[], &[translation]);
    version_node("VS_VERSION_INFO", 0, fixed.len() as u16, &fixed, &[string_info, var_info])
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

/// One version-info block: wLength, wValueLength, wType, key, value, children (4-byte aligned).
fn version_node(key: &str, kind: u16, value_len: u16, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut buf = vec![0, 0];
    buf.extend_from_slice(&value_len.to_le_bytes());
    buf.extend_from_slice(&kind.to_le_bytes());
    buf.extend_from_slice(&utf16z(key));
    pad4(&mut buf);
    buf.extend_from_slice(value);
    for child in children {
        pad4(&mut buf);
        buf.extend_from_slice(child);
    }
    let len = buf.len() as u16;
    buf[0..2].copy_from_slice(&len.to_le_bytes());
    buf
}

/// Minimal COFF object writer for resources, laid out like cvtres output: `.rsrc$01` holds
/// the directory tree and data entries, `.rsrc$02` the resource bytes.
mod coff {
    pub fn resource_object(arch: &str, mut resources: Vec<(u16, u16, Vec<u8>)>) -> Vec<u8> {
        const LANG_EN_US: u32 = 0x0409;
        let (machine, reloc_type): (u16, u16) = match arch {
            "x86_64" => (0x8664, 0x0003), // IMAGE_REL_AMD64_ADDR32NB
            "x86" => (0x014C, 0x0007),    // IMAGE_REL_I386_DIR32NB
            "aarch64" => (0xAA64, 0x0002), // IMAGE_REL_ARM64_ADDR32NB
            other => panic!("unsupported Windows architecture: {other}"),
        };
        resources.sort_by_key(|r| (r.0, r.1));
        let mut types: Vec<u16> = resources.iter().map(|r| r.0).collect();
        types.dedup();

        // Layout of .rsrc$01: root dir, one dir per type, one dir per name, one per language,
        // then the data entries. Directory = 16-byte header + 8 bytes per entry.
        let dir = |entries: usize| 16 + 8 * entries;
        let mut offset = dir(types.len());
        let mut type_dir_at = Vec::new();
        for t in &types {
            type_dir_at.push(offset);
            offset += dir(resources.iter().filter(|r| r.0 == *t).count());
        }
        let mut name_dir_at = Vec::new();
        for _ in &resources {
            name_dir_at.push(offset);
            offset += dir(1);
        }
        let data_entries_at = offset;
        let dir_size = data_entries_at + 16 * resources.len();

        let mut s1 = Vec::with_capacity(dir_size);
        let header = |buf: &mut Vec<u8>, ids: usize| {
            buf.extend_from_slice(&[0; 12]);
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&(ids as u16).to_le_bytes());
        };
        let entry = |buf: &mut Vec<u8>, id: u32, target: usize, subdir: bool| {
            buf.extend_from_slice(&id.to_le_bytes());
            let t = target as u32 | if subdir { 0x8000_0000 } else { 0 };
            buf.extend_from_slice(&t.to_le_bytes());
        };
        header(&mut s1, types.len());
        for (t, at) in types.iter().zip(&type_dir_at) {
            entry(&mut s1, *t as u32, *at, true);
        }
        for t in &types {
            let members: Vec<usize> = (0..resources.len()).filter(|&i| resources[i].0 == *t).collect();
            header(&mut s1, members.len());
            for i in members {
                entry(&mut s1, resources[i].1 as u32, name_dir_at[i], true);
            }
        }
        for i in 0..resources.len() {
            header(&mut s1, 1);
            entry(&mut s1, LANG_EN_US, data_entries_at + 16 * i, false);
        }
        assert_eq!(s1.len(), data_entries_at);

        let mut s2 = Vec::new();
        let mut relocs = Vec::new();
        for (_, _, data) in &resources {
            relocs.push(s1.len() as u32);
            s1.extend_from_slice(&(s2.len() as u32).to_le_bytes()); // addend into .rsrc$02
            s1.extend_from_slice(&(data.len() as u32).to_le_bytes());
            s1.extend_from_slice(&[0; 8]);
            s2.extend_from_slice(data);
            while s2.len() % 8 != 0 {
                s2.push(0);
            }
        }

        // File header, two section headers, raw data, relocations, symbol table.
        let s1_at = 20 + 40 * 2;
        let s2_at = s1_at + s1.len();
        let reloc_at = s2_at + s2.len();
        let symtab_at = reloc_at + 10 * relocs.len();
        let mut out = Vec::new();
        let u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
        let u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());

        u16(&mut out, machine);
        u16(&mut out, 2);
        u32(&mut out, 0);
        u32(&mut out, symtab_at as u32);
        u32(&mut out, 4); // two section symbols, each with one aux record
        u16(&mut out, 0);
        u16(&mut out, 0);

        // IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ, 4- and 8-byte alignment.
        let section = |b: &mut Vec<u8>, name: &[u8; 8], size: usize, at: usize, rel_at: usize, nrel: usize, align: u32| {
            b.extend_from_slice(name);
            b.extend_from_slice(&[0; 8]);
            b.extend_from_slice(&(size as u32).to_le_bytes());
            b.extend_from_slice(&(at as u32).to_le_bytes());
            b.extend_from_slice(&(rel_at as u32).to_le_bytes());
            b.extend_from_slice(&[0; 4]);
            b.extend_from_slice(&(nrel as u16).to_le_bytes());
            b.extend_from_slice(&[0; 2]);
            b.extend_from_slice(&(0x4000_0040u32 | align).to_le_bytes());
        };
        section(&mut out, b".rsrc$01", s1.len(), s1_at, reloc_at, relocs.len(), 0x0030_0000);
        section(&mut out, b".rsrc$02", s2.len(), s2_at, 0, 0, 0x0040_0000);
        out.extend_from_slice(&s1);
        out.extend_from_slice(&s2);
        for r in &relocs {
            u32(&mut out, *r);
            u32(&mut out, 2); // symbol index of .rsrc$02
            u16(&mut out, reloc_type);
        }
        for (i, (name, size, nrel)) in [(b".rsrc$01", s1.len(), relocs.len()), (b".rsrc$02", s2.len(), 0)].iter().enumerate() {
            out.extend_from_slice(*name);
            u32(&mut out, 0);
            u16(&mut out, i as u16 + 1);
            u16(&mut out, 0);
            out.push(3); // IMAGE_SYM_CLASS_STATIC
            out.push(1);
            u32(&mut out, *size as u32);
            u16(&mut out, *nrel as u16);
            out.extend_from_slice(&[0; 12]);
        }
        u32(&mut out, 4); // empty string table
        out
    }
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
