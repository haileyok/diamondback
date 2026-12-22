package proxy

import (
	"bufio"
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"
)

var quiet = log.New(io.Discard, "", 0)

func TestIsPublic(t *testing.T) {
	for _, a := range []string{"1.2.3.4", "8.8.8.8", "100.63.255.255", "100.128.0.1", "172.15.0.1", "172.32.0.1", "198.17.0.1", "2606:4700::1111", "2a00:1450::1", "::ffff:8.8.8.8"} {
		if !IsPublic(netip.MustParseAddr(a)) {
			t.Errorf("%s is refused", a)
		}
	}
	for _, a := range []string{
		"127.0.0.1", "127.255.255.254", "0.0.0.0", "0.1.2.3", "10.0.0.1", "172.16.0.1", "172.31.255.255", "192.168.1.1",
		"169.254.169.254", "100.64.0.1", "100.100.100.200", "192.0.0.1", "192.0.2.1", "192.88.99.1", "198.18.0.1", "198.19.255.255",
		"198.51.100.1", "203.0.113.1", "224.0.0.1", "239.1.1.1", "240.0.0.1", "255.255.255.255",
		"::", "::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1", "::ffff:169.254.169.254", "::127.0.0.1", "64:ff9b::7f00:1", "64:ff9b:1::1",
		"100::1", "2001::1", "2001:db8::1", "2002:7f00:1::", "3fff::1", "fc00::1", "fd12:3456::1", "fe80::1", "fe80::1%eth0", "fec0::1", "ff02::1",
	} {
		if IsPublic(netip.MustParseAddr(a)) {
			t.Errorf("%s is accepted", a)
		}
	}
}

// internet is a fake one: names, and the addresses that something listens on.
type internet struct {
	names map[string][]string // host -> addresses
	txt   map[string][]string
	hosts map[string]string // address:port -> where it really is

	mu    sync.Mutex
	dials []string // every connection that got past the check
	asked []string // every name that was looked up
}

func (n *internet) LookupNetIP(_ context.Context, _, host string) ([]netip.Addr, error) {
	n.mu.Lock()
	n.asked = append(n.asked, host)
	n.mu.Unlock()
	if host == "servfail.zz" {
		return nil, &net.DNSError{Err: "server misbehaving", Name: host}
	}
	addrs, ok := n.names[host]
	if !ok {
		return nil, &net.DNSError{Err: "no such host", Name: host, IsNotFound: true}
	}
	var out []netip.Addr
	for _, a := range addrs {
		out = append(out, netip.MustParseAddr(a))
	}
	return out, nil
}

func (n *internet) LookupTXT(ctx context.Context, name string) ([]string, error) {
	switch name {
	case "servfail.zz.":
		return nil, &net.DNSError{Err: "server misbehaving", Name: name}
	case "slow.zz.":
		<-ctx.Done()
		return nil, ctx.Err()
	}
	if v, ok := n.txt[name]; ok {
		return v, nil
	}
	return nil, &net.DNSError{Err: "no such host", Name: name, IsNotFound: true}
}

func (n *internet) connect(ctx context.Context, network, address string) (net.Conn, error) {
	n.mu.Lock()
	n.dials = append(n.dials, address)
	n.mu.Unlock()
	where, ok := n.hosts[address]
	if !ok {
		return nil, errors.New("connection refused")
	}
	return new(net.Dialer).DialContext(ctx, network, where)
}

func (n *internet) dialed() []string {
	n.mu.Lock()
	defer n.mu.Unlock()
	return append([]string(nil), n.dials...)
}

type fixture struct {
	*internet
	seen  chan *http.Request // what reached the target
	proxy *httptest.Server
}

// setup starts a TLS server that is "example.com" at 1.2.3.4, and the proxy.
func setup(t *testing.T, h http.HandlerFunc) *fixture {
	t.Helper()
	f := &fixture{seen: make(chan *http.Request, 100)}
	target := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		f.seen <- r
		h(w, r)
	}))
	target.Config.ErrorLog = quiet
	target.StartTLS()
	t.Cleanup(target.Close)
	where := target.Listener.Addr().String()
	f.internet = &internet{
		names: map[string][]string{
			"example.com": {"1.2.3.4"}, "wrong.zz": {"1.2.3.4"}, "down.zz": {"5.6.7.8"}, "none.zz": {}, "two.zz": {"5.6.7.8", "1.2.3.4"},
			"private.zz": {"10.0.0.1"}, "loop.zz": {"127.0.0.1"}, "mixed.zz": {"1.2.3.4", "192.168.0.1"}, "meta.zz": {"169.254.169.254"},
			"six.zz": {"::1"}, "mapped.zz": {"::ffff:127.0.0.1"},
		},
		txt: map[string][]string{
			"_atproto.alice.zz.":    {"did=did:plc:abc", "other"},
			"_atproto.alice.local.": {"did=did:plc:never"}, // no answer has it, as nobody asks for a local name
		},
		hosts: map[string]string{"1.2.3.4:443": where, "1.2.3.4:8443": where},
	}
	roots := x509.NewCertPool()
	roots.AddCert(target.Certificate())
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: roots, Connect: f.connect}))
	t.Cleanup(f.proxy.Close)
	return f
}

// do sends one request the way the server will: the target in absolute form.
// Go's own client can't, since it uses CONNECT for https.
func (f *fixture) do(t *testing.T, method, target string, header map[string]string, body string) (*http.Response, string, error) {
	t.Helper()
	u, err := url.Parse(target)
	if err != nil {
		t.Fatal(err)
	}
	var b strings.Builder
	fmt.Fprintf(&b, "%s %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\nContent-Length: %d\r\n", method, target, u.Host, len(body))
	for k, v := range header {
		fmt.Fprintf(&b, "%s: %s\r\n", k, v)
	}
	return f.raw(t, b.String()+"\r\n"+body)
}

func (f *fixture) raw(t *testing.T, request string) (*http.Response, string, error) {
	t.Helper()
	c, err := net.Dial("tcp", f.proxy.Listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(10 * time.Second))
	io.WriteString(c, request)
	resp, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		t.Fatal(err)
	}
	got, err := io.ReadAll(resp.Body)
	return resp, string(got), err
}

func TestForwards(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		w.Header().Set("Egress-Error", "forged")
		w.Header().Set("Content-Encoding", "gzip") // passed on, not undone
		w.Header().Set("ETag", `"bafy"`)
		w.WriteHeader(201)
		fmt.Fprintf(w, "%s %s %s", r.Method, r.RequestURI, b)
	})
	resp, body, _ := f.do(t, "POST", "https://example.com/xrpc/a%2Fb?x=1&y=%zz;q&x=2", map[string]string{
		"Authorization": "Bearer t", "Egress-Timeout-Ms": "5000", "X-Mine": "1", "Accept-Encoding": "gzip", "If-Match": `"bafy"`}, "hello")
	if resp.StatusCode != 201 || body != "POST /xrpc/a%2Fb?x=1&y=%zz;q&x=2 hello" {
		t.Fatalf("got %d %q", resp.StatusCode, body)
	}
	if e := resp.Header.Get("Egress-Error"); e != "" {
		t.Errorf("the target forged Egress-Error: %q", e)
	}
	// By these two no operation undoes another in the PLC directory that the server hasn't heard of.
	if tag := resp.Header.Get("ETag"); tag != `"bafy"` {
		t.Errorf("the ETag came as %q", tag)
	}
	r := <-f.seen
	for name, want := range map[string]string{"Authorization": "Bearer t", "X-Mine": "1", "Accept-Encoding": "gzip", "If-Match": `"bafy"`,
		"Egress-Timeout-Ms": "", "X-Forwarded-For": "", "User-Agent": ""} {
		if got := r.Header.Get(name); got != want {
			t.Errorf("%s reached the target as %q, want %q", name, got, want)
		}
	}
	if r.Host != "example.com" {
		t.Errorf("Host is %q", r.Host)
	}
}

// slow is a request's body that is late with the read after its last byte, as on a machine with too much to do.
type slow struct {
	io.ReadCloser
	left int64
}

func (s *slow) Read(b []byte) (int, error) {
	if s.left <= 0 {
		time.Sleep(100 * time.Millisecond)
	}
	n, err := s.ReadCloser.Read(b)
	s.left -= int64(n)
	return n, err
}

// The answer comes whole, though it begins before the transport is done with the request's body.
func TestAnswersEarly(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		io.Copy(io.Discard, r.Body)
		io.WriteString(w, "one ")
		w.(http.Flusher).Flush()
		time.Sleep(300 * time.Millisecond)
		io.WriteString(w, "two")
	})
	inner := f.proxy.Config.Handler
	f.proxy.Config.Handler = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		r.Body = &slow{r.Body, r.ContentLength}
		inner.ServeHTTP(w, r)
	})
	// Without "Connection: close": with it the server leaves the body open.
	_, body, err := f.raw(t, "POST https://example.com/ HTTP/1.1\r\nHost: example.com\r\nContent-Length: 4\r\n\r\nbody")
	if body != "one two" || err != nil {
		t.Errorf("got %q, %v", body, err)
	}
}

// Neither an interim answer nor a trailer may carry the header that says that an
// answer is the proxy's own, and neither is passed on.
func TestForgesNothingAroundTheAnswer(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Egress-Error", "forged")
		w.WriteHeader(103)
		w.WriteHeader(102)
		w.Header().Set("Trailer", "Egress-Error, X-Announced")
		w.WriteHeader(200)
		io.WriteString(w, "body")
		w.(http.Flusher).Flush()
		w.Header().Set("Egress-Error", "forged")
		w.Header().Set("X-Announced", "forged")
		w.Header().Set(http.TrailerPrefix+"Egress-Error", "forged")
		w.Header().Set(http.TrailerPrefix+"X-Unannounced", "forged")
	})
	c, err := net.Dial("tcp", f.proxy.Listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(10 * time.Second))
	io.WriteString(c, "GET https://example.com/ HTTP/1.1\r\nHost: example.com\r\nTE: trailers\r\nConnection: close, TE\r\n\r\n")
	// The bytes themselves: a client's library may hide what came.
	all, err := io.ReadAll(c)
	if err != nil {
		t.Fatal(err)
	}
	got := string(all)
	if !strings.HasPrefix(got, "HTTP/1.1 200 ") || !strings.Contains(got, "body") {
		t.Fatalf("the answer isn't first, or isn't whole:\n%s", got)
	}
	for _, forged := range []string{"HTTP/1.1 10", "Egress-Error", "X-Announced", "X-Unannounced", "forged"} {
		if strings.Contains(got, forged) {
			t.Errorf("%q came through:\n%s", forged, got)
		}
	}
}

func TestRefuses(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "reached") })
	for target, want := range map[string]string{
		"https://private.zz/":            ErrAddress,
		"https://loop.zz/":               ErrAddress,
		"https://mixed.zz/":              ErrAddress,
		"https://meta.zz/latest":         ErrAddress,
		"https://six.zz/":                ErrAddress,
		"https://mapped.zz/":             ErrAddress,
		"https://127.0.0.1/":             ErrAddress,
		"https://[::1]/":                 ErrAddress,
		"https://[::ffff:127.0.0.1]/":    ErrAddress,
		"https://10.1.2.3:8443/":         ErrAddress,
		"https://localhost/":             ErrAddress,
		"https://a.localhost./":          ErrAddress,
		"https://printer.local/":         ErrAddress,
		"https://intranet/":              ErrAddress,
		"https://2130706433/":            ErrAddress,
		"https://0x7f000001/":            ErrAddress,
		"http://example.com/":            ErrTarget,
		"ftp://example.com/":             ErrTarget,
		"https://user:pass@example.com/": ErrTarget,
		"https:///path":                  ErrTarget,
		"https://nope.zz/":               ErrName,
		"https://none.zz/":               ErrName,
		"https://servfail.zz/":           ErrDNS,
		"https://down.zz/":               ErrConnect,
		"https://wrong.zz/":              ErrTLS,
	} {
		before := len(f.dialed())
		resp, body, _ := f.do(t, "GET", target, nil, "")
		if resp.StatusCode != 502 || resp.Header.Get("Egress-Error") != want {
			t.Errorf("%s: %d %q %q, want %s", target, resp.StatusCode, resp.Header.Get("Egress-Error"), body, want)
		}
		if want == ErrAddress && len(f.dialed()) != before {
			t.Errorf("%s: connected to %v", target, f.dialed()[before:])
		}
	}
	if len(f.seen) != 0 {
		t.Errorf("%d requests reached the target", len(f.seen))
	}
}

// What is only to be read gets nothing else, however its name is written.
func TestReadOnly(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "reached") })
	f.names["sub.example.com"], f.names["example.com."] = f.names["example.com"], f.names["example.com"]
	roots := f.proxy.Config.Handler.(*Proxy).cfg.Roots
	open := f.proxy
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: roots, Connect: f.connect, ReadOnly: []string{"example.com"}}))
	defer f.proxy.Close()
	for _, method := range []string{"POST", "PUT", "PATCH", "DELETE", "OPTIONS", "post", "get"} {
		for _, target := range []string{
			"https://example.com/", "https://EXAMPLE.com/", "https://example.com./", "https://example.com:443/", "https://example.com:8443/",
			"https://sub.example.com/",
		} {
			resp, body, err := f.do(t, method, target, nil, "x")
			if err != nil {
				t.Fatalf("%s %s: %v", method, target, err)
			}
			if resp.StatusCode != 502 || resp.Header.Get("Egress-Error") != ErrTarget {
				t.Errorf("%s %s: %d %q %q", method, target, resp.StatusCode, resp.Header.Get("Egress-Error"), body)
			}
		}
	}
	// The transport would take each of these for example.com. The Host line has to be ASCII, but nobody compares the two.
	disguised := func() (answers []string) {
		for _, host := range []string{"\uff45xample.com", "example\u3002com", "%EF%BD%85xample.com"} {
			resp, _, err := f.raw(t, "POST https://"+host+"/ HTTP/1.1\r\nHost: x.zz\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx")
			if err != nil {
				t.Fatalf("%s: %v", host, err)
			}
			answers = append(answers, resp.Status[:3]+resp.Header.Get("Egress-Error"))
		}
		return
	}
	if got := fmt.Sprint(disguised()); got != "[502bad-target 502bad-target 502bad-target]" {
		t.Errorf("names that aren't ASCII: %s", got)
	}
	if len(f.seen) != 0 || len(f.dialed()) != 0 {
		t.Errorf("%d requests reached the target, %d connections", len(f.seen), len(f.dialed()))
	}
	for _, target := range []string{"https://example.com/", "https://sub.example.com/"} {
		if resp, body, _ := f.do(t, "GET", target, nil, ""); resp.StatusCode != 200 || body != "reached" {
			t.Errorf("GET %s: %d %q", target, resp.StatusCode, body)
		}
	}
	if resp, body, _ := f.do(t, "POST", "https://notexample.com/", nil, "x"); resp.Header.Get("Egress-Error") != ErrName {
		t.Errorf("another name: %d %q", resp.StatusCode, body)
	}
	// Without the setting, the same requests get through.
	f.proxy = open
	if got := fmt.Sprint(disguised()); got != "[200 200 200]" {
		t.Errorf("names that aren't ASCII, without the setting: %s", got)
	}
	if resp, body, _ := f.do(t, "POST", "https://example.com/", nil, "x"); resp.StatusCode != 200 || body != "reached" {
		t.Errorf("POST without the setting: %d %q", resp.StatusCode, body)
	}
}

func TestFallsBackToTheNextAddress(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {})
	// The certificate isn't for this name: getting as far as TLS is what counts.
	resp, _, _ := f.do(t, "GET", "https://two.zz/", nil, "")
	if got := strings.Join(f.dialed(), " "); got != "5.6.7.8:443 1.2.3.4:443" || resp.Header.Get("Egress-Error") != ErrTLS {
		t.Errorf("dialed %s, %v", got, resp.Header)
	}
}

// The address is checked again at connect time, whatever a resolver, or a bug
// above, lets through. This is the real dialer.
func TestDefaultDialerChecks(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	c, err := New(Config{}).cfg.Connect(context.Background(), "tcp", l.Addr().String())
	if err == nil {
		c.Close()
		t.Fatal("connected to loopback")
	}
	if code(err) != ErrAddress {
		t.Fatalf("got %v", err)
	}
}

// One lookup for each connection, and the connection goes to what was checked:
// a name that changes its address in between gains nothing.
func TestOneLookup(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {})
	resp, _, _ := f.do(t, "GET", "https://example.com/", nil, "")
	if resp.StatusCode != 200 || len(f.asked) != 1 || strings.Join(f.dialed(), " ") != "1.2.3.4:443" {
		t.Fatalf("%d, asked %v, dialed %v", resp.StatusCode, f.asked, f.dialed())
	}
}

func TestRedirects(t *testing.T) {
	var where string
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/start":
			http.Redirect(w, r, where, http.StatusFound)
		case "/loop":
			http.Redirect(w, r, "/loop", http.StatusFound)
		default:
			fmt.Fprintf(w, "arrived %s auth=%q", r.URL.Path, r.Header.Get("Authorization"))
		}
	})
	three := map[string]string{"Egress-Redirects": "3", "Authorization": "secret"}

	where = "/end"
	if resp, _, _ := f.do(t, "GET", "https://example.com/start", nil, ""); resp.StatusCode != 302 || resp.Header.Get("Location") != "/end" {
		t.Errorf("not asked to follow: %d %q", resp.StatusCode, resp.Header.Get("Location"))
	}
	if resp, body, _ := f.do(t, "GET", "https://example.com/start", three, ""); resp.StatusCode != 200 || body != `arrived /end auth="secret"` {
		t.Errorf("same origin: %d %q", resp.StatusCode, body)
	}
	where = "https://example.com:8443/other"
	if resp, body, _ := f.do(t, "GET", "https://example.com/start", three, ""); resp.StatusCode != 200 || body != `arrived /other auth=""` {
		t.Errorf("another origin must not get the credentials: %d %q", resp.StatusCode, body)
	}
	if resp, _, _ := f.do(t, "GET", "https://example.com/loop", three, ""); resp.StatusCode != 302 {
		t.Errorf("a loop ends with the last redirect, got %d", resp.StatusCode)
	}
	if resp, _, _ := f.do(t, "POST", "https://example.com/start", three, "x"); resp.StatusCode != 302 {
		t.Errorf("POST isn't repeated, got %d", resp.StatusCode)
	}
	for to, want := range map[string]string{
		"https://loop.zz/admin":               ErrAddress,
		"https://169.254.169.254/latest/meta": ErrAddress,
		"https://localhost:2583/":             ErrAddress,
		"http://example.com/plain":            ErrRedirect,
		"file:///etc/passwd":                  ErrRedirect,
	} {
		where = to
		before := len(f.dialed())
		resp, body, _ := f.do(t, "GET", "https://example.com/start", three, "")
		if resp.StatusCode != 502 || resp.Header.Get("Egress-Error") != want {
			t.Errorf("redirect to %s: %d %q %q, want %s", to, resp.StatusCode, resp.Header.Get("Egress-Error"), body, want)
		}
		for _, d := range f.dialed()[before:] {
			if d != "1.2.3.4:443" {
				t.Errorf("redirect to %s: connected to %s", to, d)
			}
		}
	}
}

func TestLimits(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/slow":
			<-r.Context().Done()
		case "/known":
			w.Write(make([]byte, 1000))
		case "/chunked":
			for range 10 {
				w.Write(make([]byte, 100))
				w.(http.Flusher).Flush()
			}
		}
	})
	start := time.Now()
	resp, _, _ := f.do(t, "GET", "https://example.com/slow", map[string]string{"Egress-Timeout-Ms": "100"}, "")
	if resp.StatusCode != 504 || resp.Header.Get("Egress-Error") != ErrTimeout || time.Since(start) > 3*time.Second {
		t.Errorf("slow: %d %q after %v", resp.StatusCode, resp.Header.Get("Egress-Error"), time.Since(start))
	}
	max := func(n string) map[string]string { return map[string]string{"Egress-Max-Body": n} }
	if resp, _, _ := f.do(t, "GET", "https://example.com/known", max("999"), ""); resp.Header.Get("Egress-Error") != ErrTooLarge {
		t.Errorf("known length over the limit: %d %v", resp.StatusCode, resp.Header)
	}
	for _, path := range []string{"/known", "/chunked"} {
		if resp, body, err := f.do(t, "GET", "https://example.com"+path, max("1000"), ""); err != nil || resp.StatusCode != 200 || len(body) != 1000 {
			t.Errorf("%s, exactly the limit: %d, %d bytes, %v", path, resp.StatusCode, len(body), err)
		}
	}
	if _, body, err := f.do(t, "GET", "https://example.com/chunked", max("999"), ""); err == nil {
		t.Errorf("chunked over the limit looks complete: %d bytes", len(body))
	}
	if resp, _, _ := f.do(t, "GET", "https://example.com/", map[string]string{"Egress-Timeout-Ms": "-1"}, ""); resp.StatusCode != 400 {
		t.Errorf("bad option: %d", resp.StatusCode)
	}
}

func TestTXT(t *testing.T) {
	f := setup(t, func(http.ResponseWriter, *http.Request) {})
	for _, c := range []struct {
		query, timeout string
		status         int
		code, body     string
	}{
		{"name=_atproto.alice.zz", "", 200, "", `{"records":["did=did:plc:abc","other"]}`},
		{"name=_atproto.nobody.zz", "", 200, "", `{"records":[]}`},
		{"name=servfail.zz", "", 502, ErrDNS, ""}, // a failed lookup isn't "no records"
		{"name=slow.zz", "50", 504, ErrTimeout, ""},
		{"name=_atproto.alice.local", "", 200, "", `{"records":[]}`}, // and nobody was asked
		{"", "", 502, ErrTarget, ""},
	} {
		r, _ := http.NewRequest("GET", f.proxy.URL+"/dns/txt?"+c.query, nil)
		if c.timeout != "" {
			r.Header.Set("Egress-Timeout-Ms", c.timeout)
		}
		resp, err := http.DefaultClient.Do(r)
		if err != nil {
			t.Fatal(err)
		}
		b, _ := io.ReadAll(resp.Body)
		resp.Body.Close()
		if resp.StatusCode != c.status || resp.Header.Get("Egress-Error") != c.code || (c.body != "" && strings.TrimSpace(string(b)) != c.body) {
			t.Errorf("%s: %d %q %s", c.query, resp.StatusCode, resp.Header.Get("Egress-Error"), b)
		}
	}
}

// The server's HTTP client only knows the absolute form, so the proxy has a name
// for itself. Nothing else about http:// changes.
func TestAbsoluteFormOfItsOwn(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "reached") })
	for _, c := range []struct {
		method, target string
		status         int
		code, body     string
	}{
		{"GET", "http://egress/dns/txt?name=_atproto.alice.zz", 200, "", `{"records":["did=did:plc:abc","other"]}`},
		{"GET", "http://EGRESS/dns/txt?name=_atproto.alice.zz", 200, "", `{"records":["did=did:plc:abc","other"]}`},
		{"GET", "http://egress/dns/txt?name=_atproto.nobody.zz", 200, "", `{"records":[]}`},
		{"GET", "http://egress/dns/txt?name=servfail.zz", 502, ErrDNS, ""},
		{"GET", "http://egress/dns/txt?name=slow.zz", 504, ErrTimeout, ""},
		{"GET", "http://egress/dns/txt?name=_atproto.alice.local", 200, "", `{"records":[]}`},
		{"GET", "http://egress/", 400, "", ""},
		{"POST", "http://egress/dns/txt?name=_atproto.alice.zz", 400, "", ""},
		{"GET", "https://egress/dns/txt?name=_atproto.alice.zz", 502, ErrAddress, ""},
		{"GET", "http://egress:80/dns/txt?name=_atproto.alice.zz", 502, ErrTarget, ""},
		{"GET", "http://a@egress/dns/txt?name=_atproto.alice.zz", 502, ErrTarget, ""},
		{"GET", "http://egress.zz/dns/txt?name=_atproto.alice.zz", 502, ErrTarget, ""},
		{"GET", "http://example.com/dns/txt?name=_atproto.alice.zz", 502, ErrTarget, ""},
		{"GET", "ftp://egress/dns/txt?name=_atproto.alice.zz", 502, ErrTarget, ""},
	} {
		resp, body, _ := f.do(t, c.method, c.target, map[string]string{"Egress-Timeout-Ms": "300", "Egress-Max-Body": "65536"}, "")
		if resp.StatusCode != c.status || resp.Header.Get("Egress-Error") != c.code || (c.body != "" && strings.TrimSpace(body) != c.body) {
			t.Errorf("%s %s: %d %q %s", c.method, c.target, resp.StatusCode, resp.Header.Get("Egress-Error"), body)
		}
	}
	if len(f.seen) != 0 || len(f.dialed()) != 0 {
		t.Errorf("%d requests reached the target, dialed %v", len(f.seen), f.dialed())
	}
}

// A redirect can't lead to the proxy's own name either.
func TestNoRedirectToItself(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, "http://egress/dns/txt?name=_atproto.alice.zz", http.StatusFound)
	})
	resp, body, _ := f.do(t, "GET", "https://example.com/", map[string]string{"Egress-Redirects": "1"}, "")
	if resp.StatusCode != 502 || resp.Header.Get("Egress-Error") != ErrRedirect {
		t.Errorf("%d %q %q", resp.StatusCode, resp.Header.Get("Egress-Error"), body)
	}
}

// Only absolute https targets are forwarded. No CONNECT: a tunnel would skip
// the certificate check and the limits.
func TestOnlyAbsoluteForm(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "reached") })
	for request, want := range map[string]int{
		"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n": 502,
		"GET /xrpc/_health HTTP/1.1\r\nHost: example.com\r\n\r\n":           400,
		"GET //example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n":          400,
		"CONNECT egress:80 HTTP/1.1\r\nHost: egress:80\r\n\r\n":             502,
	} {
		if resp, _, _ := f.raw(t, strings.Replace(request, "\r\n\r\n", "\r\nConnection: close\r\n\r\n", 1)); resp.StatusCode != want {
			t.Errorf("%q: %d, want %d", strings.SplitN(request, "\r", 2)[0], resp.StatusCode, want)
		}
	}
	if len(f.seen) != 0 {
		t.Error("something reached the target")
	}
}

func TestListensOnLoopbackOnly(t *testing.T) {
	for _, a := range []string{"0.0.0.0:0", ":0"} {
		if l, err := Listen(a); err == nil {
			l.Close()
			t.Errorf("%s was accepted", a)
		}
	}
	l, err := Listen("127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	l.Close()
}

// The transport must not take a way out of its own. (Setting HTTPS_PROXY here
// would prove nothing: Go reads it once for each process.)
func TestIgnoresProxySettings(t *testing.T) {
	if New(Config{}).transport.Proxy != nil {
		t.Error("the transport uses another proxy")
	}
}

func TestRefusesOldTLS(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {})
	old := httptest.NewUnstartedServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))
	old.TLS = &tls.Config{MinVersion: tls.VersionTLS10, MaxVersion: tls.VersionTLS11}
	old.Config.ErrorLog = quiet
	old.StartTLS()
	defer old.Close()
	f.hosts["1.2.3.4:443"] = old.Listener.Addr().String()
	if resp, _, _ := f.do(t, "GET", "https://example.com/", nil, ""); resp.Header.Get("Egress-Error") != ErrTLS {
		t.Errorf("TLS 1.1: %d %v", resp.StatusCode, resp.Header)
	}
}
