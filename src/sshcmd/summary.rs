use super::{Forward, ForwardKind, parse};
use serde::Serialize;
use std::net::IpAddr;

/// UI-friendly metadata about a command, computed once per distinct command and cached.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub valid: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub destination: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_kind: Option<ForwardKind>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub route_text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub route_detail: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub endpoint_copy: String,
    pub forward_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<Forward>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub login_check_command: String,
}

/// Parses a command and builds its UI summary.
pub fn summarize(command: &str) -> Summary {
    let parsed = match parse(command) {
        Ok(p) => p,
        Err(e) => {
            return Summary {
                valid: false,
                error: e.0,
                ..Default::default()
            };
        }
    };

    let first_kind = parsed.forwards[0].kind;
    let count = parsed.forwards.len();
    let kind_label = if count > 1 {
        format!("多转发 ({count})")
    } else {
        match first_kind {
            ForwardKind::Local => "本地转发",
            ForwardKind::Remote => "远程转发",
            ForwardKind::Dynamic => "SOCKS5",
        }
        .to_string()
    };

    let host = ssh_host(&parsed.destination);
    let mut details = vec![format!("SSH 主机：{}", parsed.destination)];
    let mut route_text = String::new();
    let mut endpoint_copy = String::new();
    for (index, forward) in parsed.forwards.iter().enumerate() {
        let (route, endpoint, detail) = describe_forward(forward, &host);
        if index == 0 {
            route_text = route;
            endpoint_copy = endpoint;
        }
        details.push(detail);
    }
    if count > 1 {
        route_text = format!("{route_text} 等 {count} 项");
    }

    Summary {
        valid: true,
        error: String::new(),
        login_check_command: parsed.login_check_command(),
        destination: parsed.destination,
        kind_label,
        primary_kind: Some(first_kind),
        route_text,
        route_detail: details.join("\n"),
        endpoint_copy,
        forward_count: count,
        forwards: parsed.forwards,
    }
}

/// Host name shown in routes: strips `user@` and parses `ssh://` URIs.
fn ssh_host(destination: &str) -> String {
    if let Some(rest) = destination.strip_prefix("ssh://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = if let Some(inner) = host_port.strip_prefix('[') {
            inner.split(']').next().unwrap_or("")
        } else {
            match host_port.rsplit_once(':') {
                Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
                _ => host_port,
            }
        };
        if !host.is_empty() {
            return host.to_string();
        }
        return destination.to_string();
    }
    match destination.split_once('@') {
        Some((_, host)) => host.to_string(),
        None => destination.to_string(),
    }
}

fn join_host_port(host: &str, port: u16) -> String {
    let host = host.trim_matches(['[', ']']);
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn is_loopback(host: &str) -> bool {
    if host.strip_suffix('.').unwrap_or(host).eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(IpAddr::V6(v6)) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

fn describe_forward(forward: &Forward, ssh_host: &str) -> (String, String, String) {
    let bind = if !forward.bind_address.is_empty() {
        forward.bind_address.as_str()
    } else if forward.raw_spec.starts_with(':') {
        "*"
    } else if forward.kind == ForwardKind::Dynamic {
        "127.0.0.1"
    } else {
        "localhost"
    };
    let endpoint = join_host_port(bind, forward.listen_port);
    if forward.kind == ForwardKind::Dynamic {
        return (
            format!("SOCKS5 {endpoint} · via {ssh_host}"),
            endpoint.clone(),
            format!("本机 SOCKS5 监听 {endpoint}"),
        );
    }
    let target = join_host_port(&forward.target_host, forward.target_port);
    if forward.kind == ForwardKind::Remote {
        let listener = if is_loopback(bind) {
            join_host_port(ssh_host, forward.listen_port)
        } else {
            format!("{ssh_host} 上的 {endpoint}")
        };
        let detail = format!("SSH 服务器监听 {endpoint} → 本机侧目标 {target}");
        return (format!("{listener} → {target}"), endpoint, detail);
    }
    let detail = format!("本机监听 {endpoint} → SSH 服务器侧目标 {target}");
    if is_loopback(&forward.target_host) {
        let route = format!("{endpoint} → {}", join_host_port(ssh_host, forward.target_port));
        return (route, endpoint, detail);
    }
    (format!("{endpoint} → {target} · via {ssh_host}"), endpoint, detail)
}
