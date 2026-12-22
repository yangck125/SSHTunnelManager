//! Parsing and validation of user-supplied `ssh` tunnel commands.

mod setup;
mod summary;

pub use setup::TunnelSetup;
pub use summary::{Summary, summarize};

use serde::{Serialize, Serializer};
use std::fmt;

/// Direction of an SSH port forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    Local,
    Remote,
    Dynamic,
}

impl ForwardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ForwardKind::Local => "local",
            ForwardKind::Remote => "remote",
            ForwardKind::Dynamic => "dynamic",
        }
    }
}

/// One parsed `-L`, `-R` or `-D` forwarding rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    pub kind: ForwardKind,
    /// Serialized as the rune code point (e.g. 76 for 'L') for wire compatibility.
    #[serde(serialize_with = "serialize_rune")]
    pub flag: char,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bind_address: String,
    pub listen_port: u16,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target_host: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub target_port: u16,
    pub raw_spec: String,
}

fn serialize_rune<S: Serializer>(c: &char, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u32(*c as u32)
}

fn is_zero(v: &u16) -> bool {
    *v == 0
}

/// A parsed SSH option argument such as `-p 2222` or `-N`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshOption {
    pub flag: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
}

impl SshOption {
    /// For `-o Key=Value` (or `Key Value`) returns the lowercased key and the value.
    pub fn configuration(&self) -> Option<(String, &str)> {
        if self.flag != "-o" {
            return None;
        }
        let raw = self.value.trim();
        if raw.is_empty() {
            return None;
        }
        let idx = raw.find(['=', ' ', '\t'])?;
        if idx == 0 {
            return None;
        }
        let key = raw[..idx].trim();
        let value = raw[idx + 1..].trim();
        if key.is_empty() || value.is_empty() {
            return None;
        }
        Some((key.to_lowercase(), value))
    }
}

/// A user-facing validation error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError(pub String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

pub(crate) fn cmd_err<T>(msg: impl Into<String>) -> Result<T, CommandError> {
    Err(CommandError(msg.into()))
}

/// The validated, structured representation of a tunnel's ssh command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCommand {
    pub destination: String,
    pub user_arguments: Vec<String>,
    pub options: Vec<SshOption>,
    pub forwards: Vec<Forward>,
    pub remote_count: usize,
}

/// Flags OpenSSH accepts without an argument.
const BOOL_FLAGS: &str = "1246AaCgKkNnTqxXvYy";
/// Flags that take an argument.
const VALUE_FLAGS: &str = "BbcDEeFIiJLlmOopQRSWw";
/// Flags rejected because the app manages foreground tunnels directly.
const FORBIDDEN_FLAGS: &str = "fMOSWGV";

const FORBIDDEN_OPTIONS: &[&str] = &[
    "forkafterauthentication",
    "controlmaster",
    "controlpath",
    "controlpersist",
    "remotecommand",
    "localcommand",
    "permitlocalcommand",
];

fn shell_operator_msg() -> String {
    tr!("请输入 SSH 命令本身，不要加 shell 运算符。", "Enter only the SSH command, without shell operators.")
}

fn unterminated_msg() -> String {
    tr!("命令中的引号或反斜杠没有结束。", "The command has an unclosed quote or a trailing backslash.")
}

fn must_start_with_ssh() -> String {
    tr!("命令必须以 ssh 开头。", "The command must start with ssh.")
}

/// Validates and parses a user-provided SSH command string.
pub fn parse(raw: &str) -> Result<SshCommand, CommandError> {
    if raw.contains('\0') {
        return cmd_err(tr!("命令不能包含空字符。", "The command cannot contain null characters."));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return cmd_err(must_start_with_ssh());
    }
    let tokens = tokenize(trimmed)?;
    let Some(head) = tokens.first() else {
        return cmd_err(must_start_with_ssh());
    };
    let head = head.to_lowercase();
    if head != "ssh" && head != "ssh.exe" {
        return cmd_err(must_start_with_ssh());
    }

    let mut destination = String::new();
    let mut options: Vec<SshOption> = Vec::new();
    let mut forwards: Vec<Forward> = Vec::new();
    let mut user_args: Vec<String> = Vec::new();
    let mut end_of_opts = false;

    let args = &tokens[1..];
    let mut i = 0;
    while i < args.len() {
        let tok = &args[i];

        if !end_of_opts && tok == "--" {
            end_of_opts = true;
            i += 1;
            continue;
        }

        if !end_of_opts && tok.starts_with('-') {
            if tok == "-" {
                return cmd_err(tr!("不支持单独的 -。", "A lone - is not supported."));
            }
            if tok.starts_with("--") {
                return cmd_err(tr!("不支持 SSH 参数 {tok}。", "SSH option {tok} is not supported."));
            }
            let cluster: Vec<char> = tok[1..].chars().collect();
            let mut j = 0;
            while j < cluster.len() {
                let ch = cluster[j];
                if FORBIDDEN_FLAGS.contains(ch) {
                    return cmd_err(tr!(
                        "不支持 SSH 参数 -{ch}：应用需要直接管理前台 SSH 隧道，不支持后台运行、远程命令或复用控制命令。",
                        "SSH option -{ch} is not supported: the app runs SSH tunnels in the foreground, so background mode, remote commands and connection sharing are not available."
                    ));
                }
                if BOOL_FLAGS.contains(ch) {
                    let flag = format!("-{ch}");
                    user_args.push(flag.clone());
                    options.push(SshOption { flag, value: String::new() });
                    j += 1;
                    continue;
                }
                if VALUE_FLAGS.contains(ch) {
                    let value: String = if j + 1 < cluster.len() {
                        cluster[j + 1..].iter().collect()
                    } else {
                        if i + 1 >= args.len() {
                            return cmd_err(tr!("-{ch} 缺少参数。", "-{ch} needs a value."));
                        }
                        i += 1;
                        args[i].clone()
                    };
                    if value.trim().is_empty() {
                        return cmd_err(tr!("-{ch} 的参数不能为空。", "The value of -{ch} cannot be empty."));
                    }
                    let opt = SshOption { flag: format!("-{ch}"), value };
                    validate_option(&opt, &mut forwards)?;
                    user_args.push(opt.flag.clone());
                    user_args.push(opt.value.clone());
                    options.push(opt);
                    break;
                }
                return cmd_err(tr!("不支持 SSH 参数 -{ch}。", "SSH option -{ch} is not supported."));
            }
            i += 1;
            continue;
        }

        if destination.is_empty() {
            destination = tok.clone();
        } else {
            return cmd_err(tr!(
                "只支持一个 SSH 目标；请移除远程命令或 shell 运算符。",
                "Only one SSH destination is supported. Remove any remote command or shell operators."
            ));
        }
        i += 1;
    }

    if destination.is_empty() {
        return cmd_err(tr!(
            "请填写 SSH 目标，例如 user@server 或 ~/.ssh/config 中的别名。",
            "Enter an SSH destination, such as user@server or an alias from ~/.ssh/config."
        ));
    }
    if forwards.is_empty() {
        return cmd_err(tr!(
            "请在命令中添加端口，例如 -L 8080:localhost:80 或 -D 1080。",
            "Add a port to forward, such as -L 8080:localhost:80 or -D 1080."
        ));
    }

    // Reject duplicate local listening ports (-L and -D).
    let mut seen_local: Vec<(String, u16)> = Vec::new();
    let mut remote_count = 0;
    for fw in &forwards {
        if fw.kind == ForwardKind::Remote {
            remote_count += 1;
            continue;
        }
        let mut bind = fw.bind_address.trim().to_lowercase();
        if bind.is_empty() || bind == "localhost" || bind == "127.0.0.1" {
            bind = "127.0.0.1".to_string();
        }
        let port = fw.listen_port;
        let clash = seen_local
            .iter()
            .any(|(b, p)| *p == port && (*b == bind || b == "*" || bind == "*"));
        if clash {
            return cmd_err(tr!("同一命令重复使用了本地端口。", "The command uses the same local port more than once."));
        }
        seen_local.push((bind, port));
    }

    Ok(SshCommand {
        destination,
        user_arguments: user_args,
        options,
        forwards,
        remote_count,
    })
}

fn validate_option(opt: &SshOption, forwards: &mut Vec<Forward>) -> Result<(), CommandError> {
    match opt.flag.as_str() {
        "-p" => {
            parse_port(&opt.value)?;
        }
        "-L" => forwards.push(parse_forward_spec('L', &opt.value)?),
        "-R" => forwards.push(parse_forward_spec('R', &opt.value)?),
        "-D" => forwards.push(parse_forward_spec('D', &opt.value)?),
        "-o" => {
            let Some((key, value)) = opt.configuration() else {
                return cmd_err(tr!(
                    "-o 需要选项名和取值，例如 -o AddressFamily=inet。",
                    "-o needs a name and a value, such as -o AddressFamily=inet."
                ));
            };
            if FORBIDDEN_OPTIONS.contains(&key.as_str()) {
                return cmd_err(tr!(
                    "不支持 -o {key}：应用需要直接管理前台 SSH 隧道，不支持后台运行、远程命令或复用控制命令。",
                    "-o {key} is not supported: the app runs SSH tunnels in the foreground, so background mode, remote commands and connection sharing are not available."
                ));
            }
            match key.as_str() {
                "localforward" => {
                    forwards.push(parse_forward_spec('L', &normalize_config_forward_spec(value))?)
                }
                "remoteforward" => {
                    forwards.push(parse_forward_spec('R', &normalize_config_forward_spec(value))?)
                }
                "dynamicforward" => forwards.push(parse_forward_spec('D', value.trim())?),
                "port" => {
                    parse_port(value)?;
                }
                _ => {}
            }
        }
        _ => {}
    }
    Ok(())
}

/// Converts `-o LocalForward=8080 localhost:80` into `8080:localhost:80`.
fn normalize_config_forward_spec(v: &str) -> String {
    let fields: Vec<&str> = v.split_whitespace().collect();
    if fields.len() == 2 {
        format!("{}:{}", fields[0], fields[1])
    } else {
        v.trim().to_string()
    }
}

/// Parses a `-L`, `-R` or `-D` argument.
pub fn parse_forward_spec(flag: char, spec: &str) -> Result<Forward, CommandError> {
    let spec = spec.trim();
    if spec.is_empty() {
        return cmd_err(tr!("-{flag} 的参数不能为空。", "The value of -{flag} cannot be empty."));
    }
    let parts = split_forward_spec(spec)?;

    if flag == 'D' {
        let (bind, port) = match parts.as_slice() {
            [port] => (String::new(), parse_port(port)?),
            [bind, port] => (bind.clone(), parse_port(port)?),
            _ => return cmd_err(tr!(
                "请使用 TCP 端口格式：[绑定地址:]端口。",
                "Use the TCP port format [bind_address:]port."
            )),
        };
        return Ok(Forward {
            kind: ForwardKind::Dynamic,
            flag: 'D',
            bind_address: bind,
            listen_port: port,
            target_host: String::new(),
            target_port: 0,
            raw_spec: spec.to_string(),
        });
    }

    let kind = if flag == 'R' { ForwardKind::Remote } else { ForwardKind::Local };
    let (bind, listen, host, target) = match parts.as_slice() {
        [l, h, t] => ("", l.as_str(), h.as_str(), t.as_str()),
        [b, l, h, t] => (b.as_str(), l.as_str(), h.as_str(), t.as_str()),
        _ => return cmd_err(tr!(
            "请使用 TCP 端口格式：[绑定地址:]端口:目标主机:目标端口。",
            "Use the TCP port format [bind_address:]port:host:hostport."
        )),
    };
    let listen_port = parse_port(listen)?;
    let target_host = host.trim();
    if target_host.is_empty() {
        return cmd_err(tr!("转发目标主机不能为空。", "The target host cannot be empty."));
    }
    let target_port = parse_port(target)?;
    Ok(Forward {
        kind,
        flag,
        bind_address: bind.to_string(),
        listen_port,
        target_host: target_host.to_string(),
        target_port,
        raw_spec: spec.to_string(),
    })
}

/// Splits a forward spec on colons, keeping bracketed IPv6 addresses like `[::1]` intact.
fn split_forward_spec(spec: &str) -> Result<Vec<String>, CommandError> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_bracket = false;
    for ch in spec.chars() {
        match ch {
            '[' => {
                if in_bracket {
                    return cmd_err(tr!("IPv6 地址格式无效。", "Invalid IPv6 address."));
                }
                in_bracket = true;
                cur.push(ch);
            }
            ']' => {
                if !in_bracket {
                    return cmd_err(tr!("IPv6 地址缺少左方括号。", "The IPv6 address is missing its opening bracket."));
                }
                in_bracket = false;
                cur.push(ch);
            }
            ':' if !in_bracket => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    if in_bracket {
        return cmd_err(tr!("IPv6 地址缺少右方括号。", "The IPv6 address is missing its closing bracket."));
    }
    parts.push(cur);
    Ok(parts)
}

pub(crate) fn parse_port(s: &str) -> Result<u16, CommandError> {
    let s = s.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return cmd_err(tr!("无法识别端口：{s}", "Not a valid port: {s}"));
    }
    match s.parse::<u32>() {
        Ok(p) if (1..=65535).contains(&p) => Ok(p as u16),
        _ => cmd_err(tr!("端口必须在 1–65535 之间：{s}", "Ports must be between 1 and 65535: {s}")),
    }
}

/// Splits an SSH command into shell-like tokens, rejecting shell operators and
/// preserving Windows paths such as `C:\Users\name\.ssh\id_ed25519`.
pub fn tokenize(input: &str) -> Result<Vec<String>, CommandError> {
    let runes: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;

    let mut i = 0;
    while i < runes.len() {
        let ch = runes[i];

        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            i += 1;
            continue;
        }

        if in_double {
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '\\' {
                let Some(&next) = runes.get(i + 1) else {
                    return cmd_err(unterminated_msg());
                };
                // Only unescape a quote, or a backslash right before a quote, so paths stay intact.
                if next == '"' {
                    cur.push('"');
                    i += 2;
                    continue;
                }
                if next == '\\' && runes.get(i + 2) == Some(&'"') {
                    cur.push('\\');
                    i += 2;
                    continue;
                }
                cur.push('\\');
                i += 1;
                continue;
            }
            cur.push(ch);
            i += 1;
            continue;
        }

        match ch {
            '|' | ';' | '&' | '>' | '<' | '`' | '\n' | '\r' => return cmd_err(shell_operator_msg()),
            '$' if runes.get(i + 1) == Some(&'(') => return cmd_err(shell_operator_msg()),
            _ => {}
        }

        if ch.is_whitespace() {
            if has_token {
                tokens.push(std::mem::take(&mut cur));
                has_token = false;
            }
            i += 1;
            continue;
        }

        has_token = true;
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => {
                let Some(&next) = runes.get(i + 1) else {
                    return cmd_err(unterminated_msg());
                };
                // Escaped whitespace or quote drops the backslash; otherwise keep the path separator.
                if next.is_whitespace() || next == '"' || next == '\'' {
                    cur.push(next);
                    i += 1;
                } else {
                    cur.push(ch);
                }
            }
            _ => cur.push(ch),
        }
        i += 1;
    }

    if in_single || in_double {
        return cmd_err(unterminated_msg());
    }
    if has_token {
        tokens.push(cur);
    }
    Ok(tokens)
}

impl SshCommand {
    /// The exact argument list passed to ssh so tunnels run non-interactively
    /// in the foreground with deterministic readiness logs.
    pub fn execution_args(&self) -> Vec<String> {
        let mut has_interval = false;
        let mut has_count_max = false;
        let mut has_connect_timeout = false;
        let mut has_no_cmd = false;
        for opt in &self.options {
            if opt.flag == "-N" {
                has_no_cmd = true;
            }
            if let Some((key, _)) = opt.configuration() {
                match key.as_str() {
                    "serveraliveinterval" => has_interval = true,
                    "serveralivecountmax" => has_count_max = true,
                    "connecttimeout" => has_connect_timeout = true,
                    _ => {}
                }
            }
        }

        // OpenSSH uses first-match semantics for -o, so lifecycle guards come first.
        const GUARDS: &[&str] = &[
            "BatchMode=yes",
            "RequestTTY=no",
            "ForkAfterAuthentication=no",
            "SessionType=none",
            "RemoteCommand=none",
            "ControlMaster=no",
            "ControlPath=none",
            "ControlPersist=no",
            "ExitOnForwardFailure=yes",
            "ClearAllForwardings=no",
            "ConnectionAttempts=1",
            "PermitLocalCommand=no",
            "LogLevel=DEBUG1",
        ];
        let mut args: Vec<String> = Vec::with_capacity(GUARDS.len() * 2 + self.user_arguments.len() + 10);
        for guard in GUARDS {
            args.push("-o".into());
            args.push((*guard).into());
        }
        if !has_no_cmd {
            args.push("-N".into());
        }
        // User arguments come next so their keepalive/timeout values win over our fallbacks.
        args.extend(self.user_arguments.iter().cloned());
        if !has_interval {
            args.extend(["-o".into(), "ServerAliveInterval=10".into()]);
        }
        if !has_count_max {
            args.extend(["-o".into(), "ServerAliveCountMax=3".into()]);
        }
        if !has_connect_timeout {
            args.extend(["-o".into(), "ConnectTimeout=10".into()]);
        }
        args.push("--".into());
        args.push(self.destination.clone());
        args
    }

    /// An interactive login test command without port forwards, so users can check
    /// reachability, confirm host keys or test keys while tunnels keep running.
    pub fn login_check_command(&self) -> String {
        let mut parts: Vec<String> = [
            "ssh",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "SessionType=default",
            "-o",
            "BatchMode=no",
            "-o",
            "RequestTTY=auto",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        for opt in &self.options {
            match opt.flag.as_str() {
                "-L" | "-R" | "-D" | "-N" | "-T" | "-n" => continue,
                "-o" => {
                    if let Some((key, _)) = opt.configuration() {
                        if matches!(
                            key.as_str(),
                            "localforward"
                                | "remoteforward"
                                | "dynamicforward"
                                | "clearallforwardings"
                                | "sessiontype"
                                | "batchmode"
                                | "requesttty"
                                | "exitonforwardfailure"
                        ) {
                            continue;
                        }
                    }
                    parts.push("-o".into());
                    parts.push(quote_arg(&opt.value));
                }
                _ => {
                    parts.push(opt.flag.clone());
                    if !opt.value.is_empty() {
                        parts.push(quote_arg(&opt.value));
                    }
                }
            }
        }
        parts.push(quote_arg(&self.destination));
        parts.join(" ")
    }
}

/// Quotes an argument when it contains spaces or special characters.
pub fn quote_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".into();
    }
    let safe = arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_./:@%+=,-\\".contains(c));
    if safe {
        arg.to_string()
    } else {
        format!("\"{}\"", arg.replace('"', "\\\""))
    }
}

#[cfg(test)]
mod tests;
