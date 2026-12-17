package server

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"io/fs"
	"net"
	"net/http"
	"strings"
	"sync"

	"sshtunnelmanager/internal/config"
	"sshtunnelmanager/internal/manager"
	"sshtunnelmanager/internal/process"
	"sshtunnelmanager/internal/sshcmd"
)

// Hooks lets the native Windows shell react to UI-driven events (theme sync, quit, etc.).
type Hooks struct {
	OnThemeChanged func(theme string)
	OnQuitRequest  func()
}

// LocalServer serves the embedded Apple-styled web UI and token-authenticated JSON/SSE API
// strictly over 127.0.0.1.
type LocalServer struct {
	mgr       *manager.TunnelManager
	hooks     Hooks
	token     string
	listener  net.Listener
	httpSrv   *http.Server
	url       string
	webFS     fs.FS
	sseMu     sync.Mutex
	sseChans  map[chan []byte]struct{}
	unsubMgr  func()
}

// Start binds an ephemeral localhost port and serves both UI assets and API endpoints.
func Start(mgr *manager.TunnelManager, webFS fs.FS, hooks Hooks) (*LocalServer, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}

	var tb [24]byte
	_, _ = rand.Read(tb[:])
	token := hex.EncodeToString(tb[:])

	s := &LocalServer{
		mgr:      mgr,
		hooks:    hooks,
		token:    token,
		listener: ln,
		url:      fmt.Sprintf("http://%s/?token=%s", ln.Addr().String(), token),
		webFS:    webFS,
		sseChans: make(map[chan []byte]struct{}),
	}

	s.unsubMgr = mgr.Subscribe(func(snap manager.Snapshot) {
		payload, err := json.Marshal(snap)
		if err != nil {
			return
		}
		s.sseMu.Lock()
		for ch := range s.sseChans {
			select {
			case ch <- payload:
			default:
			}
		}
		s.sseMu.Unlock()
	})

	mux := http.NewServeMux()
	mux.HandleFunc("/api/state", s.auth(s.handleState))
	mux.HandleFunc("/api/events", s.auth(s.handleEvents))
	mux.HandleFunc("/api/tunnels", s.auth(s.handleTunnels))
	mux.HandleFunc("/api/tunnels/connect-all", s.auth(s.handleConnectAll))
	mux.HandleFunc("/api/tunnels/disconnect-all", s.auth(s.handleDisconnectAll))
	mux.HandleFunc("/api/tunnels/import", s.auth(s.handleImport))
	mux.HandleFunc("/api/tunnels/export", s.auth(s.handleExport))
	mux.HandleFunc("/api/tunnels/", s.auth(s.handleTunnelByID))
	mux.HandleFunc("/api/command/parse", s.auth(s.handleParseCommand))
	mux.HandleFunc("/api/command/build", s.auth(s.handleBuildCommand))
	mux.HandleFunc("/api/terminal/login", s.auth(s.handleOpenTerminal))
	mux.HandleFunc("/api/settings", s.auth(s.handleSettings))
	mux.HandleFunc("/api/app/quit", s.auth(s.handleQuit))
	mux.Handle("/", http.FileServer(http.FS(webFS)))

	s.httpSrv = &http.Server{Handler: mux}
	go func() {
		_ = s.httpSrv.Serve(ln)
	}()

	return s, nil
}

// URL returns the authenticated localhost entry URL for WebView2 or preview browser.
func (s *LocalServer) URL() string {
	return s.url
}

// Close shuts down the local HTTP server and unsubscribes from manager events.
func (s *LocalServer) Close() {
	if s.unsubMgr != nil {
		s.unsubMgr()
	}
	if s.httpSrv != nil {
		_ = s.httpSrv.Close()
	}
}

func (s *LocalServer) auth(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		tok := r.Header.Get("X-Session-Token")
		if tok == "" {
			tok = r.URL.Query().Get("token")
		}
		if tok != s.token {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "unauthorized"})
			return
		}
		next(w, r)
	}
}

func (s *LocalServer) handleState(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	writeJSON(w, http.StatusOK, s.mgr.Snapshot())
}

func (s *LocalServer) handleEvents(w http.ResponseWriter, r *http.Request) {
	flusher, ok := w.(http.Flusher)
	if !ok {
		w.WriteHeader(http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("Connection", "keep-alive")

	ch := make(chan []byte, 16)
	s.sseMu.Lock()
	s.sseChans[ch] = struct{}{}
	s.sseMu.Unlock()
	defer func() {
		s.sseMu.Lock()
		delete(s.sseChans, ch)
		s.sseMu.Unlock()
	}()

	// Send initial snapshot immediately.
	if initData, err := json.Marshal(s.mgr.Snapshot()); err == nil {
		_, _ = fmt.Fprintf(w, "data: %s\n\n", initData)
		flusher.Flush()
	}

	ctx := r.Context()
	for {
		select {
		case <-ctx.Done():
			return
		case payload := <-ch:
			_, _ = fmt.Fprintf(w, "data: %s\n\n", payload)
			flusher.Flush()
		}
	}
}

func (s *LocalServer) handleTunnels(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	var req struct {
		Name    string `json:"name"`
		Command string `json:"command"`
		Enabled *bool  `json:"enabled"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
		return
	}
	id, err := s.mgr.Save(req.Command, req.Name, "", req.Enabled)
	if err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"id": id, "state": s.mgr.Snapshot()})
}

func (s *LocalServer) handleTunnelByID(w http.ResponseWriter, r *http.Request) {
	rest := strings.TrimPrefix(r.URL.Path, "/api/tunnels/")
	parts := strings.Split(strings.Trim(rest, "/"), "/")
	if len(parts) == 0 || parts[0] == "" {
		w.WriteHeader(http.StatusNotFound)
		return
	}
	id := parts[0]

	if len(parts) == 1 {
		switch r.Method {
		case http.MethodPut:
			var req struct {
				Name    string `json:"name"`
				Command string `json:"command"`
				Enabled *bool  `json:"enabled"`
			}
			if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
				writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
				return
			}
			_, err := s.mgr.Save(req.Command, req.Name, id, req.Enabled)
			if err != nil {
				writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
				return
			}
			writeJSON(w, http.StatusOK, map[string]any{"id": id, "state": s.mgr.Snapshot()})
		case http.MethodDelete:
			if err := s.mgr.Delete(id); err != nil {
				writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
				return
			}
			writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
		default:
			w.WriteHeader(http.StatusMethodNotAllowed)
		}
		return
	}

	action := parts[1]
	switch action {
	case "move":
		if r.Method != http.MethodPost {
			w.WriteHeader(http.StatusMethodNotAllowed)
			return
		}
		var req struct {
			TargetID string `json:"targetId"`
			After    bool   `json:"after"`
		}
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
			return
		}
		if err := s.mgr.MoveTunnel(id, req.TargetID, req.After); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
	case "toggle":
		if r.Method != http.MethodPost {
			w.WriteHeader(http.StatusMethodNotAllowed)
			return
		}
		var req struct {
			Enabled bool `json:"enabled"`
		}
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
			return
		}
		if err := s.mgr.SetEnabled(id, req.Enabled); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
	case "reconnect":
		if r.Method != http.MethodPost {
			w.WriteHeader(http.StatusMethodNotAllowed)
			return
		}
		if err := s.mgr.Reconnect(id); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
	case "logs":
		switch r.Method {
		case http.MethodGet:
			writeJSON(w, http.StatusOK, map[string]any{"logs": s.mgr.Logs(id)})
		case http.MethodDelete:
			s.mgr.ClearLogs(id)
			writeJSON(w, http.StatusOK, map[string]any{"logs": []string{}})
		default:
			w.WriteHeader(http.StatusMethodNotAllowed)
		}
	default:
		w.WriteHeader(http.StatusNotFound)
	}
}

func (s *LocalServer) handleConnectAll(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	if err := s.mgr.ConnectAll(); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
}

func (s *LocalServer) handleDisconnectAll(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	if err := s.mgr.DisconnectAll(); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
}

func (s *LocalServer) handleParseCommand(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	var req struct {
		Command string `json:"command"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
		return
	}
	summary := sshcmd.Summarize(req.Command)
	setup, modeMsg, _ := sshcmd.SetupFromCommand(req.Command)
	writeJSON(w, http.StatusOK, map[string]any{
		"summary":     summary,
		"setup":       setup,
		"modeMessage": modeMsg,
	})
}

func (s *LocalServer) handleBuildCommand(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	var setup sshcmd.TunnelSetup
	if err := json.NewDecoder(r.Body).Decode(&setup); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
		return
	}
	cmdStr, err := setup.ValidateAndBuild()
	if err != nil {
		writeJSON(w, http.StatusOK, map[string]any{
			"valid": false,
			"error": err.Error(),
		})
		return
	}
	summary := sshcmd.Summarize(cmdStr)
	writeJSON(w, http.StatusOK, map[string]any{
		"valid":   true,
		"command": cmdStr,
		"summary": summary,
	})
}

func (s *LocalServer) handleOpenTerminal(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	var req struct {
		Command string `json:"command"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
		return
	}
	parsed, err := sshcmd.Parse(req.Command)
	if err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	loginCmd := parsed.LoginCheckCommand()
	if err := process.OpenTerminalWithCommand(loginCmd); err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"loginCommand": loginCmd})
}

func (s *LocalServer) handleSettings(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPut {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	var next config.Settings
	if err := json.NewDecoder(r.Body).Decode(&next); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "请求格式无效"})
		return
	}
	if err := s.mgr.UpdateSettings(next); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	if s.hooks.OnThemeChanged != nil {
		s.hooks.OnThemeChanged(next.Theme)
	}
	writeJSON(w, http.StatusOK, map[string]any{"state": s.mgr.Snapshot()})
}

func (s *LocalServer) handleImport(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	replace := r.URL.Query().Get("replace") == "1"
	body, err := io.ReadAll(io.LimitReader(r.Body, 4<<20))
	if err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "读取导入内容失败"})
		return
	}
	count, err := s.mgr.ImportTunnels(body, replace)
	if err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"imported": count, "state": s.mgr.Snapshot()})
}

func (s *LocalServer) handleExport(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	data, err := s.mgr.ExportTunnels()
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Content-Disposition", `attachment; filename="tunnels.json"`)
	_, _ = w.Write(data)
}

func (s *LocalServer) handleQuit(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
	if s.hooks.OnQuitRequest != nil {
		go s.hooks.OnQuitRequest()
	}
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}
