// Serves the website and the mirror of the release files.
package main

import (
	"compress/gzip"
	"context"
	"errors"
	"io"
	"log"
	"net/http"
	"os"
	"os/signal"
	"path"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

var types = map[string]string{
	".html":  "text/html; charset=utf-8",
	".css":   "text/css; charset=utf-8",
	".js":    "text/javascript; charset=utf-8",
	".json":  "application/json",
	".svg":   "image/svg+xml",
	".txt":   "text/plain; charset=utf-8",
	".xml":   "application/xml",
	".png":   "image/png",
	".webp":  "image/webp",
	".ico":   "image/x-icon",
	".woff2": "font/woff2",
}

func compressible(ext string) bool {
	switch ext {
	case ".html", ".css", ".js", ".json", ".svg", ".txt", ".xml":
		return true
	}
	return false
}

func common(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("X-Frame-Options", "SAMEORIGIN")
		h.Set("Referrer-Policy", "strict-origin-when-cross-origin")
		h.Set("Permissions-Policy", "camera=(), microphone=(), geolocation=()")
		if r.Method != http.MethodGet && r.Method != http.MethodHead {
			h.Set("Allow", "GET, HEAD")
			http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
			return
		}
		next.ServeHTTP(w, r)
	})
}

func pages(dir string) http.Handler {
	root := os.DirFS(dir)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(30 * time.Second))
		// A cleaned path with a leading slash cannot leave the root.
		name := strings.TrimPrefix(path.Clean("/"+r.URL.Path), "/")
		if name == "" {
			name = "."
		}
		file, err := root.Open(name)
		if err != nil {
			http.NotFound(w, r)
			return
		}
		info, err := file.Stat()
		if err == nil && info.IsDir() {
			file.Close()
			if !strings.HasSuffix(r.URL.Path, "/") {
				http.Redirect(w, r, "/"+name+"/", http.StatusMovedPermanently)
				return
			}
			if file, err = root.Open(path.Join(name, "index.html")); err != nil {
				http.NotFound(w, r)
				return
			}
			info, err = file.Stat()
		}
		defer file.Close()
		if err != nil {
			http.Error(w, "The file cannot be read", http.StatusInternalServerError)
			return
		}
		h, ext := w.Header(), strings.ToLower(filepath.Ext(info.Name()))
		if kind := types[ext]; kind != "" {
			h.Set("Content-Type", kind)
		}
		if strings.HasPrefix(r.URL.Path, "/_astro/") {
			h.Set("Cache-Control", "public, max-age=31536000, immutable")
		} else {
			h.Set("Cache-Control", "public, max-age=300")
		}
		if compressible(ext) {
			h.Set("Vary", "Accept-Encoding")
			if r.Method == http.MethodGet && r.Header.Get("Range") == "" && strings.Contains(r.Header.Get("Accept-Encoding"), "gzip") {
				h.Set("Content-Encoding", "gzip")
				gz := gzip.NewWriter(w)
				defer gz.Close()
				_, _ = io.Copy(gz, file)
				return
			}
		}
		http.ServeContent(w, r, info.Name(), info.ModTime(), file.(io.ReadSeeker))
	})
}

func main() {
	www, data := "/srv/www", "/srv/downloads"
	if len(os.Args) == 3 {
		www, data = os.Args[1], os.Args[2]
	}
	list, err := readList(filepath.Join(www, "downloads", "approved.json"))
	if err != nil {
		log.Fatalf("the list of approved files: %v", err)
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	files := newMirror(list, data)
	go files.keep(ctx)

	mux := http.NewServeMux()
	mux.Handle("/", pages(www))
	mux.Handle("/downloads/{release}/{file}", files)
	mux.HandleFunc("/downloads/status.json", files.status)
	server := &http.Server{
		Addr:              ":8080",
		Handler:           common(mux),
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       10 * time.Second,
		IdleTimeout:       60 * time.Second,
	}
	go func() {
		<-ctx.Done()
		wait, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = server.Shutdown(wait)
	}()
	log.Print("listening on :8080")
	if err := server.ListenAndServe(); !errors.Is(err, http.ErrServerClosed) {
		log.Fatal(err)
	}
}
