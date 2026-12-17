package sshcmd

import (
	"slices"
	"strings"
	"testing"
)

func TestSummaryDistinguishesLocalhostOnEachSide(t *testing.T) {
	for _, sample := range []struct{ command, route, copy string }{
		{"ssh -L 8088:localhost:8088 z5", "localhost:8088 → z5:8088", "localhost:8088"},
		{"ssh -R 8088:localhost:3000 z5", "z5:8088 → localhost:3000", "localhost:8088"},
		{"ssh -L 8088:db.internal:5432 user@z5", "localhost:8088 → db.internal:5432 · via z5", "localhost:8088"},
		{"ssh -J jump -L [::1]:8088:[::1]:3000 user@z5", "[::1]:8088 → z5:3000", "[::1]:8088"},
		{"ssh -R 0.0.0.0:8088:db:3000 z5", "z5 上的 0.0.0.0:8088 → db:3000", "0.0.0.0:8088"},
		{"ssh -D 1080 z5", "SOCKS5 127.0.0.1:1080 · via z5", "127.0.0.1:1080"},
		{"ssh -L 8088:localhost:3000 -D 1080 z5", "localhost:8088 → z5:3000 等 2 项", "localhost:8088"},
	} {
		summary := Summarize(sample.command)
		if summary.RouteText != sample.route || summary.EndpointCopy != sample.copy || len(strings.Split(summary.RouteDetail, "\n")) != summary.ForwardCount+1 {
			t.Errorf("%s: route %q, endpoint %q", sample.command, summary.RouteText, summary.EndpointCopy)
		}
	}
}

func TestParseBasicForwards(t *testing.T) {
	cases := []struct {
		name     string
		cmd      string
		wantDest string
		wantKind ForwardKind
		wantPort int
	}{
		{
			name:     "local forward",
			cmd:      "ssh -N -L 8080:localhost:80 user@server",
			wantDest: "user@server",
			wantKind: ForwardLocal,
			wantPort: 8080,
		},
		{
			name:     "remote forward with bind and port",
			cmd:      "ssh -N -p 2222 -R 127.0.0.1:9000:localhost:3000 dev-box",
			wantDest: "dev-box",
			wantKind: ForwardRemote,
			wantPort: 9000,
		},
		{
			name:     "dynamic socks5 with windows identity path",
			cmd:      `ssh -i C:\Users\alice\.ssh\id_ed25519 -N -D 1080 my-proxy`,
			wantDest: "my-proxy",
			wantKind: ForwardDynamic,
			wantPort: 1080,
		},
		{
			name:     "ipv6 local forward",
			cmd:      "ssh -N -L [::1]:8443:[::1]:443 root@edge",
			wantDest: "root@edge",
			wantKind: ForwardLocal,
			wantPort: 8443,
		},
		{
			name:     "ssh.exe prefix with quoted path",
			cmd:      `ssh.exe -i "C:\My Keys\id_rsa" -L 5432:10.0.0.5:5432 db-jump`,
			wantDest: "db-jump",
			wantKind: ForwardLocal,
			wantPort: 5432,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			parsed, err := Parse(tc.cmd)
			if err != nil {
				t.Fatalf("Parse failed: %v", err)
			}
			if parsed.Destination != tc.wantDest {
				t.Fatalf("destination = %q, want %q", parsed.Destination, tc.wantDest)
			}
			if len(parsed.Forwards) != 1 {
				t.Fatalf("forwards len = %d, want 1", len(parsed.Forwards))
			}
			if parsed.Forwards[0].Kind != tc.wantKind || parsed.Forwards[0].ListenPort != tc.wantPort {
				t.Fatalf("forward = %+v", parsed.Forwards[0])
			}
		})
	}
}

func TestParseRejections(t *testing.T) {
	bad := []string{
		"",
		"plink -L 8080:localhost:80 user@host",
		"ssh user@host",
		"ssh -f -N -L 8080:localhost:80 user@host",
		"ssh -N -L 8080:localhost:80 user@host && echo hi",
		"ssh -N -L 8080:localhost:80 -L 8080:localhost:81 user@host",
		"ssh -N -L 70000:localhost:80 user@host",
		"ssh -N -L 8080:localhost:80 user@host ls -la",
		"ssh -N -L [::1:8080:localhost:80 user@host",
		`ssh -N -L "8080:localhost:80 user@host`,
	}
	for _, cmd := range bad {
		if _, err := Parse(cmd); err == nil {
			t.Errorf("expected error for %q, got nil", cmd)
		}
	}
}

func TestExecutionArgsAndLoginCheck(t *testing.T) {
	parsed, err := Parse(`ssh -i C:\Users\me\.ssh\key -p 2222 -L 8080:localhost:80 -o ServerAliveInterval=30 user@srv`)
	if err != nil {
		t.Fatalf("Parse error: %v", err)
	}
	args := parsed.ExecutionArgs()
	if !slices.Contains(args, "BatchMode=yes") || !slices.Contains(args, "LogLevel=DEBUG1") {
		t.Fatalf("missing required options in %v", args)
	}
	// User specified ServerAliveInterval=30, so fallback 10 should not be appended.
	if slices.Contains(args, "ServerAliveInterval=10") {
		t.Fatalf("fallback ServerAliveInterval=10 should not override user setting: %v", args)
	}
	if !slices.Contains(args, `C:\Users\me\.ssh\key`) {
		t.Fatalf("Windows backslash path corrupted: %v", args)
	}

	login := parsed.LoginCheckCommand()
	if strings.Contains(login, "-L") || strings.Contains(login, "8080") {
		t.Fatalf("login command should strip forwards: %s", login)
	}
	if !strings.Contains(login, "ClearAllForwardings=yes") || !strings.Contains(login, "-p 2222") {
		t.Fatalf("unexpected login command: %s", login)
	}
}

func TestSetupRoundTrip(t *testing.T) {
	setup := TunnelSetup{
		Kind:               ForwardLocal,
		Destination:        "ubuntu@10.0.1.20",
		SSHPort:            "2200",
		ListenPort:         "15432",
		TargetHost:         "127.0.0.1",
		TargetPort:         "5432",
		PreservedArguments: []string{"-i", `C:\Users\a\.ssh\id_ed25519`},
	}
	cmdStr, err := setup.ValidateAndBuild()
	if err != nil {
		t.Fatalf("ValidateAndBuild failed: %v", err)
	}
	back, msg, err := SetupFromCommand(cmdStr)
	if err != nil || msg != "" || back == nil {
		t.Fatalf("SetupFromCommand failed: back=%+v msg=%q err=%v", back, msg, err)
	}
	if back.Destination != setup.Destination || back.ListenPort != "15432" || back.SSHPort != "2200" {
		t.Fatalf("roundtrip mismatch: got %+v", back)
	}
}
