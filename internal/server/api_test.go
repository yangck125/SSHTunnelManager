package server

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/url"
	"testing"
	"testing/fstest"

	"sshtunnelmanager/internal/config"
	"sshtunnelmanager/internal/manager"
)

func TestLocalServerAuthAndCRUD(t *testing.T) {
	store, err := config.NewStore(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	mgr, err := manager.New(store, "2.2.0-test")
	if err != nil {
		t.Fatal(err)
	}
	if err := mgr.Start(); err != nil {
		t.Fatal(err)
	}
	defer mgr.Shutdown()

	fakeWeb := fstest.MapFS{
		"index.html": {Data: []byte("<html>ok</html>")},
	}
	srv, err := Start(mgr, fakeWeb, Hooks{})
	if err != nil {
		t.Fatal(err)
	}
	defer srv.Close()

	u, err := url.Parse(srv.URL())
	if err != nil {
		t.Fatal(err)
	}
	token := u.Query().Get("token")
	base := "http://" + u.Host

	// Unauthorized request must fail
	resp, err := http.Get(base + "/api/state")
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("expected 401 without token, got %d", resp.StatusCode)
	}

	// Create tunnel with token
	body := bytes.NewBufferString(`{"name":"Test API","command":"ssh -N -L 8081:localhost:80 user@demo","enabled":false}`)
	req, _ := http.NewRequest(http.MethodPost, base+"/api/tunnels", body)
	req.Header.Set("X-Session-Token", token)
	req.Header.Set("Content-Type", "application/json")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("create tunnel failed: %d", resp.StatusCode)
	}

	var created struct {
		ID    string           `json:"id"`
		State manager.Snapshot `json:"state"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&created); err != nil {
		t.Fatal(err)
	}
	if created.ID == "" || len(created.State.Tunnels) != 1 {
		t.Fatalf("unexpected create response: %+v", created)
	}
	secondID, err := mgr.Save("ssh -N -D 1080 user@demo", "Proxy", "", nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, move := range []struct {
		after bool
		first string
	}{{true, secondID}, {false, created.ID}} {
		payload, err := json.Marshal(map[string]any{"targetId": secondID, "after": move.after})
		if err != nil {
			t.Fatal(err)
		}
		request, err := http.NewRequest(http.MethodPost, base+"/api/tunnels/"+created.ID+"/move", bytes.NewReader(payload))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("X-Session-Token", token)
		response, err := http.DefaultClient.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		response.Body.Close()
		stored, err := store.LoadTunnels()
		if err != nil || response.StatusCode != http.StatusOK || len(stored) != 2 || stored[0].ID != move.first || mgr.Snapshot().Tunnels[0].ID != move.first {
			t.Fatalf("move after=%v: status=%d stored=%v err=%v", move.after, response.StatusCode, stored, err)
		}
	}

	// Build command endpoint
	bReq, _ := http.NewRequest(http.MethodPost, base+"/api/command/build", bytes.NewBufferString(`{"kind":"dynamic","destination":"proxy-box","listenPort":"1080"}`))
	bReq.Header.Set("X-Session-Token", token)
	bReq.Header.Set("Content-Type", "application/json")
	bResp, err := http.DefaultClient.Do(bReq)
	if err != nil {
		t.Fatal(err)
	}
	defer bResp.Body.Close()
	var built struct {
		Valid   bool   `json:"valid"`
		Command string `json:"command"`
	}
	_ = json.NewDecoder(bResp.Body).Decode(&built)
	if !built.Valid || built.Command != "ssh -N -D 1080 proxy-box" {
		t.Fatalf("unexpected build result: %+v", built)
	}
}
