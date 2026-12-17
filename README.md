# SSH Tunnel Manager

SSH Tunnel Manager 是一款轻量的 SSH 隧道管理工具。你可以在一个窗口中管理本地转发、远程转发和 SOCKS5 代理，查看连接状态和实时日志。

[下载最新版本](https://github.com/yangck125/SSHTunnelManager/releases/latest)

## 核心特性

- **配置隧道**　填写表单或输入 SSH 命令，支持多端口转发、指定密钥（`-i`）和跳板机（`-J`）。
- **管理连接**　拖动卡片调整顺序，一键复制转发地址，也可以从系统托盘连接或断开隧道。
- **自动重连**　网络恢复或设备唤醒后自动尝试重连。退出程序时断开全部隧道，下次启动时恢复退出前开启的连接。
- **排查问题**　查看实时日志，定位端口占用、密钥认证失败或主机指纹待确认等问题。
- **备份与迁移**　在设置中导入或导出 `tunnels.json`，导入时自动迁移旧版配置。

## 快速开始

1. 从 [Releases](https://github.com/yangck125/SSHTunnelManager/releases/latest) 下载 Windows x64 安装包（MSI），安装后在开始菜单打开 **SSH Tunnel Manager**。使用便携版时，解压 ZIP 并运行 `SSHTunnelManager.exe`。
2. 确认已启用 OpenSSH 客户端，或在设置中指定 `ssh.exe` 路径。
3. 点击「添加隧道」，选择转发类型，填写服务器和端口信息，保存后打开连接开关。

配置文件保存在 `%APPDATA%\SSHTunnelManager\tunnels.json`。

## 隔离构建与清理

所有 Go 依赖模块与编译缓存完全隔离在项目目录内的 `.isolated-env/` 中，**未向系统全局目录或 `~/go` 写入任何文件**：

```bash
# 重新编译 Windows 单文件 .exe（全部依赖严格隔离在 .isolated-env/）
./build.sh

# 一键彻底清理所有临时构建依赖与缓存（保留源码与 dist/SSHTunnelManager.exe）
./cleanup-env.sh
```
