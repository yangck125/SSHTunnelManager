//! Token-authenticated JSON/SSE API and embedded web UI, served on 127.0.0.1 only.

use crate::config::Settings;
use crate::manager::Manager;
use crate::process;
use crate::sshcmd::{self, TunnelSetup};
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::Router;
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::oneshot;

const MAX_IMPORT_BYTES: usize = 4 << 20;

/// Native-shell reactions to UI-driven events.
#[derive(Clone, Default)]
pub struct Hooks {
    pub on_theme_changed: Option<Arc<dyn Fn(String) + Send + Sync>>,
    pub on_quit: Option<Arc<dyn Fn() + Send + Sync>>,
    pub on_show: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Static web assets compiled into the binary.
pub struct Asset {
    pub path: &'static str,
    pub mime: &'static str,
    pub body: &'static [u8],
}

pub static ASSETS: &[Asset] = &[
    Asset { path: "index.html", mime: "text/html; charset=utf-8", body: include_bytes!("../web/index.html") },
    Asset { path: "styles.css", mime: "text/css; charset=utf-8", body: include_bytes!("../web/styles.css") },
    Asset { path: "app.js", mime: "text/javascript; charset=utf-8", body: include_bytes!("../web/app.js") },
    Asset { path: "i18n.js", mime: "text/javascript; charset=utf-8", body: include_bytes!("../web/i18n.js") },
    Asset { path: "fonts/inter.woff2", mime: "font/woff2", body: include_bytes!("../web/fonts/inter.woff2") },
    Asset { path: "fonts/jetbrains-mono.woff2", mime: "font/woff2", body: include_bytes!("../web/fonts/jetbrains-mono.woff2") },
    Asset { path: "app-icon.png", mime: "image/png", body: include_bytes!(concat!(env!("OUT_DIR"), "/app-icon.png")) },
];

#[derive(Clone)]
struct AppState {
    mgr: Manager,
    hooks: Hooks,
    token: Arc<str>,
}

pub struct LocalServer {
    addr: SocketAddr,
    token: String,
    shutdown: Option<oneshot::Sender<()>>,
}

impl LocalServer {
    /// Authenticated entry URL for the web view.
    pub fn url(&self) -> String {
        format!("http://{}/?token={}", self.addr, self.token)
    }
    pub fn port(&self) -> u16 {
        self.addr.port()
    }
    pub fn token(&self) -> &str {
        &self.token
    }
    pub fn close(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Binds an ephemeral localhost port and serves the UI and the API.
pub async fn start(mgr: Manager, hooks: Hooks) -> std::io::Result<LocalServer> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let token = random_hex(24);
    let state = AppState { mgr, hooks, token: token.clone().into() };

    let api = Router::new()
        .route("/api/state", get(handle_state))
        .route("/api/events", get(handle_events))
        .route("/api/tunnels", post(handle_create))
        .route("/api/tunnels/connect-all", post(handle_connect_all))
        .route("/api/tunnels/disconnect-all", post(handle_disconnect_all))
        .route(
            "/api/tunnels/import",
            // Above axum's 2 MB default; the handler itself rejects oversized files with a message.
            post(handle_import).layer(DefaultBodyLimit::max(MAX_IMPORT_BYTES * 2)),
        )
        .route("/api/tunnels/export", get(handle_export))
        .route("/api/tunnels/{id}", put(handle_update).delete(handle_delete))
        .route("/api/tunnels/{id}/{action}", axum::routing::any(handle_tunnel_action))
        .route("/api/command/parse", post(handle_parse))
        .route("/api/command/build", post(handle_build))
        .route("/api/terminal/login", post(handle_terminal))
        .route("/api/settings", put(handle_settings))
        .route("/api/app/quit", post(handle_quit))
        .route("/api/app/show", post(handle_show))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));

    let app = api.fallback(handle_static).with_state(state);
    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });
    Ok(LocalServer { addr, token, shutdown: Some(tx) })
}

async fn auth(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let header_token = req.headers().get("X-Session-Token").and_then(|v| v.to_str().ok());
    let ok = match header_token {
        Some(t) if !t.is_empty() => t == &*state.token,
        _ => query_param(req.uri().query().unwrap_or(""), "token").is_some_and(|t| t == *state.token),
    };
    if !ok {
        return json_response(StatusCode::UNAUTHORIZED, &json!({"error": "unauthorized"}));
    }
    next.run(req).await
}

fn query_param(query: &str, key: &str) -> Option<String> {
    serde_urlencoded_lite(query).remove(key)
}

/// Minimal `application/x-www-form-urlencoded` parsing for the token and flags.
fn serde_urlencoded_lite(query: &str) -> HashMap<String, String> {
    fn decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                    match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        Some(b) => {
                            out.push(b);
                            i += 2;
                        }
                        None => out.push(b'%'),
                    }
                }
                b => out.push(b),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    let mut map = HashMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.entry(decode(k)).or_insert_with(|| decode(v));
    }
    map
}

fn json_response(status: StatusCode, value: &impl serde::Serialize) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn ok_json(value: &impl serde::Serialize) -> Response {
    json_response(StatusCode::OK, value)
}

fn bad_request(msg: impl Into<String>) -> Response {
    json_response(StatusCode::BAD_REQUEST, &json!({"error": msg.into()}))
}

/// Decodes the first JSON value of the body (trailing data ignored, like the old server).
fn decode_body<T: DeserializeOwned>(body: &Bytes) -> Result<T, Response> {
    serde_json::Deserializer::from_slice(body)
        .into_iter::<T>()
        .next()
        .and_then(Result::ok)
        .ok_or_else(|| bad_request(tr!("请求格式无效", "Invalid request")))
}

fn state_response(state: &AppState) -> Response {
    ok_json(&json!({"state": state.mgr.snapshot()}))
}

fn result_response(state: &AppState, result: Result<(), String>) -> Response {
    match result {
        Ok(()) => state_response(state),
        Err(e) => bad_request(e),
    }
}

async fn handle_state(State(state): State<AppState>) -> Response {
    ok_json(&state.mgr.snapshot())
}

/// Server-sent events: the current snapshot immediately, then the latest one after
/// every change. Bursts of changes are coalesced instead of queued.
async fn handle_events(State(state): State<AppState>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut rx = state.mgr.subscribe();
    rx.mark_changed();
    let mgr = state.mgr.clone();
    let stream = stream::unfold((rx, mgr), |(mut rx, mgr)| async move {
        rx.changed().await.ok()?;
        let payload = serde_json::to_string(&mgr.snapshot()).ok()?;
        Some((Ok(Event::default().data(payload)), (rx, mgr)))
    });
    Sse::new(stream)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SaveRequest {
    name: String,
    command: String,
    enabled: Option<bool>,
}

async fn handle_create(State(state): State<AppState>, body: Bytes) -> Response {
    let req: SaveRequest = match decode_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state.mgr.save(&req.command, &req.name, None, req.enabled) {
        Ok(id) => ok_json(&json!({"id": id, "state": state.mgr.snapshot()})),
        Err(e) => bad_request(e),
    }
}

async fn handle_update(State(state): State<AppState>, Path(id): Path<String>, body: Bytes) -> Response {
    let req: SaveRequest = match decode_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state.mgr.save(&req.command, &req.name, Some(&id), req.enabled) {
        Ok(_) => ok_json(&json!({"id": id, "state": state.mgr.snapshot()})),
        Err(e) => bad_request(e),
    }
}

async fn handle_delete(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let result = state.mgr.delete(&id);
    result_response(&state, result)
}

async fn handle_tunnel_action(
    State(state): State<AppState>,
    Path((id, action)): Path<(String, String)>,
    method: Method,
    body: Bytes,
) -> Response {
    let not_allowed = || StatusCode::METHOD_NOT_ALLOWED.into_response();
    match action.as_str() {
        "move" => {
            if method != Method::POST {
                return not_allowed();
            }
            #[derive(Deserialize, Default)]
            #[serde(default, rename_all = "camelCase")]
            struct MoveRequest {
                target_id: String,
                after: bool,
            }
            match decode_body::<MoveRequest>(&body) {
                Ok(req) => {
                    let result = state.mgr.move_tunnel(&id, &req.target_id, req.after);
                    result_response(&state, result)
                }
                Err(resp) => resp,
            }
        }
        "toggle" => {
            if method != Method::POST {
                return not_allowed();
            }
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct ToggleRequest {
                enabled: bool,
            }
            match decode_body::<ToggleRequest>(&body) {
                Ok(req) => {
                    let result = state.mgr.set_enabled(&id, req.enabled);
                    result_response(&state, result)
                }
                Err(resp) => resp,
            }
        }
        "reconnect" => {
            if method != Method::POST {
                return not_allowed();
            }
            let result = state.mgr.reconnect(&id);
            result_response(&state, result)
        }
        "logs" => match method {
            Method::GET => ok_json(&json!({"logs": state.mgr.logs(&id)})),
            Method::DELETE => {
                state.mgr.clear_logs(&id);
                ok_json(&json!({"logs": []}))
            }
            _ => not_allowed(),
        },
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn handle_connect_all(State(state): State<AppState>) -> Response {
    let result = state.mgr.connect_all();
    result_response(&state, result)
}

async fn handle_disconnect_all(State(state): State<AppState>) -> Response {
    let result = state.mgr.disconnect_all();
    result_response(&state, result)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CommandRequest {
    command: String,
}

async fn handle_parse(body: Bytes) -> Response {
    let req: CommandRequest = match decode_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let summary = sshcmd::summarize(&req.command);
    let (setup, mode_message) = TunnelSetup::from_command(&req.command).unwrap_or((None, String::new()));
    ok_json(&json!({"summary": summary, "setup": setup, "modeMessage": mode_message}))
}

async fn handle_build(body: Bytes) -> Response {
    let setup: TunnelSetup = match decode_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match setup.validate_and_build() {
        Ok(command) => {
            let summary = sshcmd::summarize(&command);
            ok_json(&json!({"valid": true, "command": command, "summary": summary}))
        }
        Err(e) => ok_json(&json!({"valid": false, "error": e.0})),
    }
}

async fn handle_terminal(body: Bytes) -> Response {
    let req: CommandRequest = match decode_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let parsed = match sshcmd::parse(&req.command) {
        Ok(p) => p,
        Err(e) => return bad_request(e.0),
    };
    let login = parsed.login_check_command();
    // May wait for a macOS permission prompt, so keep it off the async workers.
    let command = login.clone();
    let opened = tokio::task::spawn_blocking(move || process::open_terminal_with_command(&command)).await;
    match opened.unwrap_or_else(|e| Err(e.to_string())) {
        Ok(()) => ok_json(&json!({"loginCommand": login})),
        Err(e) => json_response(StatusCode::INTERNAL_SERVER_ERROR, &json!({"error": e})),
    }
}

async fn handle_settings(State(state): State<AppState>, body: Bytes) -> Response {
    let next: Settings = match decode_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let theme = next.theme.clone();
    if let Err(e) = state.mgr.update_settings(next) {
        return bad_request(e);
    }
    if let Some(hook) = &state.hooks.on_theme_changed {
        hook(theme);
    }
    state_response(&state)
}

async fn handle_import(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if body.len() > MAX_IMPORT_BYTES {
        return bad_request(tr!("导入文件过大（上限 4 MB）", "The file is too large (4 MB at most)"));
    }
    let replace = query.get("replace").is_some_and(|v| v == "1");
    match state.mgr.import_tunnels(&body, replace) {
        Ok(count) => ok_json(&json!({"imported": count, "state": state.mgr.snapshot()})),
        Err(e) => bad_request(e),
    }
}

async fn handle_export(State(state): State<AppState>) -> Response {
    match state.mgr.export_tunnels() {
        Ok(data) => {
            let mut resp = Response::new(Body::from(data));
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
            h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"tunnels.json\""));
            resp
        }
        Err(e) => json_response(StatusCode::INTERNAL_SERVER_ERROR, &json!({"error": e})),
    }
}

async fn handle_quit(State(state): State<AppState>) -> Response {
    if let Some(hook) = state.hooks.on_quit.clone() {
        // Reply first; the shell tears the server down afterwards.
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            hook();
        });
    }
    ok_json(&json!({"ok": true}))
}

async fn handle_show(State(state): State<AppState>) -> Response {
    if let Some(hook) = &state.hooks.on_show {
        hook();
    }
    ok_json(&json!({"ok": true}))
}

async fn handle_static(method: Method, uri: axum::http::Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match ASSETS.iter().find(|a| a.path == path) {
        Some(asset) => {
            let mut resp = Response::new(Body::from(asset.body));
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(asset.mime));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            h.insert("X-Content-Type-Options", HeaderValue::from_static("nosniff"));
            resp
        }
        None => (StatusCode::NOT_FOUND, "404 page not found\n").into_response(),
    }
}

#[cfg(test)]
mod tests;
