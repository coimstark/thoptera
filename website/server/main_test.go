package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
)

func sum(text string) string {
	d := sha256.Sum256([]byte(text))
	return hex.EncodeToString(d[:])
}

func get(h http.Handler, target string, headers ...string) *httptest.ResponseRecorder {
	r := httptest.NewRequest("GET", target, nil)
	for i := 0; i < len(headers); i += 2 {
		r.Header.Set(headers[i], headers[i+1])
	}
	w := httptest.NewRecorder()
	h.ServeHTTP(w, r)
	return w
}

func TestMirror(t *testing.T) {
	source := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1.0.0/changed" {
			_, _ = w.Write([]byte("other bytes"))
			return
		}
		_, _ = w.Write([]byte("good bytes!"))
	}))
	defer source.Close()
	dir := t.TempDir()
	m := newMirror([]release{{Version: "1.0.0", Files: []file{
		{Name: "good", Size: 11, SHA256: sum("good bytes!")},
		{Name: "changed", Size: 11, SHA256: sum("good bytes!")},
		{Name: "held", Size: 11, SHA256: sum("good bytes!"), Held: "being checked"},
	}}}, dir)
	m.origin = source.URL
	mux := http.NewServeMux()
	mux.Handle("/downloads/{release}/{file}", m)

	if err := m.fetch(context.Background(), "v1.0.0/good"); err != nil {
		t.Fatal(err)
	}
	if err := m.fetch(context.Background(), "v1.0.0/changed"); err == nil {
		t.Fatal("a file with another checksum was accepted")
	}
	left, _ := os.ReadDir(filepath.Join(dir, "v1.0.0"))
	if len(left) != 1 {
		t.Fatalf("left behind: %v", left)
	}

	whole := get(mux, "/downloads/v1.0.0/good")
	if whole.Code != 200 || whole.Body.String() != "good bytes!" || whole.Header().Get("Accept-Ranges") != "bytes" {
		t.Fatal(whole)
	}
	tag := whole.Header().Get("ETag")
	part := get(mux, "/downloads/v1.0.0/good", "Range", "bytes=5-", "If-Range", tag)
	if part.Code != 206 || part.Body.String() != "bytes!" || part.Header().Get("Content-Range") != "bytes 5-10/11" {
		t.Fatal(part)
	}
	for name, code := range map[string]int{"changed": 503, "held": 404, "unknown": 404, "..%2f..%2fetc": 404} {
		if got := get(mux, "/downloads/v1.0.0/"+name).Code; got != code {
			t.Errorf("%s: %d", name, got)
		}
	}

	// A damaged file and a release that is no longer listed go away.
	_ = os.WriteFile(filepath.Join(dir, "v1.0.0", "good"), []byte("bad bytes!!"), 0o644)
	_ = os.MkdirAll(filepath.Join(dir, "v0.9.0"), 0o755)
	_ = os.WriteFile(filepath.Join(dir, "v0.9.0", "old"), []byte("old"), 0o644)
	m.clean()
	if rest, _ := os.ReadDir(dir); len(rest) != 0 {
		t.Fatalf("not removed: %v", rest)
	}
}

func TestPages(t *testing.T) {
	dir := t.TempDir()
	_ = os.WriteFile(filepath.Join(dir, "index.html"), []byte("start"), 0o644)
	_ = os.MkdirAll(filepath.Join(dir, "downloads"), 0o755)
	_ = os.WriteFile(filepath.Join(dir, "downloads", "index.html"), []byte("files"), 0o644)
	h := common(pages(dir))
	for target, want := range map[string]int{"/": 200, "/downloads/": 200, "/downloads": 301, "/none": 404, "/../main.go": 404} {
		if got := get(h, target).Code; got != want {
			t.Errorf("%s: %d", target, got)
		}
	}
	if w := get(h, "/", "Accept-Encoding", "gzip"); w.Header().Get("Content-Encoding") != "gzip" {
		t.Error("not compressed")
	}
}
