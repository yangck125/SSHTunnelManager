// SSH Tunnel Manager — Clean reactive Apple-style frontend (zero external JS dependencies)

import { setLanguage, t } from "./i18n.js";

const params = new URLSearchParams(window.location.search);
const TOKEN = params.get("token") || "";

let appState = null;

// Wording that differs between operating systems, keyed by the server's `platform`.
const PLATFORM_TEXT = {
  windows: {
    sshName: "ssh.exe",
    sshMissing: "未检测到系统 OpenSSH 客户端（ssh.exe），请在设置中指定路径或安装 Windows OpenSSH。",
    closeToTray: "关闭窗口时最小化到托盘",
    launchAtLogin: "登录 Windows 时静默启动并驻留托盘",
    keyPathHelp: "Windows 密钥路径支持反斜杠或引号。",
    shortcut: (key) => `Ctrl+${key}`,
  },
  macos: {
    sshName: "ssh",
    sshMissing: "未检测到 OpenSSH 客户端（ssh），请在设置中指定路径。",
    closeToTray: "关闭窗口时保留在菜单栏",
    launchAtLogin: "登录 Mac 时静默启动并驻留菜单栏",
    keyPathHelp: "密钥路径包含空格时请加引号。",
    shortcut: (key) => `⌘${key}`,
    exported: "已导出到「下载」文件夹",
  },
  linux: {
    sshName: "ssh",
    sshMissing: "未检测到 OpenSSH 客户端（ssh），请安装或在设置中指定路径。",
    closeToTray: "关闭窗口时保持后台运行",
    launchAtLogin: "登录系统时在后台静默启动",
    keyPathHelp: "密钥路径包含空格时请加引号。",
    shortcut: (key) => `Ctrl+${key}`,
  },
};

function platformText() {
  return PLATFORM_TEXT[appState?.platform] || PLATFORM_TEXT.linux;
}

function applyPlatformText() {
  const text = platformText();
  document.querySelectorAll("[data-platform-text]").forEach((el) => {
    el.textContent = t(text[el.dataset.platformText]);
  });
  $("sSSHPath").placeholder = t("留空自动查找 {0}", text.sshName);
  $("btnAddTunnel").title = t("添加隧道 ({0})", text.shortcut("N"));
  $("btnSettings").title = t("设置 ({0})", text.shortcut(","));
}

let shownLanguage = null;

/** Applies the language chosen by the server, which knows the system language. */
function applyLanguage() {
  if (appState.language === shownLanguage) return;
  shownLanguage = appState.language;
  setLanguage(shownLanguage);
  applyPlatformText();
  // Cards keep their translated labels, so build them again.
  $("tunnelList").innerHTML = "";
}

let searchQuery = "";
let activeMenuTunnelId = null;
let pendingDeleteId = null;
let activeLogsTunnelId = null;
let logsPollTimer = null;

// Editor state
let editorState = {
  open: false,
  editingId: null,
  mode: "simple", // "simple" | "manual"
  kind: "local",  // "local" | "remote" | "dynamic"
  preservedArguments: [],
  bindAddress: "",
  lastValidCommand: "",
  loginCheckCommand: "",
};

const $ = (id) => document.getElementById(id);

// ============================================================================
// API Helper
// ============================================================================
async function api(path, options = {}) {
  const headers = Object.assign(
    { "X-Session-Token": TOKEN },
    options.headers || {}
  );
  if (options.body && typeof options.body === "object" && !(options.body instanceof Blob)) {
    headers["Content-Type"] = "application/json";
    options.body = JSON.stringify(options.body);
  }
  const resp = await fetch(path, { ...options, headers });
  const text = await resp.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = { error: text };
  }
  if (!resp.ok) {
    throw new Error((data && data.error) || t("请求失败 ({0})", resp.status));
  }
  return data;
}

// ============================================================================
// Theme Management
// ============================================================================
const darkMql = window.matchMedia("(prefers-color-scheme: dark)");

// Browsers only fade variables that are registered as colors. Old ones cannot register them and
// change the theme at once.
const colorNames = new Set();
for (const { style } of document.styleSheets[0].cssRules) {
  for (const name of style || []) {
    if (name.startsWith("--") && CSS.supports("color", style.getPropertyValue(name))) colorNames.add(name);
  }
}
colorNames.forEach((name) => {
  CSS.registerProperty?.({ name, syntax: "<color>", inherits: true, initialValue: "transparent" });
});
// `.theme-fade` in styles.css adds the duration.
document.documentElement.style.transitionProperty = [...colorNames].join();

function applyTheme(pref) {
  const root = document.documentElement;
  const shown = root.dataset.theme;
  const effective = pref === "system" ? (darkMql.matches ? "dark" : "light") : pref;
  if (effective !== shown) {
    // The first theme is set before the page is shown, so there is nothing to fade from.
    root.classList.toggle("theme-fade", Boolean(shown));
    root.dataset.theme = effective;
    Promise.allSettled(root.getAnimations().map((fade) => fade.finished)).then(() => {
      // Changing back halfway starts new fades, which end later.
      if (!root.getAnimations().length) root.classList.remove("theme-fade");
    });
  }
  document.querySelectorAll(".seg-btn[data-theme]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.theme === pref);
  });
}

darkMql.addEventListener("change", () => {
  if (appState?.settings?.theme === "system") {
    applyTheme("system");
  }
});

// ============================================================================
// Toast Notification
// ============================================================================
let toastTimer = null;
function showToast(message) {
  const el = $("toast");
  el.textContent = message;
  el.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 2200);
}

async function copyText(text, label = t(t("已复制"))) {
  try {
    await navigator.clipboard.writeText(text);
    showToast(label);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
    showToast(label);
  }
}

// ============================================================================
// Formatting Helpers
// ============================================================================
function formatUptime(connectedAtMs) {
  if (!connectedAtMs) return "";
  const sec = Math.max(0, Math.floor((Date.now() - connectedAtMs) / 1000));
  if (sec < 60) return t("刚刚连接");
  const min = Math.floor(sec / 60);
  if (min < 60) return t("{0} 分钟", min);
  const hr = Math.floor(min / 60);
  const remMin = min % 60;
  if (hr < 24) return remMin > 0 ? t("{0} 小时 {1} 分", hr, remMin) : t("{0} 小时", hr);
  return t("{0} 天", Math.floor(hr / 24));
}

function escapeHTML(str) {
  return String(str ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function badgeClassFor(summary) {
  if (!summary || !summary.valid) return "badge-multi";
  if (summary.forwardCount > 1) return "badge-multi";
  if (summary.primaryKind === "remote") return "badge-remote";
  if (summary.primaryKind === "dynamic") return "badge-dynamic";
  return "badge-local";
}

// ============================================================================
// Render Main App
// ============================================================================
function render() {
  if (!appState) return;
  const { tunnels, settings, ssh, activeCount, errorMessage } = appState;

  applyLanguage();
  applyTheme(settings?.theme || "system");

  // Batch connect/disconnect button
  const batchBtn = $("btnBatchToggle");
  if (tunnels.length >= 2) {
    batchBtn.classList.remove("hidden");
    const anyEnabled = activeCount > 0;
    batchBtn.title = anyEnabled ? t("全部断开") : t("全部连接");
    batchBtn.dataset.action = anyEnabled ? "disconnect" : "connect";
    batchBtn.innerHTML = anyEnabled
      ? `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><rect x="9" y="9" width="6" height="6" rx="1.2" fill="currentColor" stroke="none"/></svg>`
      : `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><polygon points="10.2 8.6 15.8 12 10.2 15.4" fill="currentColor" stroke="none"/></svg>`;
  } else {
    batchBtn.classList.add("hidden");
  }

  // Global banner
  const banner = $("globalBanner");
  if (errorMessage) {
    banner.className = "banner";
    banner.innerHTML = `<span>${escapeHTML(errorMessage)}</span>`;
  } else if (ssh && !ssh.available) {
    banner.className = "banner warn";
    banner.innerHTML = `<span>${t(platformText().sshMissing)}</span>`;
  } else {
    banner.classList.add("hidden");
  }

  // Search visibility
  const searchWrap = $("searchBarWrap");
  if (tunnels.length >= 5 || searchQuery || document.activeElement === $("searchInput")) {
    searchWrap.classList.remove("hidden");
  } else {
    searchWrap.classList.add("hidden");
  }

  // Empty state vs list
  const emptyEl = $("emptyState");
  const listEl = $("tunnelList");
  $("listToolbar").classList.toggle("hidden", tunnels.length === 0);
  if (tunnels.length === 0) {
    emptyEl.classList.remove("hidden");
    listEl.classList.add("hidden");
    listEl.innerHTML = "";
  } else {
    emptyEl.classList.add("hidden");
    listEl.classList.remove("hidden");
    renderTunnelList(tunnels);
  }

  // Update settings sheet if open
  if (!$("settingsBackdrop").classList.contains("hidden")) {
    syncSettingsUI();
  }
}

const pendingToggles = new Map();

function renderTunnelList(tunnels) {
  if (sortGesture?.active || savingOrder) return;
  const listEl = $("tunnelList");
  const q = searchQuery.trim().toLowerCase();
  const filtered = q
    ? tunnels.filter((tunnel) =>
        (tunnel.displayName || "").toLowerCase().includes(q) ||
        (tunnel.command || "").toLowerCase().includes(q) ||
        (tunnel.summary?.routeText || "").toLowerCase().includes(q)
      )
    : tunnels;

  if (filtered.length === 0) {
    listEl.innerHTML = `<div class="empty-state" style="padding:36px 16px"><p class="empty-desc">${t("没有匹配「{0}」的隧道。", escapeHTML(searchQuery))}</p></div>`;
    return;
  }

  const cards = new Map(Array.from(listEl.children, card => [card.dataset.id, card]));
  filtered.forEach((tunnel, index) => {
    const phase = tunnel.status?.phase || "stopped";
    const isErr = Boolean(tunnel.status?.isError);
    let dotCls = phase;
    if (isErr && phase !== "connecting") dotCls = "error";

    const enabled = pendingToggles.get(tunnel.id) ?? tunnel.enabled;
    const switchPending = enabled && phase !== "connected";
    const summary = tunnel.summary || {};
    const routeText = summary.valid ? summary.routeText : (summary.error || t("命令需要检查"));
    const kindLabel = summary.valid ? summary.kindLabel : t("需检查");

    // Status subtitle
    let statusHTML = "";
    if (phase === "connected") {
      const uptime = formatUptime(tunnel.status.connectedAt);
      statusHTML = `<span class="connection-meta">${t("已连接")}${uptime ? " · " + escapeHTML(uptime) : ""}</span>`;
    } else if (phase === "connecting" || phase === "stopping") {
      const label = phase === "connecting" ? t("连接中…") : t("断开中…");
      statusHTML = `<span class="connection-meta" title="${escapeHTML(tunnel.status.message || label)}">${label}</span>`;
    } else if (tunnel.status?.message) {
      const showLoginHint = /认证|主机密钥|authentication|host key/.test(tunnel.status.message);
      statusHTML = `
        <div class="tunnel-status-line ${isErr ? "error" : "warn"}">
          <span>${escapeHTML(tunnel.status.message)}</span>
          <button class="inline-link" type="button" data-act="logs" data-id="${escapeHTML(tunnel.id)}">${t("查看日志")}</button>
          ${showLoginHint ? `<button class="inline-link" type="button" data-act="terminal" data-id="${escapeHTML(tunnel.id)}">${t("终端测试登录")}</button>` : ""}
        </div>`;
    }

    const inlineStatus = ["connected", "connecting", "stopping"].includes(phase);
    const detailsHTML = `
          <div class="tunnel-top">
            <span class="status-dot ${dotCls}" title="${escapeHTML(tunnel.status?.message || phase)}"></span>
            <span class="tunnel-name">${escapeHTML(tunnel.displayName)}</span>
            <span class="kind-badge ${badgeClassFor(summary)}">${escapeHTML(kindLabel)}</span>
            ${inlineStatus ? statusHTML : ""}
          </div>
          <div class="tunnel-meta">
            <button class="route-pill" type="button" data-act="copy-endpoint" data-copy="${escapeHTML(summary.endpointCopy || tunnel.command)}" title="${escapeHTML(summary.routeDetail || routeText)}&#10;${t(summary.primaryKind === "remote" ? "点击复制服务器端地址 {0}" : "点击复制地址 {0}", escapeHTML(summary.endpointCopy || tunnel.command))}">
              <span>${escapeHTML(routeText)}</span>
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>
            </button>
          </div>
          ${inlineStatus ? "" : statusHTML}`;

    let card = cards.get(tunnel.id);
    if (!card) {
      card = document.createElement("article");
      card.className = "tunnel-card";
      card.dataset.id = tunnel.id;
      card.innerHTML = `
        <div class="tunnel-main"></div>
        <div class="tunnel-controls">
          <div class="row-actions">
            <button class="icon-btn" type="button" data-act="more" data-id="${escapeHTML(tunnel.id)}" title="${t("更多操作")}">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>
            </button>
          </div>
          <label class="apple-switch">
            <input type="checkbox" data-act="toggle" data-id="${escapeHTML(tunnel.id)}">
            <span class="switch-track"><span class="switch-thumb"></span></span>
          </label>
        </div>`;
    }
    if (card.detailsHTML !== detailsHTML) {
      card.querySelector(".tunnel-main").innerHTML = detailsHTML;
      card.detailsHTML = detailsHTML;
    }
    const toggle = card.querySelector(".apple-switch");
    toggle.classList.toggle("pending", switchPending);
    toggle.title = enabled ? t("断开连接") : t("打开连接");
    toggle.querySelector("input").checked = enabled;
    if (card !== listEl.children[index]) listEl.insertBefore(card, listEl.children[index] || null);
    cards.delete(tunnel.id);
  });
  for (const obsolete of cards.values()) obsolete.remove();
}

// ============================================================================
// Tunnel Row Interactions & Popover Menu
// ============================================================================
const sortableList = $("tunnelList");
const scrollPane = sortableList.closest("main");
let sortGesture = null;
let savingOrder = false;

sortableList.addEventListener("pointerdown", (event) => {
  const card = event.target.closest(".tunnel-card");
  if (!card || !event.isPrimary || event.button !== 0 || sortGesture || savingOrder ||
      sortableList.children.length < 2 || event.target.closest("button, input, label, a")) return;
  sortGesture = { card, pointer: event.pointerId, startY: event.clientY, y: event.clientY, active: false, frame: 0 };
});

function paintSort(gesture) {
  const {rows, bounds, from, card} = gesture;
  const origin = bounds[from];
  const delta = gesture.y - gesture.startY + scrollPane.scrollTop - gesture.startScroll;
  const offset = Math.max(bounds[0].top - origin.top, Math.min(delta, bounds.at(-1).bottom - origin.bottom));
  card.style.transform = `translateY(${offset}px)`;
  let to = from;
  bounds.forEach((rect, index) => {
    const middle = rect.top + rect.height / 2;
    if (index > from && origin.bottom + offset >= middle) to = index;
    if (index < from && origin.top + offset <= middle) to = Math.min(to, index);
  });
  if (to === gesture.to) return;
  gesture.to = to;
  const space = origin.height + gesture.gap;
  rows.forEach((row, index) => {
    if (index === from) return;
    const shift = index > from && index <= to ? -space : index < from && index >= to ? space : 0;
    row.style.transform = shift ? `translateY(${shift}px)` : "";
  });
}

function sortFrame() {
  const gesture = sortGesture;
  if (!gesture?.active) return;
  gesture.frame = 0;
  const pane = scrollPane.getBoundingClientRect();
  const edge = 36;
  const speed = gesture.y < pane.top + edge ? gesture.y - pane.top - edge : Math.max(0, gesture.y - pane.bottom + edge);
  const previous = scrollPane.scrollTop;
  if (speed) scrollPane.scrollTop += Math.sign(speed) * Math.ceil(Math.min(Math.abs(speed), edge) / 3);
  paintSort(gesture);
  if (scrollPane.scrollTop !== previous) gesture.frame = requestAnimationFrame(sortFrame);
}

window.addEventListener("pointermove", (event) => {
  const gesture = sortGesture;
  if (!gesture || event.pointerId !== gesture.pointer) return;
  gesture.y = event.clientY;
  if (!gesture.active) {
    if (Math.abs(gesture.y - gesture.startY) < 5) return;
    gesture.rows = Array.from(sortableList.children);
    gesture.from = gesture.rows.indexOf(gesture.card);
    if (gesture.from < 0) { sortGesture = null; return; }
    gesture.to = gesture.from;
    gesture.bounds = gesture.rows.map(row => row.getBoundingClientRect());
    gesture.startScroll = scrollPane.scrollTop;
    gesture.gap = parseFloat(getComputedStyle(sortableList).rowGap) || 0;
    gesture.active = true;
    sortableList.setPointerCapture(event.pointerId);
    sortableList.classList.add("sorting");
    gesture.card.classList.add("dragging");
    closeRowMenu();
  }
  if (!gesture.frame) gesture.frame = requestAnimationFrame(sortFrame);
});

async function finishSort(commit, event) {
  const gesture = sortGesture;
  if (!gesture || (event?.pointerId != null && event.pointerId !== gesture.pointer)) return;
  sortGesture = null;
  if (!gesture.active) return;
  cancelAnimationFrame(gesture.frame);
  if (commit) { gesture.y = event.clientY; paintSort(gesture); }
  if (sortableList.hasPointerCapture(gesture.pointer)) sortableList.releasePointerCapture(gesture.pointer);
  const {card, rows, from, to} = gesture;
  const positions = rows.map(row => row.getBoundingClientRect().top);
  const target = rows[to];
  const moved = commit && from !== to;
  sortableList.classList.remove("sorting");
  card.classList.remove("dragging");
  if (moved) sortableList.insertBefore(card, from < to ? target.nextSibling : target);
  rows.forEach(row => { row.style.transform = ""; });
  if (!matchMedia("(prefers-reduced-motion: reduce)").matches) {
    rows.forEach((row, index) => {
      const delta = positions[index] - row.getBoundingClientRect().top;
      if (Math.abs(delta) > 0.5) row.animate([{transform: `translateY(${delta}px)`}, {transform: "none"}], {duration: 165, easing: "cubic-bezier(.2,.75,.25,1)"});
    });
  }
  if (!moved) { render(); return; }
  savingOrder = true;
  try {
    const result = await api(`/api/tunnels/${encodeURIComponent(card.dataset.id)}/move`, {
      method: "POST", body: { targetId: target.dataset.id, after: from < to },
    });
    appState = result.state;
  } catch (err) {
    showToast(err.message);
  } finally {
    savingOrder = false;
    render();
  }
}

window.addEventListener("pointerup", event => finishSort(true, event));
window.addEventListener("pointercancel", event => finishSort(false, event));
sortableList.addEventListener("lostpointercapture", event => finishSort(false, event));
window.addEventListener("blur", () => finishSort(false));
window.addEventListener("keydown", event => { if (event.key === "Escape") finishSort(false); });

$("tunnelList").addEventListener("change", async (e) => {
  const input = e.target.closest('input[data-act="toggle"]');
  if (!input) return;
  const id = input.dataset.id;
  const enabled = input.checked;
  if (pendingToggles.has(id)) {
    input.checked = pendingToggles.get(id);
    return;
  }
  pendingToggles.set(id, enabled);
  try {
    const res = await api(`/api/tunnels/${id}/toggle`, {
      method: "POST",
      body: { enabled },
    });
    if (res.state) appState = res.state;
  } catch (err) {
    showToast(err.message);
    input.checked = !enabled;
  } finally {
    pendingToggles.delete(id);
    render();
  }
});

$("tunnelList").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-act]");
  if (!btn) return;
  const act = btn.dataset.act;
  const id = btn.dataset.id;
  const tunnel = appState?.tunnels?.find((x) => x.id === id);

  if (act === "copy-endpoint") {
    const val = btn.dataset.copy;
    if (val) copyText(val, t("已复制 {0}", val));
    return;
  }
  if (!tunnel) return;

  if (act === "edit") {
    openEditor(tunnel);
  } else if (act === "logs") {
    openLogs(tunnel);
  } else if (act === "terminal") {
    openTerminalLogin(tunnel.command);
  } else if (act === "more") {
    e.stopPropagation();
    openRowMenu(tunnel, btn);
  }
});

function openRowMenu(tunnel, anchorBtn) {
  const menu = $("rowMenu");
  if (activeMenuTunnelId === tunnel.id && !menu.classList.contains("hidden")) {
    closeRowMenu();
    return;
  }
  activeMenuTunnelId = tunnel.id;

  const loginCmd = tunnel.summary?.loginCheckCommand || "";
  menu.innerHTML = `
    <button class="menu-item" type="button" data-menu="edit">${t("编辑隧道")}</button>
    <button class="menu-item" type="button" data-menu="logs">${t("查看日志")}</button>
    <button class="menu-item" type="button" data-menu="reconnect">${t("重新连接")}</button>
    <button class="menu-item" type="button" data-menu="copy-cmd">${t("复制 SSH 命令")}</button>
    ${loginCmd ? `<button class="menu-item" type="button" data-menu="terminal">${t("在终端测试登录")}</button>` : ""}
    <div class="menu-divider"></div>
    <button class="menu-item danger" type="button" data-menu="delete">${t("删除隧道")}</button>
  `;

  menu.classList.remove("hidden");
  const rect = anchorBtn.getBoundingClientRect();
  const mw = menu.offsetWidth;
  const mh = menu.offsetHeight;
  let left = Math.min(window.innerWidth - mw - 12, Math.max(12, rect.right - mw));
  let top = rect.bottom + 6;
  if (top + mh > window.innerHeight - 12) {
    top = rect.top - mh - 6;
  }
  menu.style.left = `${left}px`;
  menu.style.top = `${top}px`;
}

function closeRowMenu() {
  $("rowMenu").classList.add("hidden");
  activeMenuTunnelId = null;
}

$("rowMenu").addEventListener("click", async (e) => {
  const item = e.target.closest("[data-menu]");
  if (!item || !activeMenuTunnelId) return;
  const id = activeMenuTunnelId;
  const tunnel = appState?.tunnels?.find((x) => x.id === id);
  closeRowMenu();
  if (!tunnel) return;

  const action = item.dataset.menu;
  if (action === "edit") {
    openEditor(tunnel);
  } else if (action === "logs") {
    openLogs(tunnel);
  } else if (action === "reconnect") {
    try {
      const res = await api(`/api/tunnels/${id}/reconnect`, { method: "POST" });
      if (res.state) { appState = res.state; render(); }
      showToast(t("正在重新连接…"));
    } catch (err) {
      showToast(err.message);
    }
  } else if (action === "copy-cmd") {
    copyText(tunnel.command, t("已复制 SSH 命令"));
  } else if (action === "terminal") {
    openTerminalLogin(tunnel.command);
  } else if (action === "delete") {
    openConfirmDelete(tunnel);
  }
});

document.addEventListener("click", (e) => {
  if (!$("rowMenu").contains(e.target)) {
    closeRowMenu();
  }
});

async function openTerminalLogin(command) {
  try {
    const res = await api("/api/terminal/login", { method: "POST", body: { command } });
    showToast(t("已启动终端登录检查"));
    return res;
  } catch (err) {
    showToast(err.message);
  }
}

// ============================================================================
// Editor Modal Sheet (Simple & Manual)
// ============================================================================
async function openEditor(tunnel = null) {
  closeRowMenu();
  editorState = {
    open: true,
    editingId: tunnel ? tunnel.id : null,
    mode: "simple",
    kind: "local",
    preservedArguments: [],
    bindAddress: "",
    lastValidCommand: tunnel ? tunnel.command : "",
    loginCheckCommand: tunnel?.summary?.loginCheckCommand || "",
  };

  $("editorTitle").textContent = tunnel ? t("编辑隧道") : t("新建隧道");
  $("connectNowWrap").classList.toggle("hidden", Boolean(tunnel));
  $("fEnableNow").checked = false;
  $("editorError").classList.add("hidden");
  $("modeNotice").classList.add("hidden");
  $("preservedNotice").classList.add("hidden");
  $("firstConnectHelp").open = false;

  // Reset fields
  $("fDestination").value = "";
  $("fSSHPort").value = "";
  $("fListenPort").value = "";
  $("fTargetHost").value = "localhost";
  $("fTargetPort").value = "";
  $("fSimpleName").value = tunnel ? (tunnel.name || "") : "";
  $("fManualName").value = tunnel ? (tunnel.name || "") : "";
  $("fManualCommand").value = tunnel ? tunnel.command : "";

  if (tunnel) {
    try {
      const parsed = await api("/api/command/parse", {
        method: "POST",
        body: { command: tunnel.command },
      });
      if (parsed.setup) {
        applySetupToForm(parsed.setup);
        setEditorMode("simple");
      } else {
        setEditorMode("manual");
        if (parsed.modeMessage) {
          showModeNotice(parsed.modeMessage);
        }
      }
    } catch {
      setEditorMode("manual");
    }
  } else {
    setKind("local");
    setEditorMode("simple");
  }

  $("editorBackdrop").classList.remove("hidden");
  setTimeout(() => {
    if (editorState.mode === "simple") $("fDestination").focus();
    else $("fManualCommand").focus();
  }, 40);
}

function closeEditor() {
  editorState.open = false;
  $("editorBackdrop").classList.add("hidden");
}

function applySetupToForm(setup) {
  editorState.kind = setup.kind || "local";
  editorState.preservedArguments = setup.preservedArguments || [];
  editorState.bindAddress = setup.bindAddress || "";
  $("fDestination").value = setup.destination || "";
  $("fSSHPort").value = setup.sshPort || "";
  $("fListenPort").value = setup.listenPort || "";
  $("fTargetHost").value = setup.targetHost || "localhost";
  $("fTargetPort").value = setup.targetPort || "";
  $("preservedNotice").classList.toggle("hidden", editorState.preservedArguments.length === 0);
  setKind(editorState.kind);
}

function showModeNotice(msg) {
  const el = $("modeNotice");
  if (!msg) {
    el.classList.add("hidden");
    return;
  }
  el.textContent = msg;
  el.classList.remove("hidden");
}

function setEditorMode(mode) {
  editorState.mode = mode;
  $("tabSimple").classList.toggle("active", mode === "simple");
  $("tabManual").classList.toggle("active", mode === "manual");
  $("tabSimple").setAttribute("aria-selected", mode === "simple");
  $("tabManual").setAttribute("aria-selected", mode === "manual");
  $("simplePane").classList.toggle("hidden", mode !== "simple");
  $("manualPane").classList.toggle("hidden", mode !== "manual");
  $("editorError").classList.add("hidden");

  if (mode === "simple") {
    refreshSimplePreview();
  } else {
    refreshManualValidation();
  }
}

function setKind(kind) {
  editorState.kind = kind;
  document.querySelectorAll(".kind-card").forEach((c) => {
    c.classList.toggle("active", c.dataset.kind === kind);
  });

  const isDynamic = kind === "dynamic";
  $("rowTargetHost").classList.toggle("hidden", isDynamic);
  $("rowTargetPort").classList.toggle("hidden", isDynamic);

  if (kind === "local") {
    $("lblListenPort").textContent = t("本地端口");
    $("fListenPort").placeholder = t("例如 {0}", 8080);
    $("lblTargetHost").textContent = t("服务器侧服务地址");
    $("lblTargetPort").textContent = t("服务器侧端口");
    $("fTargetPort").placeholder = t("例如 {0}", 80);
  } else if (kind === "remote") {
    $("lblListenPort").textContent = t("服务器监听端口");
    $("fListenPort").placeholder = t("例如 {0}", 9000);
    $("lblTargetHost").textContent = t("本机服务地址");
    $("lblTargetPort").textContent = t("本机服务端口");
    $("fTargetPort").placeholder = t("例如 {0}", 3000);
  } else {
    $("lblListenPort").textContent = t("本地代理端口");
    $("fListenPort").placeholder = t("例如 {0}", 1080);
  }

  refreshSimplePreview();
}

function currentSetupPayload() {
  return {
    kind: editorState.kind,
    destination: $("fDestination").value.trim(),
    sshPort: $("fSSHPort").value.trim(),
    listenPort: $("fListenPort").value.trim(),
    targetHost: $("fTargetHost").value.trim() || "localhost",
    targetPort: $("fTargetPort").value.trim(),
    bindAddress: editorState.bindAddress || "",
    preservedArguments: editorState.preservedArguments || [],
  };
}

function buildDraftLocalPreview(s) {
  const lp = s.listenPort || (s.kind === "dynamic" ? "1080" : "8080");
  const th = s.targetHost || "localhost";
  const tp = s.targetPort || (s.kind === "remote" ? "3000" : "80");
  const dest = s.destination || "user@server";
  const target = `${escapeHTML(th)}:${escapeHTML(tp)}`;
  const code = (text) => `<code>${text}</code>`;

  // Live visual route diagram
  const diag = $("routeDiagram");
  if (s.kind === "local") {
    diag.innerHTML = `
      <span class="route-node">${t("本机 :{0}", escapeHTML(lp))}</span>
      <span class="route-arrow">── SSH ──▶</span>
      <span class="route-node">${target}</span>`;
    $("usageHintBox").innerHTML = t("连接后，在本机访问 {0} 即可直达服务器侧的 {1}。", code(`localhost:${escapeHTML(lp)}`), code(target));
  } else if (s.kind === "remote") {
    diag.innerHTML = `
      <span class="route-node">${t("服务器 :{0}", escapeHTML(lp))}</span>
      <span class="route-arrow">── SSH ──▶</span>
      <span class="route-node">${t("本机 {0}", target)}</span>`;
    $("usageHintBox").innerHTML = t("连接后，在 SSH 服务器访问 {0} 即可访问本机的 {1}。", code(`localhost:${escapeHTML(lp)}`), code(target));
  } else {
    diag.innerHTML = `
      <span class="route-node">SOCKS5 127.0.0.1:${escapeHTML(lp)}</span>
      <span class="route-arrow">── SSH ──▶</span>
      <span class="route-node">${escapeHTML(dest)}</span>`;
    $("usageHintBox").innerHTML = t("连接后，在需要代理的应用中设置 SOCKS5 代理为 {0}。", code(`127.0.0.1:${escapeHTML(lp)}`));
  }

  // Quick live command string preview
  const parts = ["ssh", "-N"];
  if (s.sshPort) parts.push("-p", s.sshPort);
  if (s.kind === "local") parts.push("-L", `${lp}:${th}:${tp}`);
  else if (s.kind === "remote") parts.push("-R", `${lp}:${th}:${tp}`);
  else parts.push("-D", lp);
  if (s.preservedArguments?.length) parts.push(...s.preservedArguments);
  parts.push(dest);
  return parts.join(" ");
}

let simpleDebounce = null;
function refreshSimplePreview() {
  const s = currentSetupPayload();
  const draft = buildDraftLocalPreview(s);
  $("generatedCmdPreview").textContent = draft;
  editorState.lastValidCommand = draft;

  clearTimeout(simpleDebounce);
  simpleDebounce = setTimeout(async () => {
    try {
      const res = await api("/api/command/build", { method: "POST", body: s });
      if (res.valid && res.command) {
        $("generatedCmdPreview").textContent = res.command;
        editorState.lastValidCommand = res.command;
        editorState.loginCheckCommand = res.summary?.loginCheckCommand || "";
      } else {
        editorState.loginCheckCommand = s.destination
          ? `ssh -o ClearAllForwardings=yes -o SessionType=default -o BatchMode=no -o RequestTTY=auto ${s.sshPort ? "-p " + s.sshPort + " " : ""}${s.destination}`
          : "";
      }
    } catch { /* ignore transient */ }
  }, 150);
}

let manualDebounce = null;
function refreshManualValidation() {
  const raw = $("fManualCommand").value.trim();
  const badge = $("manualValidBadge");
  if (!raw) {
    badge.className = "valid-pill";
    badge.textContent = t("等待输入");
    editorState.loginCheckCommand = "";
    return;
  }
  clearTimeout(manualDebounce);
  manualDebounce = setTimeout(async () => {
    try {
      const res = await api("/api/command/parse", { method: "POST", body: { command: raw } });
      if (res.summary?.valid) {
        badge.className = "valid-pill ok";
        badge.textContent = t("有效 · {0}", res.summary.kindLabel);
        editorState.lastValidCommand = raw;
        editorState.loginCheckCommand = res.summary.loginCheckCommand || "";
        $("editorError").classList.add("hidden");
      } else {
        badge.className = "valid-pill bad";
        badge.textContent = t("需要检查");
        editorState.loginCheckCommand = "";
      }
    } catch { /* ignore */ }
  }, 160);
}

// Switch between Simple and Manual modes cleanly
$("tabSimple").addEventListener("click", async () => {
  if (editorState.mode === "simple") return;
  $("fSimpleName").value = $("fManualName").value;
  const raw = $("fManualCommand").value.trim();
  showModeNotice("");
  if (!raw) {
    setEditorMode("simple");
    return;
  }
  try {
    const res = await api("/api/command/parse", { method: "POST", body: { command: raw } });
    if (res.setup) {
      applySetupToForm(res.setup);
      setEditorMode("simple");
    } else if (res.modeMessage) {
      showModeNotice(res.modeMessage);
    } else if (res.summary && !res.summary.valid) {
      showModeNotice(res.summary.error || t("当前命令尚未填写完整，请先在手动命令中修正。"));
    }
  } catch (err) {
    showModeNotice(err.message);
  }
});

$("tabManual").addEventListener("click", async () => {
  if (editorState.mode === "manual") return;
  $("fManualName").value = $("fSimpleName").value;
  showModeNotice("");
  const s = currentSetupPayload();
  try {
    const res = await api("/api/command/build", { method: "POST", body: s });
    if (res.valid && res.command) {
      $("fManualCommand").value = res.command;
    } else if (s.destination || s.listenPort) {
      $("fManualCommand").value = buildDraftLocalPreview(s);
    }
  } catch { /* keep manual */ }
  setEditorMode("manual");
});

document.querySelectorAll(".kind-card").forEach((card) => {
  card.addEventListener("click", () => setKind(card.dataset.kind));
});

["fDestination", "fSSHPort", "fListenPort", "fTargetHost", "fTargetPort"].forEach((id) => {
  $(id).addEventListener("input", () => {
    $("editorError").classList.add("hidden");
    refreshSimplePreview();
  });
});

$("fManualCommand").addEventListener("input", () => {
  $("editorError").classList.add("hidden");
  refreshManualValidation();
});

$("btnCopyGenerated").addEventListener("click", () => {
  copyText($("generatedCmdPreview").textContent, t("已复制 SSH 命令"));
});

$("btnCopyLogin").addEventListener("click", () => {
  if (!editorState.loginCheckCommand) {
    showToast(t("请先填写 SSH 目标"));
    return;
  }
  copyText(editorState.loginCheckCommand, t("已复制登录检查命令"));
});

$("btnOpenTerminal").addEventListener("click", async () => {
  const cmd = editorState.mode === "manual"
    ? $("fManualCommand").value.trim()
    : editorState.lastValidCommand;
  if (!cmd) {
    showToast(t("请先填写有效的 SSH 配置"));
    return;
  }
  await openTerminalLogin(cmd);
});

async function saveEditor() {
  const errBox = $("editorError");
  errBox.classList.add("hidden");

  let finalCmd = "";
  let finalName = "";

  if (editorState.mode === "simple") {
    finalName = $("fSimpleName").value.trim();
    const res = await api("/api/command/build", {
      method: "POST",
      body: currentSetupPayload(),
    });
    if (!res.valid) {
      errBox.textContent = res.error || t("请检查填写内容。");
      errBox.classList.remove("hidden");
      return;
    }
    finalCmd = res.command;
  } else {
    finalName = $("fManualName").value.trim();
    finalCmd = $("fManualCommand").value.trim();
  }

  try {
    const body = { name: finalName, command: finalCmd };
    if (!editorState.editingId) {
      body.enabled = $("fEnableNow").checked;
    }
    const url = editorState.editingId ? `/api/tunnels/${editorState.editingId}` : "/api/tunnels";
    const method = editorState.editingId ? "PUT" : "POST";
    const res = await api(url, { method, body });
    if (res.state) {
      appState = res.state;
      render();
    }
    closeEditor();
    showToast(editorState.editingId ? t("已保存修改") : t("已添加隧道"));
  } catch (err) {
    errBox.textContent = err.message;
    errBox.classList.remove("hidden");
  }
}

$("btnEditorSave").addEventListener("click", saveEditor);
$("btnEditorCancel").addEventListener("click", closeEditor);
$("btnEditorClose").addEventListener("click", closeEditor);
$("editorBackdrop").addEventListener("click", (e) => {
  if (e.target === $("editorBackdrop")) closeEditor();
});

// ============================================================================
// Logs Modal Sheet
// ============================================================================
async function openLogs(tunnel) {
  activeLogsTunnelId = tunnel.id;
  $("logsTitle").textContent = t("{0} · 连接日志", tunnel.displayName);
  $("logsSubtitle").textContent = tunnel.command;
  $("logsBackdrop").classList.remove("hidden");
  await refreshLogs();
  clearInterval(logsPollTimer);
  logsPollTimer = setInterval(refreshLogs, 1200);
}

function closeLogs() {
  activeLogsTunnelId = null;
  clearInterval(logsPollTimer);
  $("logsBackdrop").classList.add("hidden");
}

async function refreshLogs() {
  if (!activeLogsTunnelId) return;
  try {
    const res = await api(`/api/tunnels/${activeLogsTunnelId}/logs`);
    const lines = res.logs || [];
    const box = $("logsContent");
    const wasBottom = box.scrollTop + box.clientHeight >= box.scrollHeight - 24;
    if (lines.length === 0) {
      box.innerHTML = `<span class="log-line-dim">${t("暂无日志。打开连接开关后，SSH 诊断信息会实时显示在这里。")}</span>`;
      return;
    }
    box.innerHTML = lines.map((line) => {
      const lower = line.toLowerCase();
      let cls = "";
      if (lower.includes("entering interactive session") || lower.includes("remote forward success")) {
        cls = "log-line-ok";
      } else if (lower.includes("permission denied") || lower.includes("failed") || lower.includes("error") || lower.includes("refused") || lower.includes("already in use")) {
        cls = "log-line-err";
      } else if (lower.includes("debug1:")) {
        cls = "log-line-dim";
      }
      return `<div class="${cls}">${escapeHTML(line)}</div>`;
    }).join("");
    if (wasBottom) box.scrollTop = box.scrollHeight;
  } catch { /* ignore */ }
}

$("btnLogsClose").addEventListener("click", closeLogs);
$("logsBackdrop").addEventListener("click", (e) => {
  if (e.target === $("logsBackdrop")) closeLogs();
});
$("btnLogsClear").addEventListener("click", async () => {
  if (!activeLogsTunnelId) return;
  await api(`/api/tunnels/${activeLogsTunnelId}/logs`, { method: "DELETE" });
  refreshLogs();
});
$("btnLogsCopy").addEventListener("click", () => {
  copyText($("logsContent").innerText, t("已复制日志"));
});
$("btnLogsTestLogin").addEventListener("click", () => {
  const tunnel = appState?.tunnels?.find((x) => x.id === activeLogsTunnelId);
  if (tunnel) openTerminalLogin(tunnel.command);
});
$("btnLogsReconnect").addEventListener("click", async () => {
  if (!activeLogsTunnelId) return;
  await api(`/api/tunnels/${activeLogsTunnelId}/reconnect`, { method: "POST" });
  showToast(t("正在重新连接…"));
  setTimeout(refreshLogs, 400);
});

// ============================================================================
// Settings Sheet
// ============================================================================
function syncSettingsUI() {
  if (!appState) return;
  const s = appState.settings || {};
  applyTheme(s.theme || "system");
  document.querySelectorAll("[data-language]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.language === (s.language || "system"));
  });
  $("sMinimizeToTray").checked = s.minimizeToTray !== false;
  $("sLaunchAtLogin").checked = Boolean(s.launchAtLogin);
  $("sSSHPath").value = s.sshExecutable || "";
  $("sSSHDetected").textContent = appState.ssh?.available ? appState.ssh.path : t("未检测到 {0}", platformText().sshName);
  $("sConfigDir").textContent = appState.configDir || "";
  $("sConfigDir").title = appState.configDir || "";
  $("sVersionLabel").textContent = `SSH Tunnel Manager v${appState.version || "1.0.0"}`;
}

function openSettings() {
  syncSettingsUI();
  $("settingsBackdrop").classList.remove("hidden");
}

function closeSettings() {
  $("settingsBackdrop").classList.add("hidden");
}

async function persistSettings(patch) {
  const next = Object.assign({}, appState.settings, patch);
  try {
    const res = await api("/api/settings", { method: "PUT", body: next });
    if (res.state) {
      appState = res.state;
      render();
    }
    return true;
  } catch (err) {
    showToast(err.message);
    syncSettingsUI();
    return false;
  }
}

document.querySelectorAll("[data-theme]").forEach((btn) => {
  btn.addEventListener("click", () => persistSettings({ theme: btn.dataset.theme }));
});
document.querySelectorAll("[data-language]").forEach((btn) => {
  btn.addEventListener("click", () => persistSettings({ language: btn.dataset.language }));
});
$("sMinimizeToTray").addEventListener("change", (e) => persistSettings({ minimizeToTray: e.target.checked }));
$("sLaunchAtLogin").addEventListener("change", (e) => persistSettings({ launchAtLogin: e.target.checked }));
$("sSSHPath").addEventListener("change", async (e) => {
  if (await persistSettings({ sshExecutable: e.target.value.trim() })) showToast(t("已更新 SSH 路径"));
});

$("btnImportJSON").addEventListener("click", () => $("importFileInput").click());
$("btnEmptyImport").addEventListener("click", () => $("importFileInput").click());
$("importFileInput").addEventListener("change", async (e) => {
  const file = e.target.files?.[0];
  e.target.value = "";
  if (!file) return;
  try {
    const text = await file.text();
    const res = await api("/api/tunnels/import", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: text,
    });
    if (res.state) {
      appState = res.state;
      render();
    }
    showToast(t("已导入 {0} 条隧道配置", res.imported));
    closeSettings();
  } catch (err) {
    showToast(err.message);
  }
});

$("btnExportJSON").addEventListener("click", () => {
  window.location.href = `/api/tunnels/export?token=${encodeURIComponent(TOKEN)}`;
  showToast(t(platformText().exported || "已导出 tunnels.json"));
});

$("btnQuitApp").addEventListener("click", async () => {
  await api("/api/app/quit", { method: "POST" });
});

$("btnSettings").addEventListener("click", openSettings);
$("btnSettingsClose").addEventListener("click", closeSettings);
$("settingsBackdrop").addEventListener("click", (e) => {
  if (e.target === $("settingsBackdrop")) closeSettings();
});

// ============================================================================
// Delete Confirmation
// ============================================================================
function openConfirmDelete(tunnel) {
  pendingDeleteId = tunnel.id;
  $("confirmTitle").textContent = t("删除「{0}」？", tunnel.displayName);
  $("confirmMessage").textContent = t("连接会停止，并释放它的端口。");
  $("confirmBackdrop").classList.remove("hidden");
}

function closeConfirmDelete() {
  pendingDeleteId = null;
  $("confirmBackdrop").classList.add("hidden");
}

$("btnConfirmCancel").addEventListener("click", closeConfirmDelete);
$("confirmBackdrop").addEventListener("click", (e) => {
  if (e.target === $("confirmBackdrop")) closeConfirmDelete();
});
$("btnConfirmDelete").addEventListener("click", async () => {
  if (!pendingDeleteId) return;
  const id = pendingDeleteId;
  closeConfirmDelete();
  try {
    const res = await api(`/api/tunnels/${id}`, { method: "DELETE" });
    if (res.state) {
      appState = res.state;
      render();
    }
    showToast(t("已删除隧道"));
  } catch (err) {
    showToast(err.message);
  }
});

// ============================================================================
// Global Controls & Keyboard Shortcuts
// ============================================================================
$("btnAddTunnel").addEventListener("click", () => openEditor(null));
$("btnEmptyAdd").addEventListener("click", () => openEditor(null));

$("btnBatchToggle").addEventListener("click", async () => {
  const action = $("btnBatchToggle").dataset.action;
  try {
    const endpoint = action === "disconnect" ? "/api/tunnels/disconnect-all" : "/api/tunnels/connect-all";
    const res = await api(endpoint, { method: "POST" });
    if (res.state) {
      appState = res.state;
      render();
    }
    showToast(action === "disconnect" ? t("已全部断开") : t("正在连接全部隧道…"));
  } catch (err) {
    showToast(err.message);
  }
});

$("searchInput").addEventListener("input", (e) => {
  searchQuery = e.target.value;
  render();
});

document.addEventListener("keydown", (e) => {
  // On macOS Ctrl+F / Ctrl+N move the text cursor, so only ⌘ triggers shortcuts there.
  const mod = appState?.platform === "macos" ? e.metaKey : e.ctrlKey;
  if (e.key === "Escape") {
    closeRowMenu();
    if (!$("confirmBackdrop").classList.contains("hidden")) closeConfirmDelete();
    else if (editorState.open) closeEditor();
    else if (activeLogsTunnelId) closeLogs();
    else if (!$("settingsBackdrop").classList.contains("hidden")) closeSettings();
    return;
  }
  if (mod && e.key.toLowerCase() === "n" && !editorState.open) {
    e.preventDefault();
    openEditor(null);
  } else if (mod && e.key === ",") {
    e.preventDefault();
    openSettings();
  } else if (mod && e.key.toLowerCase() === "f") {
    e.preventDefault();
    $("searchBarWrap").classList.remove("hidden");
    $("searchInput").focus();
  } else if (mod && e.key === "Enter" && editorState.open) {
    e.preventDefault();
    saveEditor();
  }
});

// Refresh uptime strings softly every 30s
setInterval(() => {
  if (appState?.connectedCount > 0) render();
}, 30000);

// ============================================================================
// Bootstrap & Live SSE Connection
// ============================================================================
async function bootstrap() {
  try {
    appState = await api("/api/state");
    render();
  } catch (err) {
    showToast(t("连接本地服务失败：{0}", err.message));
  }

  // Text stays invisible until its font has loaded, so load the bundled fonts first.
  if (appState?.language === "en" && appState.platform !== "macos") {
    await Promise.allSettled([...document.fonts].map((font) => font.load()));
  }
  $("app").classList.remove("hidden");

  const sse = new EventSource(`/api/events?token=${encodeURIComponent(TOKEN)}`);
  sse.onmessage = (ev) => {
    try {
      appState = JSON.parse(ev.data);
      render();
    } catch { /* ignore */ }
  };
}

bootstrap();
