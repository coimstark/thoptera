package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"syscall"
	"time"
)

// Free space that a download must leave on the disk, which other services share.
const reserve = 3 << 30

const origin = "https://github.com/coimstark/thoptera/releases/download"

type file struct {
	Name   string `json:"name"`
	Size   int64  `json:"size"`
	SHA256 string `json:"sha256"`
	// Why the file is not mirrored yet. It stays available on GitHub.
	Held string `json:"held,omitempty"`
}

type release struct {
	Version string `json:"version"`
	Files   []file `json:"files"`
}

var (
	versionForm = regexp.MustCompile(`^\d+\.\d+\.\d+$`)
	nameForm    = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)
	digestForm  = regexp.MustCompile(`^[0-9a-f]{64}$`)
)

func readList(name string) ([]release, error) {
	text, err := os.ReadFile(name)
	if err != nil {
		return nil, err
	}
	var list []release
	if err := json.Unmarshal(text, &list); err != nil {
		return nil, err
	}
	for _, r := range list {
		if !versionForm.MatchString(r.Version) {
			return nil, fmt.Errorf("version %q", r.Version)
		}
		for _, f := range r.Files {
			if !nameForm.MatchString(f.Name) || !digestForm.MatchString(f.SHA256) || f.Size <= 0 {
				return nil, fmt.Errorf("file %q of %s", f.Name, r.Version)
			}
		}
	}
	return list, nil
}

type mirror struct {
	list   []release
	dir    string
	origin string
	files  map[string]file // by release and name, as in the address
}

func newMirror(list []release, dir string) *mirror {
	m := &mirror{list: list, dir: dir, origin: origin, files: map[string]file{}}
	for _, r := range list {
		for _, f := range r.Files {
			if f.Held == "" {
				m.files["v"+r.Version+"/"+f.Name] = f
			}
		}
	}
	return m
}

func (m *mirror) has(key string) bool {
	info, err := os.Stat(filepath.Join(m.dir, key))
	return err == nil && info.Size() == m.files[key].Size
}

// keep fetches what is missing, and tries again until everything is there.
func (m *mirror) keep(ctx context.Context) {
	m.clean()
	for {
		missing := 0
		for key := range m.files {
			if m.has(key) {
				continue
			}
			if err := m.fetch(ctx, key); err != nil {
				missing++
				log.Printf("mirror: %s: %v", key, err)
				continue
			}
			log.Printf("mirror: %s is complete and has the approved checksum", key)
		}
		if missing == 0 {
			log.Printf("mirror: all %d approved files are here", len(m.files))
			return
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(10 * time.Minute):
		}
	}
}

// clean removes releases that are no longer listed, files whose content is not the approved
// one, and what an interrupted download left.
func (m *mirror) clean() {
	_ = filepath.WalkDir(m.dir, func(name string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return nil
		}
		key, _ := filepath.Rel(m.dir, name)
		if strings.HasPrefix(entry.Name(), ".part-") {
			// Another container may be writing a fresh one during an update.
			if info, err := entry.Info(); err != nil || time.Since(info.ModTime()) < time.Hour {
				return nil
			}
		} else if want, ok := m.files[key]; ok {
			if sum, err := digest(name); err == nil && sum == want.SHA256 {
				return nil
			}
		}
		log.Printf("mirror: remove %s: %v", key, os.Remove(name))
		_ = os.Remove(filepath.Dir(name)) // only when it is empty
		return nil
	})
}

func digest(name string) (string, error) {
	in, err := os.Open(name)
	if err != nil {
		return "", err
	}
	defer in.Close()
	sum := sha256.New()
	_, err = io.Copy(sum, in)
	return hex.EncodeToString(sum.Sum(nil)), err
}

// fetch puts the file in place only after its size and checksum are the approved ones.
func (m *mirror) fetch(ctx context.Context, key string) error {
	want := m.files[key]
	target := filepath.Join(m.dir, key)
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		return err
	}
	var disk syscall.Statfs_t
	if err := syscall.Statfs(m.dir, &disk); err != nil {
		return err
	}
	if free := int64(disk.Bavail) * int64(disk.Bsize); free < want.Size+reserve {
		return fmt.Errorf("only %d MB are free on the disk", free>>20)
	}
	ctx, cancel := context.WithTimeout(ctx, 20*time.Minute)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, m.origin+"/"+key, nil)
	if err != nil {
		return err
	}
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		return err
	}
	defer answer.Body.Close()
	if answer.StatusCode != http.StatusOK {
		return errors.New(answer.Status)
	}
	part, err := os.CreateTemp(filepath.Dir(target), ".part-")
	if err != nil {
		return err
	}
	defer os.Remove(part.Name())
	defer part.Close()
	sum := sha256.New()
	size, err := io.Copy(io.MultiWriter(part, sum), io.LimitReader(answer.Body, want.Size+1))
	if err != nil {
		return err
	}
	if got := hex.EncodeToString(sum.Sum(nil)); size != want.Size || got != want.SHA256 {
		return fmt.Errorf("received %d bytes with the checksum %s, not the approved file", size, got)
	}
	if err := errors.Join(part.Chmod(0o644), part.Sync(), part.Close()); err != nil {
		return err
	}
	return os.Rename(part.Name(), target)
}

func (m *mirror) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	key := r.PathValue("release") + "/" + r.PathValue("file")
	want, ok := m.files[key]
	if !ok {
		http.NotFound(w, r)
		return
	}
	in, err := os.Open(filepath.Join(m.dir, key))
	if err != nil || !m.has(key) {
		w.Header().Set("Retry-After", "600")
		http.Error(w, "This file is not here yet. It is at "+m.origin+"/"+key, http.StatusServiceUnavailable)
		return
	}
	defer in.Close()
	_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(6 * time.Hour))
	h := w.Header()
	h.Set("Cache-Control", "public, max-age=31536000, immutable")
	h.Set("Content-Disposition", `attachment; filename="`+want.Name+`"`)
	h.Set("Content-Type", "application/octet-stream")
	h.Set("ETag", `"`+want.SHA256+`"`)
	http.ServeContent(w, r, "", time.Time{}, in)
}

// status says which approved files are here, so that a check needs no access to the server.
func (m *mirror) status(w http.ResponseWriter, _ *http.Request) {
	var disk syscall.Statfs_t
	_ = syscall.Statfs(m.dir, &disk)
	here := map[string]bool{}
	for key := range m.files {
		here[key] = m.has(key)
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(map[string]any{
		"files": here, "freeMegabytes": int64(disk.Bavail) * int64(disk.Bsize) >> 20,
	})
}
