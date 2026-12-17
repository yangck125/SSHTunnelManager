package process

import (
	"strings"
	"testing"
)

func TestDiagnoseFailure(t *testing.T) {
	cases := []struct {
		tail []string
		want string
	}{
		{
			tail: []string{"[10:00:01] bind [127.0.0.1]:8080: Address already in use"},
			want: "端口已被占用",
		},
		{
			tail: []string{"[10:00:01] Warning: remote port forwarding failed for listen port 9000"},
			want: "服务器上的转发端口被占用",
		},
		{
			tail: []string{"[10:00:01] Permission denied (publickey)."},
			want: "SSH 认证失败",
		},
		{
			tail: []string{"[10:00:01] Host key verification failed."},
			want: "主机密钥",
		},
		{
			tail: []string{"[10:00:01] ssh: Could not resolve hostname bad.local: No such host is known"},
			want: "无法解析服务器地址",
		},
	}

	for _, tc := range cases {
		got := DiagnoseFailure(ProcessResult{ExitCode: 255, Tail: tc.tail})
		if !strings.Contains(got, tc.want) {
			t.Errorf("DiagnoseFailure(%v) = %q, want substring %q", tc.tail, got, tc.want)
		}
	}
}

func TestRegistryRoundTrip(t *testing.T) {
	reg, err := NewRegistry(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	id := ProcessIdentity{PID: 999999, CreationTime: 123456}
	if err := reg.Register(id); err != nil {
		t.Fatalf("Register: %v", err)
	}
	reg.Remove(id)
	if err := reg.Recover(); err != nil {
		t.Fatalf("Recover: %v", err)
	}
}
