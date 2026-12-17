# SSH Tunnel Manager

面向 Windows 的原生轻量 SSH 隧道管理工具，参考 Apple macOS Sequoia / iOS 18 设计语言重新打磨界面，采用纯 Go（`CGO_ENABLED=0`）+ Windows 原生 Win32 托盘 + 系统内置 WebView2 构建，提供安装版与便携版。

## 核心特性

- **单文件、小巧、免安装**：直接运行 `dist/SSHTunnelManager.exe`，无需 Electron（~150 MB）或第三方运行时。Windows 10/11 默认内置 WebView2；若极老系统缺失 WebView2，会自动回退至系统默认浏览器并保持托盘驻留。
- **Apple 风格简洁界面**：支持**跟随系统 / 浅色 / 深色**三态切换，实时同步 Windows 11 标题栏颜色；清晰的状态灯、路由一键复制、Apple 风格触感开关、可视化端口流向预览与实时日志诊断窗口。
- **完整的隧道管理功能**：
  - **简单配置 / 手动命令**双向无损切换，支持 `-L` 本地转发、`-R` 远程转发、`-D` SOCKS5 动态代理与多转发、`-i` 密钥路径（原生兼容 Windows 反斜杠路径）、`-J` 跳板机等。
  - **高可靠连接管理**：无黑框静默拉起 `ssh.exe`（`CREATE_NO_WINDOW`），基于 `LogLevel=DEBUG1` 精准判断就绪状态，自动识别端口占用/密钥认证失败/主机指纹未确认并给出清晰中文提示。
  - **自动重连与进程守护**：指数退避自动重连；监听 Windows 网络接口变化与系统休眠/唤醒（`WM_POWERBROADCAST`）；结合 Windows **Job Object** 与 `owned-processes.json` 双重防残留，绝不遗留孤儿 `ssh.exe` 进程。
  - **系统托盘驻留**：关闭窗口自动隐藏到托盘，托盘右键可直接开关任意隧道、全部连接/断开，点击任务栏或双击程序自动唤起单实例窗口。
  - **配置兼容与迁移**：支持直接导入 `tunnels.json`，同时兼容旧版 v1 格式自动迁移，可选 Windows 开机自启。

## 使用方法（Windows）

退出程序会断开所有隧道并释放端口。下次启动时，程序按退出前的开关状态恢复连接。手动关闭的隧道保持关闭。

1. 双击 `release/` 中的 Windows x64 `.msi` 安装包，完成后在开始菜单搜索「SSH Tunnel Manager」。安装包把程序放在当前用户的 `%LOCALAPPDATA%\Programs\SSH Tunnel Manager`。原 ZIP 仍可用于便携运行。
2. 确保系统已启用 Windows 自带的 OpenSSH 客户端（Windows 10/11 默认位于 `C:\Windows\System32\OpenSSH\ssh.exe`），或在「设置」中自定义 `ssh.exe` 路径（如 Git Bash 自带的 `ssh.exe`）。
3. 配置文件保存在 `%APPDATA%\SSHTunnelManager\tunnels.json`。

## 隔离构建与清理

所有 Go 依赖模块与编译缓存完全隔离在项目目录内的 `.isolated-env/` 中，**未向系统全局目录或 `~/go` 写入任何文件**：

```bash
# 重新编译 Windows 单文件 .exe（全部依赖严格隔离在 .isolated-env/）
./build.sh

# 一键彻底清理所有临时构建依赖与缓存（保留源码与 dist/SSHTunnelManager.exe）
./cleanup-env.sh
```
