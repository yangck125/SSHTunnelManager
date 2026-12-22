<h1 align="center">SSH Tunnel Manager</h1>

<p align="center">在一个窗口里管理 SSH 本地转发、远程转发和 SOCKS5 代理。</p>

<p align="center">
  <img src="assets/preview.png" width="800" alt="SSH Tunnel Manager 主界面，PostgreSQL 和 Dev Proxy 已连接，Webhook Preview 已关闭">
</p>

## 功能

- 用表单或直接粘贴 `ssh` 命令创建隧道，支持 `-L`、`-R`、`-D`，以及 `-J`、`-i` 等常用参数。
- 连接断开后自动重连；Windows 上网络恢复或设备唤醒后会立即重连。
- 关闭窗口后隧道继续在后台运行，可在托盘（Windows）或菜单栏（macOS）中单独开关。
- 每条隧道有独立日志，帮助排查端口占用、认证失败和主机指纹问题。
- 单个可执行文件，无需额外运行库。

## 安装

### Windows

从 [GitHub Releases](https://github.com/yangck125/SSHTunnelManager/releases/latest) 下载 Windows x64 软件包。需要 Windows 10 或更高版本，界面使用系统自带的 WebView2。

| 软件包 | 使用方式 |
| --- | --- |
| 安装版（MSI） | 双击安装，然后从开始菜单打开 **SSH Tunnel Manager**。 |
| 便携版（ZIP） | 解压后直接运行 `SSHTunnelManager.exe`。 |

### macOS

从 [GitHub Releases](https://github.com/yangck125/SSHTunnelManager/releases/latest) 下载 `SSHTunnelManager-<版本>-macOS.zip`。解压后将 `SSHTunnelManager.app` 拖入「应用程序」文件夹。应用未经公证，首次打开若被系统拦截，请到「系统设置 → 隐私与安全性」点击「仍要打开」（macOS 14 及更早版本也可以右键点击应用并选择「打开」）。该软件包支持 macOS 11 及以上的 Apple 芯片和 Intel 机型。

应用默认驻留在顶部菜单栏，点击菜单栏图标打开主窗口，关闭窗口后隧道继续运行。程序坞不会显示应用图标。

应用调用系统的 OpenSSH 客户端。Windows 10/11 和 macOS 自带 OpenSSH；也可以在「设置」中指定 `ssh` 的路径。

## 通过 SSH 访问内网数据库

截图中的 **PostgreSQL** 通过 SSH 主机 `dev` 访问内网数据库 `db.internal:5432`。你可以用已有的 SSH 别名和数据库地址试一遍。

1. 在终端运行 `ssh dev`，确认能登录后输入 `exit` 退出。
2. 点击「添加隧道」，选择「本地转发」。将 SSH 目标设为 `dev`，本地端口设为 `15432`。
3. 将「服务器侧服务地址」设为 `db.internal`，「服务器侧端口」设为 `5432`。勾选「保存后立即连接」并保存。
4. 卡片显示「已连接」后，在数据库客户端连接 `localhost:15432`。

也可以选择「手动命令」，粘贴下面的命令来完成同样的配置。

```sh
ssh -N -L 15432:db.internal:5432 dev
```

## 日常使用

- **整理隧道**　拖动卡片调整顺序，点击转发地址即可复制。按 `Ctrl+F`（macOS 为 `⌘F`）搜索名称、主机或端口。
- **后台运行**　关闭窗口后隧道继续运行。左键点击托盘或菜单栏图标打开主窗口，右键点击可以单独开关隧道或批量连接、断开。菜单中每条隧道前的圆点表示状态：绿色为已连接，橙色为连接中或等待，红色为出错，灰色空心为已停止。
- **恢复连接**　退出程序时断开所有隧道，下次启动时恢复退出前开启的连接。
- **排查问题**　在卡片的「更多操作」中选择「查看日志」。
- **迁移配置**　在「设置」中导入或导出 `tunnels.json`。

配置文件位置：

| 系统 | 目录 |
| --- | --- |
| Windows | `%APPDATA%\SSHTunnelManager\` |
| macOS | `~/Library/Application Support/SSHTunnelManager/` |

## 从源码构建

项目使用 Rust 编写，界面是 `web/` 下的静态网页，编译时嵌入程序。Windows 版用 WebView2，macOS 版用 WKWebView。

构建脚本会把 Rust 工具链、缓存（以及交叉编译用的 llvm-mingw）放进仓库下的 `.isolated-env/`，不会改动系统环境。删除 `.isolated-env/` 和 `target/` 即可完全清理。生成的 exe 只依赖 Windows 10 自带的系统 DLL。

**在 Windows 上构建**：需要安装 [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)，并勾选「使用 C++ 的桌面开发」。

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1   # 输出 dist\SSHTunnelManager.exe
```

**在 Linux 或 macOS 上交叉编译 Windows 版，或构建 macOS 版**：

```sh
bash scripts/build-windows.sh   # 输出 dist/SSHTunnelManager.exe
bash scripts/build-macos.sh     # 仅限 Mac，输出 dist/SSHTunnelManager.app（arm64 + x86_64）
```

开发时可以直接使用隔离环境里的 `cargo`：

```sh
. scripts/env.sh
cargo test
cargo run -- --preview-demo    # 使用演示数据，不读写真实配置
```

在 Linux 上程序没有原生窗口，会打印界面地址，用浏览器打开即可调试。

### 目录结构

```
src/            Rust 源码
  sshcmd/         解析和校验 ssh 命令
  manager.rs      隧道生命周期、自动重连
  process/        启动和清理 ssh 子进程
  server.rs       供界面调用的本地 HTTP API
  gui/            窗口、托盘和菜单栏
web/            界面（HTML、CSS、JavaScript）
assets/         图标和截图
vendor/         Windows WebView2 相关依赖
scripts/        构建和打包脚本
```

## Contributors

<a href="https://github.com/OYMiss"><img src="https://github.com/OYMiss.png?size=128" width="64" height="64" alt="OYMiss" title="OYMiss"></a>
