use super::*;

#[test]
fn summary_distinguishes_localhost_on_each_side() {
    let samples = [
        ("ssh -L 8088:localhost:8088 z5", "localhost:8088 → z5:8088", "localhost:8088"),
        ("ssh -R 8088:localhost:3000 z5", "z5:8088 → localhost:3000", "localhost:8088"),
        ("ssh -L 8088:db.internal:5432 user@z5", "localhost:8088 → db.internal:5432 · via z5", "localhost:8088"),
        ("ssh -J jump -L [::1]:8088:[::1]:3000 user@z5", "[::1]:8088 → z5:3000", "[::1]:8088"),
        ("ssh -R 0.0.0.0:8088:db:3000 z5", "z5 上的 0.0.0.0:8088 → db:3000", "0.0.0.0:8088"),
        ("ssh -D 1080 z5", "SOCKS5 127.0.0.1:1080 · via z5", "127.0.0.1:1080"),
        ("ssh -L 8088:localhost:3000 -D 1080 z5", "localhost:8088 → z5:3000 等 2 项", "localhost:8088"),
        ("ssh -D 1080 ssh://me@[fe80::2]:2200", "SOCKS5 127.0.0.1:1080 · via fe80::2", "127.0.0.1:1080"),
    ];
    for (command, route, copy) in samples {
        let s = summarize(command);
        assert_eq!(s.route_text, route, "{command}");
        assert_eq!(s.endpoint_copy, copy, "{command}");
        assert_eq!(s.route_detail.split('\n').count(), s.forward_count + 1, "{command}");
    }
}

#[test]
fn parse_basic_forwards() {
    let cases = [
        ("ssh -N -L 8080:localhost:80 user@server", "user@server", ForwardKind::Local, 8080),
        ("ssh -N -p 2222 -R 127.0.0.1:9000:localhost:3000 dev-box", "dev-box", ForwardKind::Remote, 9000),
        (r"ssh -i C:\Users\alice\.ssh\id_ed25519 -N -D 1080 my-proxy", "my-proxy", ForwardKind::Dynamic, 1080),
        ("ssh -N -L [::1]:8443:[::1]:443 root@edge", "root@edge", ForwardKind::Local, 8443),
        (r#"ssh.exe -i "C:\My Keys\id_rsa" -L 5432:10.0.0.5:5432 db-jump"#, "db-jump", ForwardKind::Local, 5432),
        (r#"ssh -NL8080:localhost:80 -o "LocalForward=9090 localhost:90" x"#, "x", ForwardKind::Local, 8080),
    ];
    for (cmd, dest, kind, port) in cases {
        let parsed = parse(cmd).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        assert_eq!(parsed.destination, dest);
        assert_eq!(parsed.forwards[0].kind, kind);
        assert_eq!(parsed.forwards[0].listen_port, port);
    }
    let cfg = parse(r#"ssh -NL8080:localhost:80 -o "LocalForward=9090 localhost:90" x"#).unwrap();
    assert_eq!(cfg.forwards[1].raw_spec, "9090:localhost:90");
    let quoted = parse(r#"ssh.exe -i "C:\My Keys\id_rsa" -L 5432:10.0.0.5:5432 db-jump"#).unwrap();
    assert_eq!(quoted.options[0].value, r"C:\My Keys\id_rsa");
}

#[test]
fn parse_rejections() {
    let bad = [
        "",
        "plink -L 8080:localhost:80 user@host",
        "ssh user@host",
        "ssh -f -N -L 8080:localhost:80 user@host",
        "ssh -N -L 8080:localhost:80 user@host && echo hi",
        "ssh -N -L 8080:localhost:80 -L 8080:localhost:81 user@host",
        "ssh -N -L 8080:localhost:80 -D *:8080 user@host",
        "ssh -N -L 70000:localhost:80 user@host",
        "ssh -N -L 8080:localhost:80 user@host ls -la",
        "ssh -N -L [::1:8080:localhost:80 user@host",
        "ssh -N -L \"8080:localhost:80 user@host",
        "ssh -N -L 8080:localhost:80 -o ControlMaster=auto h",
        "ssh -N -D $(echo 1) h",
        "ssh -N -D 1080 --verbose h",
    ];
    for cmd in bad {
        assert!(parse(cmd).is_err(), "expected error for {cmd:?}");
    }
}

#[test]
fn execution_args_and_login_check() {
    let parsed = parse(r"ssh -i C:\Users\me\.ssh\key -p 2222 -L 8080:localhost:80 -o ServerAliveInterval=30 user@srv").unwrap();
    let args = parsed.execution_args();
    assert!(args.iter().any(|a| a == "BatchMode=yes"));
    assert!(args.iter().any(|a| a == "LogLevel=DEBUG1"));
    assert!(!args.iter().any(|a| a == "ServerAliveInterval=10"));
    assert!(args.iter().any(|a| a == r"C:\Users\me\.ssh\key"));
    assert_eq!(&args[args.len() - 2..], ["--", "user@srv"]);

    let login = parsed.login_check_command();
    assert!(!login.contains("-L") && !login.contains("8080"), "{login}");
    assert!(login.contains("ClearAllForwardings=yes") && login.contains("-p 2222"), "{login}");
}

#[test]
fn setup_round_trip() {
    let setup = TunnelSetup {
        kind: "local".into(),
        destination: "ubuntu@10.0.1.20".into(),
        ssh_port: "2200".into(),
        listen_port: "15432".into(),
        target_host: "127.0.0.1".into(),
        target_port: "5432".into(),
        preserved_arguments: vec!["-i".into(), r"C:\Users\a\.ssh\id_ed25519".into()],
        ..Default::default()
    };
    let cmd = setup.validate_and_build().unwrap();
    assert_eq!(cmd, r"ssh -N -p 2200 -L 15432:127.0.0.1:5432 -i C:\Users\a\.ssh\id_ed25519 ubuntu@10.0.1.20");
    let (back, msg) = TunnelSetup::from_command(&cmd).unwrap();
    let back = back.expect("simple mode");
    assert!(msg.is_empty());
    assert_eq!(back.destination, setup.destination);
    assert_eq!(back.listen_port, "15432");
    assert_eq!(back.ssh_port, "2200");
    assert_eq!(back.preserved_arguments, setup.preserved_arguments);

    let (none, msg) = TunnelSetup::from_command("ssh -L 1:a:2 -D 3 h").unwrap();
    assert!(none.is_none() && msg.contains("多个转发"));
}

#[test]
fn setup_validation_messages() {
    let mut s = TunnelSetup { kind: "local".into(), destination: "h".into(), listen_port: "80".into(), target_port: "80".into(), ..Default::default() };
    s.target_host = "db:5432".into();
    assert!(s.validate_and_build().unwrap_err().0.contains("端口栏"));
    s.target_host = "fe80::1".into();
    assert_eq!(s.validate_and_build().unwrap(), "ssh -N -L 80:[fe80::1]:80 h");
    s.kind = "bogus".into();
    assert_eq!(s.validate_and_build().unwrap_err().0, "请选择有效的隧道类型。");
}

#[test]
fn forward_json_shape_matches_previous_api() {
    let parsed = parse("ssh -L 8080:db:5432 h").unwrap();
    let json = serde_json::to_value(&parsed.forwards[0]).unwrap();
    assert_eq!(json, serde_json::json!({"kind":"local","flag":76,"listenPort":8080,"targetHost":"db","targetPort":5432,"rawSpec":"8080:db:5432"}));
    let invalid = serde_json::to_value(summarize("nope")).unwrap();
    assert_eq!(invalid, serde_json::json!({"valid":false,"error":"命令必须以 ssh 开头。","forwardCount":0}));
}
