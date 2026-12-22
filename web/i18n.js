// English texts, keyed by the Chinese originals used in index.html and app.js.
const EN = {
  // Toolbar and list
  "添加隧道": "Add Tunnel",
  "添加隧道 ({0})": "Add tunnel ({0})",
  "全部连接 / 全部断开": "Connect all / disconnect all",
  "全部连接或断开": "Connect or disconnect all",
  "全部断开": "Disconnect all",
  "全部连接": "Connect all",
  "筛选名称、主机或端口…": "Filter by name, host or port…",
  "还没有 SSH 隧道": "No SSH tunnels yet",
  "导入现有配置": "Import configuration",
  "隧道列表": "Tunnels",
  "没有匹配「{0}」的隧道。": "No tunnels match “{0}”.",
  "命令需要检查": "Check the command",
  "需检查": "Check",
  "已连接": "Connected",
  "刚刚连接": "just now",
  "{0} 分钟": "{0} min",
  "{0} 小时": "{0} h",
  "{0} 小时 {1} 分": "{0} h {1} min",
  "{0} 天": "{0} d",
  "连接中…": "Connecting…",
  "断开中…": "Disconnecting…",
  "打开连接": "Connect",
  "断开连接": "Disconnect",
  "点击复制地址 {0}": "Click to copy {0}",
  "点击复制服务器端地址 {0}": "Click to copy the server address {0}",
  "更多操作": "More actions",
  "编辑隧道": "Edit tunnel",
  "查看日志": "View log",
  "重新连接": "Reconnect",
  "复制 SSH 命令": "Copy SSH command",
  "在终端测试登录": "Test login in terminal",
  "终端测试登录": "Test login",
  "删除隧道": "Delete tunnel",

  // Editor
  "新建隧道": "New Tunnel",
  "编辑模式": "Editing mode",
  "简单配置": "Simple",
  "手动命令": "Command",
  "关闭": "Close",
  "隧道类型": "Tunnel type",
  "本地转发": "Local",
  "本机访问远端服务": "Reach a remote service from here",
  "远程转发": "Remote",
  "远端访问本机服务": "Expose a local service remotely",
  "SOCKS5 代理": "SOCKS5",
  "本地动态代理端口": "Dynamic proxy on a local port",
  "SSH 目标": "SSH destination",
  "user@server 或 SSH 别名": "user@server or SSH alias",
  "SSH 端口": "SSH port",
  "可选（默认 / SSH 配置）": "Optional (default or SSH config)",
  "本地端口": "Local port",
  "服务器监听端口": "Port on the server",
  "本地代理端口": "Local proxy port",
  "服务器侧服务地址": "Service host",
  "服务器侧端口": "Service port",
  "服务端口": "Service port",
  "本机服务地址": "Local service host",
  "本机服务端口": "Local service port",
  "例如 {0}": "e.g. {0}",
  "例如 8080": "e.g. 8080",
  "例如 3000": "e.g. 3000",
  "连接名称": "Name",
  "可选，留空使用 SSH 目标": "Optional, defaults to the SSH destination",
  "已保留原命令的其他连接选项，可在「手动命令」中查看。": "Other options from the original command are kept. See them in the Command tab.",
  "查看生成的命令": "Show generated command",
  "复制": "Copy",
  "SSH 命令": "SSH command",
  "等待输入": "Waiting for input",
  "有效 · {0}": "Valid · {0}",
  "需要检查": "Needs attention",
  "例如 ssh -N -L 8080:localhost:80 user@server\n或 ssh -N -D 1080 my-server": "e.g. ssh -N -L 8080:localhost:80 user@server\nor ssh -N -D 1080 my-server",
  "多个转发、指定密钥（-i）或跳板机（-J）都可以直接写在这里。": "Multiple forwards, key files (-i) and jump hosts (-J) can all be written here. ",
  "首次连接帮助": "Help with first connection",
  "复制登录命令或直接打开终端，先确认能够登录服务器。": "Copy the login command or open a terminal, and make sure you can log in to the server.",
  "首次连接时确认服务器指纹；登录成功后输入": "Confirm the server's fingerprint the first time you connect. Once logged in, type",
  "退出。": "to leave.",
  "用 SSH 密钥或 ssh-agent 配好免密码登录，再打开隧道开关。": "Set up passwordless login with an SSH key or ssh-agent, then turn the tunnel on.",
  "沿用": "Aliases, keys and jump hosts from",
  "中的别名、密钥和跳板机设置。登录检查不占用转发端口，可与已有隧道同时使用。": "are used. The login test does not occupy any forwarded port, so it can run alongside existing tunnels.",
  "复制登录命令": "Copy login command",
  "保存后立即连接": "Connect after saving",
  "取消": "Cancel",
  "保存": "Save",
  "本机 :{0}": "This computer :{0}",
  "本机 {0}": "This computer {0}",
  "服务器 :{0}": "Server :{0}",
  "连接后，在本机访问 {0} 即可直达服务器侧的 {1}。": "Once connected, {0} on this computer leads to {1} on the server side.",
  "连接后，在 SSH 服务器访问 {0} 即可访问本机的 {1}。": "Once connected, {0} on the SSH server leads to {1} on this computer.",
  "连接后，在需要代理的应用中设置 SOCKS5 代理为 {0}。": "Once connected, set {0} as the SOCKS5 proxy in the apps that need it.",
  "当前命令尚未填写完整，请先在手动命令中修正。": "The command is incomplete. Fix it in the Command tab first.",
  "请检查填写内容。": "Check the values you entered.",

  // Log
  "连接日志": "Connection Log",
  "{0} · 连接日志": "{0} · Log",
  "暂无日志": "No log entries",
  "暂无日志。打开连接开关后，SSH 诊断信息会实时显示在这里。": "No log entries yet. SSH diagnostics appear here once the tunnel is turned on.",
  "清空": "Clear",
  "复制日志": "Copy log",

  // Settings
  "设置": "Settings",
  "设置 ({0})": "Settings ({0})",
  "外观": "Appearance",
  "主题模式": "Theme",
  "跟随系统": "System",
  "浅色": "Light",
  "深色": "Dark",
  "语言": "Language",
  "通用": "General",
  "保持已开启的隧道在后台稳定运行": "Active tunnels stay connected in the background",
  "开机自动启动": "Launch at login",
  "OpenSSH 客户端": "OpenSSH client",
  "当前状态": "Status",
  "检测中…": "Checking…",
  "未检测到 {0}": "{0} not found",
  "自定义路径": "Custom path",
  "留空自动查找 {0}": "Find {0} automatically",
  "配置迁移与备份": "Backup and transfer",
  "导入 / 导出隧道配置": "Import / export tunnels",
  "导入 tunnels.json 时自动迁移旧版配置": "Older tunnels.json files are converted on import",
  "导入": "Import",
  "导出": "Export",
  "配置目录": "Configuration folder",
  "退出应用并停止所有隧道": "Quit and stop all tunnels",

  // Delete confirmation
  "删除这条隧道？": "Delete this tunnel?",
  "删除「{0}」？": "Delete “{0}”?",
  "连接会停止，并释放它的端口。": "The connection will stop and its port will be released.",
  "删除": "Delete",

  // Messages
  "请求失败 ({0})": "Request failed ({0})",
  "已复制": "Copied",
  "已复制 {0}": "Copied {0}",
  "已复制 SSH 命令": "SSH command copied",
  "已复制登录检查命令": "Login command copied",
  "已复制日志": "Log copied",
  "正在重新连接…": "Reconnecting…",
  "已启动终端登录检查": "Login test opened in a terminal",
  "请先填写 SSH 目标": "Enter an SSH destination first",
  "请先填写有效的 SSH 配置": "Enter a valid SSH configuration first",
  "已保存修改": "Changes saved",
  "已添加隧道": "Tunnel added",
  "已更新 SSH 路径": "SSH path updated",
  "已导入 {0} 条隧道配置": "Tunnels imported: {0}",
  "已导出 tunnels.json": "Exported tunnels.json",
  "已删除隧道": "Tunnel deleted",
  "已全部断开": "All tunnels disconnected",
  "正在连接全部隧道…": "Connecting all tunnels…",
  "连接本地服务失败：{0}": "Could not reach the local service: {0}",

  // Wording per operating system
  "未检测到系统 OpenSSH 客户端（ssh.exe），请在设置中指定路径或安装 Windows OpenSSH。": "The OpenSSH client (ssh.exe) was not found. Set its path in Settings or install Windows OpenSSH.",
  "关闭窗口时最小化到托盘": "Minimize to the tray when the window is closed",
  "登录 Windows 时静默启动并驻留托盘": "Start silently in the tray when you sign in to Windows",
  "Windows 密钥路径支持反斜杠或引号。": "Windows key paths can use backslashes or quotes.",
  "未检测到 OpenSSH 客户端（ssh），请在设置中指定路径。": "The OpenSSH client (ssh) was not found. Set its path in Settings.",
  "关闭窗口时保留在菜单栏": "Keep in the menu bar when the window is closed",
  "登录 Mac 时静默启动并驻留菜单栏": "Start silently in the menu bar when you log in to your Mac",
  "密钥路径包含空格时请加引号。": "Put quotes around key paths that contain spaces.",
  "已导出到「下载」文件夹": "Exported to the Downloads folder",
  "未检测到 OpenSSH 客户端（ssh），请安装或在设置中指定路径。": "The OpenSSH client (ssh) was not found. Install it or set its path in Settings.",
  "关闭窗口时保持后台运行": "Keep running when the window is closed",
  "登录系统时在后台静默启动": "Start silently in the background when you log in",
};

let english = false;

/** Translates `text` and fills in its {0}, {1}… placeholders. */
export function t(text, ...args) {
  const template = english ? EN[text] ?? text : text;
  return template.replace(/\{(\d)\}/g, (_, i) => args[i]);
}

// Static texts of the page, collected before any of them is replaced.
const pageTexts = [];
const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
while (walker.nextNode()) {
  const node = walker.currentNode;
  if (node.nodeType === Node.TEXT_NODE) {
    const [, before, text, after] = node.data.match(/^(\s*)([^]*?)(\s*)$/);
    if (text in EN) pageTexts.push(() => { node.data = before + t(text) + after; });
  } else {
    for (const name of ["title", "placeholder", "aria-label"]) {
      const text = node.getAttribute(name);
      if (text in EN) pageTexts.push(() => node.setAttribute(name, t(text)));
    }
  }
}

/** Switches the page to "zh" or "en". */
export function setLanguage(language) {
  english = language === "en";
  document.documentElement.lang = english ? "en" : "zh-CN";
  pageTexts.forEach((update) => update());
}
