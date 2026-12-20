# webview2-com-sys (patched)

Vendored copy of [webview2-com-sys 0.39.1](https://crates.io/crates/webview2-com-sys)
(MIT license, Copyright Microsoft Corporation and contributors).

Changes from upstream:

- `src/lib.rs`: the WebView2 loader functions are declared without any `#[link]` attribute
  (upstream links `WebView2Loader.dll` on GNU and `WebView2LoaderStatic.lib` on MSVC).
- `build.rs`: no longer copies or links the prebuilt WebView2 loader binaries.

`src/webview2_loader.rs` in the application implements `CreateCoreWebView2EnvironmentWithOptions`
and `GetAvailableCoreWebView2BrowserVersionString` by loading the installed Evergreen runtime,
the same approach v1.0 used through go-webview2's pure-Go loader. The result is a single
`SSHTunnelManager.exe` with no extra DLL next to it.
