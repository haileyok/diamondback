package proxy

import (
	"bufio"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"
)

// home is a bucket on this machine, which hears all that gets there.
type home struct {
	*httptest.Server
	mu    sync.Mutex
	heard []string
}

func (h *home) all() []string {
	h.mu.Lock()
	defer h.mu.Unlock()
	return slices.Clone(h.heard)
}

func (h *home) forget() {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.heard = nil
}

func atHome(t *testing.T) *home {
	h := &home{}
	h.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		h.mu.Lock()
		h.heard = append(h.heard, r.Method+" "+r.URL.String()+" "+string(body)+" "+r.Header.Get("Authorization")+r.Header.Get(StorageHeader)+r.Header.Get("Egress-Timeout-Ms"))
		h.mu.Unlock()
		if strings.HasSuffix(r.URL.Path, "slow") {
			time.Sleep(300 * time.Millisecond)
		}
		w.Header().Set("Egress-Error", "forged")
		w.Header().Set("Etag", "x")
		io.WriteString(w, "kept")
	}))
	t.Cleanup(h.Close)
	return h
}

func TestStorage(t *testing.T) {
	h := atHome(t)
	for _, rules := range [][]Rule{nil, {{Methods: []string{"GET"}, Host: "*", Path: "/"}}} {
		f := setup(t, func(w http.ResponseWriter, r *http.Request) {
			http.Redirect(w, r, h.URL+"/bucket/redirected", http.StatusTemporaryRedirect)
		})
		old := f.proxy.Config.Handler.(*Proxy).cfg
		old.Storage, _ = ParseStorage(h.URL + "/bucket/")
		old.Only = rules
		f.proxy.Config.Handler = New(old)
		says := map[string]string{StorageHeader: "true", "Authorization": "AWS4", "Egress-Timeout-Ms": "5000"}

		h.forget()
		for _, one := range []struct{ method, path, body string }{{"PUT", "/bucket/log/1", "piece"}, {"GET", "/bucket/log/1", ""}, {"GET", "/bucket?list-type=2&prefix=a%2Fb", ""}, {"DELETE", "/bucket/log/1", ""}, {"HEAD", "/bucket/log/1", ""}} {
			resp, body, err := f.do(t, one.method, h.URL+one.path, says, one.body)
			if err != nil && one.method != "HEAD" || resp.StatusCode != 200 || resp.Header.Get("Egress-Error") != "" || resp.Header.Get("Etag") != "x" || body != "kept" && one.method != "HEAD" {
				t.Errorf("%s %s: %v %v %q", one.method, one.path, err, resp, body)
			}
			if got := h.all(); got[len(got)-1] != one.method+" "+one.path+" "+one.body+" AWS4" {
				t.Errorf("%s %s came as %q", one.method, one.path, got[len(got)-1])
			}
		}

		// A stranger can choose a URL, and so can a redirect. Neither says that it is the backups'.
		h.forget()
		port := strings.TrimPrefix(h.URL, "http://127.0.0.1")
		for _, target := range []string{h.URL + "/bucket/log/1", "https://127.0.0.1" + port + "/bucket/log/1", "https://loop.zz" + port + "/bucket/log/1", "http://loop.zz" + port + "/bucket/log/1"} {
			for _, method := range []string{"GET", "PUT", "POST"} {
				if resp, _, _ := f.do(t, method, target, map[string]string{"Egress-Redirects": "5"}, ""); resp.StatusCode != 502 || resp.Header.Get("Egress-Error") == "" {
					t.Errorf("%s %s without the header: %v", method, target, resp)
				}
			}
		}
		// Not even with it does anything else get there: another path, port, scheme, name or method, or a way around.
		for _, target := range []string{h.URL, h.URL + "/", h.URL + "/other/log/1", h.URL + "/bucket2/a", h.URL + "/bucket/../other", h.URL + "/bucket/%2e%2e/other", "http://127.0.0.1:1/bucket/a", "http://localhost" + port + "/bucket/a", "https://127.0.0.1" + port + "/bucket/a", "http://user@127.0.0.1" + port + "/bucket/a", "http://loop.zz" + port + "/bucket/a"} {
			if resp, _, _ := f.do(t, "GET", target, says, ""); resp.StatusCode != 502 {
				t.Errorf("GET %s: %v", target, resp)
			}
		}
		if resp, _, _ := f.do(t, "POST", h.URL+"/bucket/log/1", says, ""); resp.StatusCode != 502 {
			t.Errorf("POST: %v", resp)
		}
		says["Egress-Redirects"] = "5"
		if resp, _, _ := f.do(t, "GET", "https://example.com/away", says, ""); resp.Header.Get("Egress-Error") != ErrRedirect {
			t.Errorf("a redirect to it: %v", resp)
		}
		if got := h.all(); len(got) > 0 {
			t.Errorf("it heard %q", got)
		}

		says["Egress-Timeout-Ms"] = "50"
		if resp, _, _ := f.do(t, "GET", h.URL+"/bucket/slow", says, ""); resp.Header.Get("Egress-Error") != ErrTimeout {
			t.Errorf("a slow one: %v", resp)
		}
	}
	h.Close()
	f := setup(t, nil)
	old := f.proxy.Config.Handler.(*Proxy).cfg
	old.Storage, _ = ParseStorage(h.URL)
	f.proxy.Config.Handler = New(old)
	if resp, _, _ := f.do(t, "GET", h.URL+"/a", map[string]string{StorageHeader: "true"}, ""); resp.Header.Get("Egress-Error") != ErrConnect {
		t.Errorf("one that is down: %v", resp)
	}
}

// A server may close a connection just when the next request comes on it.
func TestStorageClosesConnections(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	whole := make(chan string, 10)
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				in := bufio.NewReader(c)
				// The first request on each connection is answered, and the next one isn't even read.
				r, err := http.ReadRequest(in)
				if err != nil {
					return
				}
				body, _ := io.ReadAll(r.Body)
				whole <- string(body)
				io.WriteString(c, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
				in.Peek(1)
			}()
		}
	}()
	f := setup(t, nil)
	old := f.proxy.Config.Handler.(*Proxy).cfg
	old.Storage, _ = ParseStorage("http://" + l.Addr().String() + "/b")
	f.proxy.Config.Handler = New(old)
	for i := range 5 {
		body := strings.Repeat(strconv.Itoa(i), 100_000)
		resp, _, _ := f.do(t, "PUT", old.Storage.String()+"/a", map[string]string{StorageHeader: "true"}, body)
		if resp.StatusCode != 200 {
			t.Errorf("number %d: %v", i, resp)
		} else if got := <-whole; got != body {
			t.Errorf("number %d came with %d bytes", i, len(got))
		}
	}
}

func TestParseStorage(t *testing.T) {
	for text, want := range map[string]string{"http://minio.lan:9000/bucket/": "http://minio.lan:9000/bucket", "https://10.0.0.7": "https://10.0.0.7", "http://[fd00::1]:9000/a/b": "http://[fd00::1]:9000/a/b"} {
		if got, err := ParseStorage(text); err != nil || got.String() != want {
			t.Errorf("%s: %v, %v", text, got, err)
		}
	}
	for _, text := range []string{"", "minio.lan:9000/bucket", "ftp://minio.lan/b", "http://", "http://a:b@minio.lan/b", "http://minio.lan/b?c", "http://minio.lan/b#c", "http://minio.lan/a/../b", "http://minio.lan/a%2Fb"} {
		if got, err := ParseStorage(text); err == nil {
			t.Errorf("%s is taken for %v", text, got)
		}
	}
}
