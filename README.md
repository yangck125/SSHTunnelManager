<h1 align="center">SSH Tunnel Manager</h1>

<p align="center">在一个窗口里管理 SSH 本地转发、远程转发和 SOCKS5 代理。</p>

<p align="center">
  <img src="assets/preview.png" width="800" alt="SSH Tunnel Manager 主界面，PostgreSQL 和 Dev Proxy 已连接，Webhook Preview 已关闭">
</p>

## 安装

从 [GitHub Releases](https://github.com/yangck125/SSHTunnelManager/releases/latest) 选择适合你的 Windows x64 软件包。

| 软件包 | 使用方式 |
| --- | --- |
| 安装版（MSI） | 双击安装，然后从开始菜单打开 **SSH Tunnel Manager**。 |
| 便携版（ZIP） | 解压后直接运行 `SSHTunnelManager.exe`。 |

应用使用 OpenSSH 客户端。你可以启用系统自带的 OpenSSH，也可以在「设置」中指定 `ssh.exe` 的路径。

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

- **整理隧道**　拖动卡片调整顺序，点击转发地址即可复制。按 `Ctrl+F` 搜索名称、主机或端口。
- **后台运行**　关闭窗口后，隧道继续运行。右键点击托盘图标，可以单独开关隧道或批量连接、断开。
- **恢复连接**　网络恢复或设备唤醒后，应用会尝试重连。退出程序时断开所有隧道，下次启动时恢复退出前开启的连接。
- **排查问题**　在卡片的「更多操作」中选择「查看日志」，检查端口占用、密钥认证或主机指纹问题。
- **迁移配置**　在「设置」中导入或导出 `tunnels.json`。默认配置文件位于 `%APPDATA%\SSHTunnelManager\tunnels.json`。

<details>
<summary>从源码构建</summary>

项目使用 Rust 编写（隧道管理、本地 API 与原生窗口），界面为 `web/` 下的网页，编译时嵌入程序。构建所需的 Rust 工具链、Windows 交叉链接器（llvm-mingw）和全部缓存都放在 `.isolated-env/`，不会改动系统环境。

- **Windows x64**：在 Linux 或 macOS 上运行 `bash build.sh`。脚本会准备隔离的工具链、运行测试，并输出 `dist/SSHTunnelManager.exe`（仅依赖 Windows 10+ 自带的系统 DLL，界面使用 WebView2）。
- **macOS**：在 Mac 上运行 `bash build-macos.sh`，生成同时包含 arm64 与 Intel 架构的 `dist/SSHTunnelManager.app`（WKWebView 窗口 + 菜单栏图标）。
- **开发调试**：`. ./env.sh` 后即可使用隔离环境中的 `cargo test`、`cargo run -- --preview-demo`。在 Linux 上程序以无窗口模式运行，并打印界面地址供浏览器打开。

可用 `bash cleanup-env.sh` 清理隔离环境和构建产物。

</details>
