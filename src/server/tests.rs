use super::*;
use crate::config::Store;
use crate::manager::{Factory, Manager, Timing};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// Minimal HTTP/1.1 client: returns (status, headers, body).
async fn request(port: u16, method: &str, path: &str, token: Option<&str>, body: &str) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let auth = token.map(|t| format!("X-Session-Token: {t}\r\n")).unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head.to_string(), body.to_string())
}

fn json(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"))
}

async fn fixture(tag: &str) -> (Manager, LocalServer) {
    let factory: Factory = Arc::new(|_, _, _, _| Err("disabled in tests".into()));
    let store = Store::new(crate::config::temp_dir(tag)).unwrap();
    let mgr = Manager::with_options(store, None, Timing::default(), factory, "2.2.0-test", tokio::runtime::Handle::current());
    mgr.start().unwrap();
    let srv = start(mgr.clone(), Hooks::default()).await.unwrap();
    (mgr, srv)
}

#[tokio::test]
async fn auth_crud_move_and_build() {
    let (mgr, srv) = fixture("api").await;
    let port = srv.port();
    let token = srv.token().to_string();
    let tok = Some(token.as_str());

    assert_eq!(request(port, "GET", "/api/state", None, "").await.0, 401);
    assert_eq!(request(port, "GET", "/api/state", Some("wrong"), "").await.0, 401);
    let (status, _, body) = request(port, "GET", &format!("/api/state?token={token}"), None, "").await;
    assert_eq!(status, 200);
    assert_eq!(json(&body)["version"], "2.2.0-test");
    assert_eq!(json(&body)["platform"], std::env::consts::OS);

    let (status, head, body) = request(
        port,
        "POST",
        "/api/tunnels",
        tok,
        r#"{"name":"Test API","command":"ssh -N -L 8081:localhost:80 user@demo","enabled":false}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(head.to_lowercase().contains("cache-control: no-store"));
    let created = json(&body);
    let first = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["state"]["tunnels"].as_array().unwrap().len(), 1);
    let view = &created["state"]["tunnels"][0];
    assert_eq!(view["summary"]["routeText"], "localhost:8081 → demo:80");
    assert_eq!(view["status"], serde_json::json!({"phase": "stopped"}));

    let second = mgr.save("ssh -N -D 1080 user@demo", "Proxy", None, None).unwrap();
    for (after, want_first) in [(true, &second), (false, &first)] {
        let body = serde_json::json!({"targetId": second, "after": after}).to_string();
        let (status, _, _) = request(port, "POST", &format!("/api/tunnels/{first}/move"), tok, &body).await;
        assert_eq!(status, 200);
        assert_eq!(&mgr.snapshot().tunnels[0].id, want_first);
    }

    let (status, _, body) =
        request(port, "POST", "/api/command/build", tok, r#"{"kind":"dynamic","destination":"proxy-box","listenPort":"1080"}"#).await;
    assert_eq!(status, 200);
    let built = json(&body);
    assert_eq!(built["valid"], true);
    assert_eq!(built["command"], "ssh -N -D 1080 proxy-box");

    let (_, _, body) = request(port, "POST", "/api/command/build", tok, r#"{"kind":"local","destination":"h","listenPort":"x"}"#).await;
    assert_eq!(json(&body)["valid"], false);

    let (status, _, body) = request(port, "POST", "/api/command/parse", tok, r#"{"command":"ssh -p 22 -L 1:db:2 h"}"#).await;
    assert_eq!(status, 200);
    let parsed = json(&body);
    assert_eq!(parsed["setup"]["sshPort"], "22");
    assert_eq!(parsed["modeMessage"], "");

    let (status, _, body) = request(port, "POST", "/api/tunnels", tok, "not json").await;
    assert_eq!((status, json(&body)["error"].as_str().unwrap()), (400, "请求格式无效"));
    let (status, _, body) = request(port, "POST", "/api/tunnels", tok, r#"{"command":"ssh h"}"#).await;
    assert_eq!(status, 400);
    assert!(json(&body)["error"].as_str().unwrap().contains("端口"));

    let (status, _, body) = request(port, "PUT", &format!("/api/tunnels/{first}"), tok, r#"{"name":"Renamed","command":"ssh -N -L 9000:localhost:80 user@demo"}"#).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(mgr.snapshot().tunnels[0].name, "Renamed");

    assert_eq!(request(port, "GET", &format!("/api/tunnels/{first}/toggle"), tok, "").await.0, 405);
    assert_eq!(request(port, "POST", &format!("/api/tunnels/{first}/nope"), tok, "").await.0, 404);
    let (status, _, body) = request(port, "GET", &format!("/api/tunnels/{first}/logs"), tok, "").await;
    assert_eq!((status, json(&body)["logs"].as_array().unwrap().len()), (200, 0));

    let (status, head, body) = request(port, "GET", &format!("/api/tunnels/export?token={token}"), None, "").await;
    assert_eq!(status, 200);
    assert!(head.contains("attachment; filename=\"tunnels.json\""));
    let (status, _, body) = request(port, "POST", "/api/tunnels/import?replace=1", tok, &body).await;
    assert_eq!((status, json(&body)["imported"].as_u64()), (200, Some(2)));
    // Larger than axum's default 2 MB body limit, but within ours.
    let padded = format!("[]{}", " ".repeat(3 << 20));
    let (status, _, body) = request(port, "POST", "/api/tunnels/import", tok, &padded).await;
    assert_eq!(status, 200, "{body}");

    let (status, _, body) = request(port, "DELETE", &format!("/api/tunnels/{first}"), tok, "").await;
    assert_eq!(status, 200);
    assert_eq!(json(&body)["state"]["tunnels"].as_array().unwrap().len(), 1);

    let (status, head, body) = request(port, "GET", "/", None, "").await;
    assert_eq!(status, 200);
    assert!(head.contains("text/html"));
    assert!(body.contains("SSH Tunnel Manager"));
    assert_eq!(request(port, "GET", "/app-icon.png", None, "").await.0, 200);
    assert_eq!(request(port, "GET", "/missing.js", None, "").await.0, 404);
    mgr.shutdown().await;
}

#[tokio::test]
async fn settings_hook_and_sse_stream() {
    let (mgr, srv) = fixture("sse").await;
    let port = srv.port();
    let token = srv.token().to_string();

    // Open the event stream and read the initial snapshot.
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!("GET /api/events?token={token} HTTP/1.1\r\nHost: x\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut next_event = async || -> Value {
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if let Some(data) = line.strip_prefix("data: ") {
                return json(data.trim());
            }
        }
    };
    let first = tokio::time::timeout(std::time::Duration::from_secs(3), next_event()).await.unwrap();
    assert_eq!(first["tunnels"].as_array().unwrap().len(), 0);

    mgr.save("ssh -N -D 1080 h", "", None, None).unwrap();
    let second = tokio::time::timeout(std::time::Duration::from_secs(3), next_event()).await.unwrap();
    assert_eq!(second["tunnels"].as_array().unwrap().len(), 1);

    let body = r#"{"theme":"dark","minimizeToTray":false,"launchAtLogin":false,"sshExecutable":"  /nope  "}"#;
    let (status, _, body) = request(port, "PUT", "/api/settings", Some(&token), body).await;
    assert_eq!(status, 200);
    let settings = &json(&body)["state"]["settings"];
    assert_eq!(settings["theme"], "dark");
    assert_eq!(settings["sshExecutable"], "/nope");
    mgr.shutdown().await;
}

#[test]
fn query_decoding() {
    let q = serde_urlencoded_lite("token=a%2Bb+c&x=%zz&token=second&%");
    assert_eq!(q["token"], "a+b c");
    assert_eq!(q["x"], "%zz");
}

/// Every file the page refers to must be embedded, or it would silently be missing.
#[test]
fn page_files_are_embedded() {
    let (html, css) = (include_str!("../../web/index.html"), include_str!("../../web/styles.css"));
    let files = [(html, "href=\""), (html, "src=\""), (css, "url(\"")].into_iter().flat_map(|(text, marker)| {
        text.split(marker).skip(1).filter_map(|rest| rest.split('"').next()).filter(|path| !path.starts_with('#'))
    });
    let missing: Vec<&str> = files.filter(|path| !ASSETS.iter().any(|asset| asset.path == *path)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

/// Every Chinese text of the page must have an English entry in web/i18n.js.
#[test]
fn web_texts_are_translated() {
    let (html, app) = (include_str!("../../web/index.html"), include_str!("../../web/app.js"));
    let dictionary = include_str!("../../web/i18n.js");
    let is_chinese = |s: &str| s.contains(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
    // Replaced at runtime by texts that include a shortcut, or the name of a language.
    let exempt = ["添加隧道 (Ctrl+N)", "设置 (Ctrl+,)", "留空自动查找 ssh", "中文"];

    let page = html.split(['<', '>', '"']).map(|s| s.trim().replace("&#10;", "\\n"));
    // Text inside template literals has no quotes of its own, so this also catches a missing t().
    let script = app.lines().filter(|l| !l.contains("showLoginHint =")).flat_map(|l| l.split(['"', '<', '>']));
    let missing: Vec<String> = page
        .chain(script.map(str::to_string))
        .filter(|s| is_chinese(s) && !exempt.contains(&s.as_str()) && !dictionary.contains(&format!("\"{s}\": ")))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}
