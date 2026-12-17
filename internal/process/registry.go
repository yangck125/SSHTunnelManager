package process

import (
	"encoding/json"
	"os"
	"path/filepath"
	"sync"
)

// Registry persists owned SSH subprocess identities to owned-processes.json
// so any processes left behind after an abrupt crash can be safely terminated on startup.
type Registry struct {
	mu      sync.Mutex
	fileURL string
	records map[int]ProcessIdentity
}

// NewRegistry creates a Registry stored in dir/owned-processes.json.
func NewRegistry(dir string) (*Registry, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	return &Registry{
		fileURL: filepath.Join(dir, "owned-processes.json"),
		records: make(map[int]ProcessIdentity),
	}, nil
}

// Recover reads owned-processes.json from a previous run and terminates any still-running
// ssh processes whose PID + creation time match.
func (r *Registry) Recover() error {
	r.mu.Lock()
	defer r.mu.Unlock()

	data, err := os.ReadFile(r.fileURL)
	if err != nil {
		if os.IsNotExist(err) {
			return nil
		}
		return err
	}

	var saved []ProcessIdentity
	if err := json.Unmarshal(data, &saved); err != nil {
		// Corrupted registry file: clear it rather than blocking startup.
		_ = os.Remove(r.fileURL)
		return nil
	}

	for _, id := range saved {
		if id.PID > 0 {
			_ = terminateIfOwned(id)
		}
	}
	r.records = make(map[int]ProcessIdentity)
	return r.persistLocked()
}

// Register adds an active child process to the registry and persists it.
func (r *Registry) Register(id ProcessIdentity) error {
	if id.PID <= 0 {
		return nil
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	r.records[id.PID] = id
	return r.persistLocked()
}

// Remove deletes a finished child process from the registry.
func (r *Registry) Remove(id ProcessIdentity) {
	if id.PID <= 0 {
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.records, id.PID)
	_ = r.persistLocked()
}

func (r *Registry) persistLocked() error {
	list := make([]ProcessIdentity, 0, len(r.records))
	for _, v := range r.records {
		list = append(list, v)
	}
	data, err := json.MarshalIndent(list, "", "  ")
	if err != nil {
		return err
	}
	tmp := r.fileURL + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	if err := os.Rename(tmp, r.fileURL); err != nil {
		_ = os.Remove(r.fileURL)
		_ = os.Rename(tmp, r.fileURL)
	}
	return nil
}
