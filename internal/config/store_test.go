package config

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestStoreSaveAndLoad(t *testing.T) {
	dir := t.TempDir()
	store, err := NewStore(dir)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}

	in := []Tunnel{
		{ID: "1111", Name: "Prod DB", Command: "ssh -N -L 15432:localhost:5432 ops@prod", Enabled: true},
		{ID: "2222", Name: "", Command: "ssh -N -D 1080 jump", Enabled: false},
	}
	if err := store.SaveTunnels(in); err != nil {
		t.Fatalf("SaveTunnels: %v", err)
	}

	out, err := store.LoadTunnels()
	if err != nil {
		t.Fatalf("LoadTunnels: %v", err)
	}
	if len(out) != 2 || out[0].Name != "Prod DB" || out[1].DisplayName() != "jump" {
		t.Fatalf("unexpected loaded tunnels: %+v", out)
	}
}

func TestLegacyMigration(t *testing.T) {
	dir := t.TempDir()
	legacy := `[
	  {"kind":"divider"},
	  {"kind":"tunnel","tunnel":{
	    "id":"abc-1",
	    "name":"Legacy Web",
	    "host":"dev@example.com",
	    "port":2222,
	    "autoConnect":true,
	    "portMappings":[{"kind":"local","localPort":8080,"remoteHost":"127.0.0.1","remotePort":3000}]
	  }}
	]`
	if err := os.WriteFile(filepath.Join(dir, "tunnels.json"), []byte(legacy), 0o600); err != nil {
		t.Fatal(err)
	}

	store, err := NewStore(dir)
	if err != nil {
		t.Fatal(err)
	}
	tunnels, err := store.LoadTunnels()
	if err != nil {
		t.Fatalf("LoadTunnels legacy: %v", err)
	}
	if len(tunnels) != 1 {
		t.Fatalf("expected 1 migrated tunnel, got %d", len(tunnels))
	}
	if !strings.Contains(tunnels[0].Command, "-L 8080:127.0.0.1:3000") || !strings.Contains(tunnels[0].Command, "-p 2222") {
		t.Fatalf("unexpected migrated command: %s", tunnels[0].Command)
	}
	if _, err := os.Stat(filepath.Join(dir, "tunnels.before-command-ui.json")); err != nil {
		t.Fatalf("expected backup file: %v", err)
	}
}
