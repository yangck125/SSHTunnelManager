<h1 align="center">SSH Tunnel Manager</h1>

<p align="center">A lightweight graphical SSH tunnel manager</p>

<p align="center">
  <img src="assets/preview.png" width="800" alt="Main window with the PostgreSQL and Dev Proxy tunnels connected and Webhook Preview turned off">
</p>

## Features

- Local (`-L`), remote (`-R`) and dynamic SOCKS5 (`-D`) forwarding.
- Create a tunnel from a form or by pasting an `ssh` command. Common options such as `-J` and `-i` are supported.
- Reconnects automatically when a connection drops.
- Keeps tunnels running after the window is closed, with a tray (Windows) or menu bar (macOS) icon to control them.
- Separate logs for each tunnel, to help track down port conflicts, authentication failures and host key problems.
- Uses the system OpenSSH client, so aliases, keys and jump hosts in `~/.ssh/config` work as usual.

The interface is available in English and Simplified Chinese. It follows the system language by default and can be changed in **Settings**.

## Installation

Download the latest version from [GitHub Releases](https://github.com/yangck125/SSHTunnelManager/releases/latest).

### Windows

Requires 64-bit Windows 10 or later.

| Package | Usage |
| --- | --- |
| Installer (`.msi`) | Run it, then open **SSH Tunnel Manager** from the Start menu. |
| Portable (`.zip`) | Extract it and run `SSHTunnelManager.exe`. |

The window uses Microsoft Edge WebView2, which is included with Windows 11 and most Windows 10 installations. Without it, the interface opens in your default browser.

### macOS

Requires macOS 11 or later, on Apple silicon or Intel.

1. Extract `SSHTunnelManager-<version>-macOS.zip` and move `SSHTunnelManager.app` to **Applications**.
2. Open the app. It is not notarized, so macOS may block the first launch. If it does, go to **System Settings → Privacy & Security** and click **Open Anyway**. On macOS 14 or earlier, you can also right-click the app and choose **Open**.

The app lives in the menu bar and does not appear in the Dock.

## Getting started

Tunnels run in the background and cannot prompt for a password. Before adding one, set up key-based login (a key file or `ssh-agent`) and run `ssh <host>` once in a terminal to accept the host key.

For example, to reach the database `db.internal:5432` through the SSH host `dev`, click **Add Tunnel**, open the **Command** tab and paste:

```sh
ssh -N -L 15432:db.internal:5432 dev
```

Select **Connect after saving** and click **Save**, then point your database client at `localhost:15432`.

## Usage

- **Tray and menu bar:** Left-click the icon to open the window. Right-click it to switch individual tunnels, or all of them, on or off.
- **Tunnel status:** In the tray menu, green means connected, orange means connecting or waiting, red means an error, and a gray ring means stopped.
- **Organize:** Drag cards to reorder them and click a forwarding address to copy it. Press `Ctrl+F` (`⌘F` on macOS) to filter by name, host or port.
- **Quit and restart:** Quitting the app closes all tunnels. Those that were on are restored the next time it starts.
- **Move to another computer:** Import or export `tunnels.json` in **Settings**.

Configuration is stored in:

| System | Directory |
| --- | --- |
| Windows | `%APPDATA%\SSHTunnelManager\` |
| macOS | `~/Library/Application Support/SSHTunnelManager/` |

## Building from source

The app is written in Rust. Its interface is a static web page in `web/`, embedded at compile time.

The build scripts download the Rust toolchain and everything else they need into `.isolated-env/` inside the repository. To clean up, delete `.isolated-env/`, `target/` and `dist/`.

**Windows:** Install [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the **Desktop development with C++** workload, then run:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1   # dist\SSHTunnelManager.exe
```

**macOS:** Install the Xcode Command Line Tools (`xcode-select --install`), then run:

```sh
bash scripts/build-macos.sh   # dist/SSHTunnelManager.app (universal)
```

**Windows build from Linux or macOS:**

```sh
bash scripts/build-windows.sh   # dist/SSHTunnelManager.exe
```

### Development

On Linux or macOS, use the isolated toolchain directly:

```sh
. scripts/env.sh
stm_ensure_rust                # installs Rust on first use
cargo test
cargo run -- --preview-demo    # demo data, does not touch your configuration
```

There is no native window on Linux. The app prints a local URL to open in a browser instead.

```
src/            Rust source
  sshcmd/         parses and validates ssh commands
  manager.rs      tunnel lifecycle and reconnection
  process/        starts and cleans up ssh processes
  server.rs       local HTTP API used by the interface
  gui/            window, tray and menu bar
web/            interface (HTML, CSS, JavaScript, fonts)
assets/         icons and screenshot
vendor/         patched WebView2 bindings for Windows
scripts/        build and packaging scripts
```

## Contributors

<a href="https://github.com/OYMiss"><img src="https://github.com/OYMiss.png?size=128" width="64" height="64" alt="OYMiss" title="OYMiss"></a>

## License

[MIT](LICENSE). The bundled [Inter](https://github.com/rsms/inter) and [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) fonts are under the [SIL Open Font License](web/fonts/OFL.txt).
