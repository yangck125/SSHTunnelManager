use super::{CommandError, ForwardKind, cmd_err, parse, parse_port, quote_arg};
use serde::{Deserialize, Serialize};

/// Simple-mode form state that converts to and from an ssh command.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TunnelSetup {
    /// "local", "remote" or "dynamic" (kept as text so invalid input gets a friendly error).
    pub kind: String,
    pub destination: String,
    pub ssh_port: String,
    pub listen_port: String,
    pub target_host: String,
    pub target_port: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bind_address: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preserved_arguments: Vec<String>,
}

impl TunnelSetup {
    /// Represents an existing command in simple mode. Returns `Ok((None, reason))` when the
    /// command needs manual mode (multiple forwards, custom bind address, ...).
    pub fn from_command(raw: &str) -> Result<(Option<TunnelSetup>, String), CommandError> {
        let parsed = parse(raw)?;
        let manual = |msg: String| Ok((None, msg));

        if parsed.forwards.len() != 1 {
            return manual(tr!(
                "这条命令包含多个转发，请在手动命令中编辑。",
                "This command has several forwards. Edit it in the Command tab."
            ));
        }
        let fw = &parsed.forwards[0];
        if !fw.bind_address.is_empty() && fw.bind_address != "127.0.0.1" && fw.bind_address != "localhost" {
            return manual(tr!(
                "这条命令指定了监听地址，请在手动命令中编辑。",
                "This command sets a listen address. Edit it in the Command tab."
            ));
        }

        let mut ssh_port = String::new();
        let mut port_options = 0;
        let mut preserved = Vec::new();
        for opt in &parsed.options {
            match opt.flag.as_str() {
                "-L" | "-R" | "-D" | "-N" => continue,
                "-p" => {
                    port_options += 1;
                    ssh_port = opt.value.clone();
                }
                "-o" => {
                    if let Some((key, value)) = opt.configuration() {
                        match key.as_str() {
                            "localforward" | "remoteforward" | "dynamicforward" => {
                                return manual(tr!(
                                    "这种转发需要在手动命令中编辑。",
                                    "This kind of forward can only be edited in the Command tab."
                                ));
                            }
                            "port" => {
                                port_options += 1;
                                ssh_port = value.to_string();
                                continue;
                            }
                            _ => {}
                        }
                    }
                    preserved.push("-o".to_string());
                    preserved.push(opt.value.clone());
                }
                _ => {
                    preserved.push(opt.flag.clone());
                    if !opt.value.is_empty() {
                        preserved.push(opt.value.clone());
                    }
                }
            }
        }
        if port_options > 1 {
            return manual(tr!(
                "这条命令有多个 SSH 端口选项，请在手动命令中编辑。",
                "This command sets the SSH port more than once. Edit it in the Command tab."
            ));
        }

        let mut setup = TunnelSetup {
            kind: fw.kind.as_str().to_string(),
            destination: parsed.destination.clone(),
            ssh_port,
            listen_port: fw.listen_port.to_string(),
            target_host: fw.target_host.clone(),
            target_port: String::new(),
            bind_address: fw.bind_address.clone(),
            preserved_arguments: preserved,
        };
        if fw.target_port > 0 {
            setup.target_port = fw.target_port.to_string();
        }
        if fw.kind != ForwardKind::Dynamic && setup.target_host.is_empty() {
            setup.target_host = "localhost".into();
        }
        Ok((Some(setup), String::new()))
    }

    /// Validates the form and generates the canonical ssh command.
    pub fn validate_and_build(&self) -> Result<String, CommandError> {
        let dest = self.destination.trim();
        if dest.is_empty() {
            return cmd_err(tr!(
                "填写 SSH 目标，例如 user@server，或 SSH 配置中的别名。",
                "Enter an SSH destination, such as user@server or an alias from your SSH config."
            ));
        }
        if dest.contains([' ', '\t', '\r', '\n', ';', '|', '&', '>', '<', '`']) {
            return cmd_err(tr!(
                "SSH 目标不能包含空格或 shell 运算符。",
                "The SSH destination cannot contain spaces or shell operators."
            ));
        }
        let ssh_port = self.ssh_port.trim();
        if !ssh_port.is_empty() && parse_port(ssh_port).is_err() {
            return cmd_err(tr!(
                "SSH 端口需要填写 1–65535 之间的数字。",
                "The SSH port must be a number between 1 and 65535."
            ));
        }
        let Ok(listen_port) = parse_port(&self.listen_port) else {
            return cmd_err(tr!("需要填写 1–65535 之间的数字。", "Enter a port number between 1 and 65535."));
        };

        let bind = &self.bind_address;
        let (flag, spec) = match self.kind.as_str() {
            "local" | "remote" => {
                let host = validate_service_host(&self.target_host)?;
                let Ok(target_port) = parse_port(&self.target_port) else {
                    return cmd_err(tr!(
                        "服务端口需要填写 1–65535 之间的数字。",
                        "The service port must be a number between 1 and 65535."
                    ));
                };
                let flag = if self.kind == "local" { "-L" } else { "-R" };
                let spec = if bind.is_empty() {
                    format!("{listen_port}:{host}:{target_port}")
                } else {
                    format!("{bind}:{listen_port}:{host}:{target_port}")
                };
                (flag, spec)
            }
            "dynamic" => {
                let spec = if bind.is_empty() {
                    listen_port.to_string()
                } else {
                    format!("{bind}:{listen_port}")
                };
                ("-D", spec)
            }
            _ => return cmd_err(tr!("请选择有效的隧道类型。", "Choose a valid tunnel type.")),
        };

        let mut parts: Vec<String> = vec!["ssh".into(), "-N".into()];
        if !ssh_port.is_empty() {
            parts.push("-p".into());
            parts.push(ssh_port.into());
        }
        parts.push(flag.into());
        parts.push(spec);
        parts.extend(self.preserved_arguments.iter().map(|a| quote_arg(a)));
        parts.push(quote_arg(dest));

        let command = parts.join(" ");
        parse(&command)?;
        Ok(command)
    }
}

fn validate_service_host(raw: &str) -> Result<String, CommandError> {
    let host = raw.trim();
    if host.is_empty() {
        return cmd_err(tr!("请填写完整的服务地址。", "Enter the service address."));
    }
    if host.contains("://") || host.contains(['/', '?', ' ']) {
        return cmd_err(tr!(
            "服务地址只填主机名或 IP，例如 localhost，不要填网址或端口。",
            "Enter only a host name or IP as the service address, such as localhost, without a URL or port."
        ));
    }
    let port_hint =
        || tr!(
            "服务端口请填在端口栏；IPv6 地址需填写完整。",
            "Enter the port in its own field. IPv6 addresses must be complete."
        );
    if host.starts_with('[') {
        if !host.ends_with(']') || host.len() < 3 {
            return cmd_err(port_hint());
        }
        return Ok(host.to_string());
    }
    match host.matches(':').count() {
        0 => Ok(host.to_string()),
        1 => cmd_err(port_hint()),
        _ => Ok(format!("[{host}]")),
    }
}
