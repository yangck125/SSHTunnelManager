fn main() {
    // Upstream copies and links WebView2Loader.dll here. The application provides the two
    // loader entry points it needs in Rust instead, so only advapi32 is linked.
    println!("cargo:rustc-link-lib=advapi32");
}
