package proxy

import (
	"bufio"
	"context"
	"crypto/tls"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// silence is a Connect whose addresses never answer. It says how many are waited for.
type silence struct {
	f       *fixture
	hanging atomic.Int64
}

func (s *silence) connect(ctx context.Context, network, address string) (net.Conn, error) {
	if s.f.hosts[address] != "" {
		return s.f.connect(ctx, network, address)
	}
	s.f.mu.Lock()
	s.f.dials = append(s.f.dials, address)
	s.f.mu.Unlock()
	s.hanging.Add(1)
	defer s.hanging.Add(-1)
	<-ctx.Done()
	return nil, ctx.Err()
}

func until(t *testing.T, what string, is func() bool) {
	t.Helper()
	for end := time.Now().Add(5 * time.Second); !is(); time.Sleep(2 * time.Millisecond) {
		if time.Now().After(end) {
			t.Fatalf("not after 5 s: %s", what)
		}
	}
}

// start begins a request and doesn't wait for its answer. close is its caller's end.
func (f *fixture) start(t *testing.T, url string, timeout time.Duration) (answer *bufio.Reader, close func()) {
	t.Helper()
	c, err := net.Dial("tcp", f.proxy.Listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	fmt.Fprintf(c, "GET %s HTTP/1.1\r\nHost: x\r\nEgress-Timeout-Ms: %d\r\n\r\n", url, timeout.Milliseconds())
	return bufio.NewReader(c), func() { c.Close() }
}

func many(n int, first string) (all []string) {
	for a := netip.MustParseAddr(first); len(all) < n; a = a.Next() {
		all = append(all, a.String())
	}
	return all
}

// Whoever has a name says how many addresses it has.
func TestAThousandAddresses(t *testing.T) {
	f := setup(t, func(http.ResponseWriter, *http.Request) {})
	old := f.proxy.Config.Handler.(*Proxy).cfg
	f.names["many.zz"] = many(4000, "20.0.0.1")
	if resp, _, _ := f.do(t, "GET", "https://many.zz/", nil, ""); resp.Header.Get("Egress-Error") != ErrConnect {
		t.Errorf("refused by all: %v", resp.Header)
	}
	if got := f.dialed(); !slices.Equal(got, []string{"20.0.0.1:443", "20.0.0.2:443", "20.0.0.3:443", "20.0.0.4:443"}) {
		t.Errorf("tried %d addresses: %.200v", len(got), got)
	}

	s := &silence{f: f}
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: s.connect}))
	defer f.proxy.Close()
	ended := func(what string, begun int) {
		t.Helper()
		until(t, what+": the last connection ends", func() bool { return s.hanging.Load() == 0 })
		n := len(f.dialed())
		time.Sleep(100 * time.Millisecond)
		if got := len(f.dialed()); got != n || got-begun > maxAddresses || got == begun {
			t.Errorf("%s: %d connections, and %d at its end", what, got-begun, n-begun)
		}
	}
	// The one that doesn't answer leaves some time to the next, so all four are tried.
	begun, at := len(f.dialed()), time.Now()
	if resp, _, _ := f.do(t, "GET", "https://many.zz/", map[string]string{"Egress-Timeout-Ms": "400"}, ""); resp.StatusCode != 504 || time.Since(at) > 2*time.Second {
		t.Errorf("none answers: %d after %v", resp.StatusCode, time.Since(at))
	}
	if n := len(f.dialed()) - begun; n < 3 {
		t.Errorf("only %d were tried", n)
	}
	ended("the time is up", begun)
	begun = len(f.dialed())
	_, leave := f.start(t, "https://many.zz/", 4*time.Minute)
	until(t, "a connection is tried", func() bool { return s.hanging.Load() == 1 })
	leave()
	ended("its caller has gone", begun)
}

func TestSomeAddresses(t *testing.T) {
	four, six := many(6, "20.0.0.1"), many(6, "2600::1")
	for _, c := range []struct{ from, want []string }{
		{four[:1], four[:1]}, {four[:4], four[:4]}, {four, four[:4]}, {six, six[:4]},
		{slices.Concat(six, four), []string{six[0], four[0], six[1], six[2]}}, {slices.Concat(four, six[:1]), []string{four[0], six[0], four[1], four[2]}},
		{[]string{four[0], six[0]}, []string{four[0], six[0]}}, {[]string{four[0], six[0], four[1], six[1], four[2]}, []string{four[0], six[0], four[1], six[1]}},
		{[]string{"::ffff:20.0.0.1", six[0], four[1]}, []string{"::ffff:20.0.0.1", six[0], four[1]}},
	} {
		var from []netip.Addr
		for _, a := range c.from {
			from = append(from, netip.MustParseAddr(a))
		}
		if got := fmt.Sprint(some(from)); got != fmt.Sprint(c.want) {
			t.Errorf("of %v: %v, want %v", c.from, got, c.want)
		}
	}
}

// A host that takes the connection and then says nothing is no other case: TLS ends with the request too.
func TestSilentHandshake(t *testing.T) {
	f := setup(t, func(http.ResponseWriter, *http.Request) {})
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	var open atomic.Int64
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			open.Add(1)
			go func() { io.Copy(io.Discard, c); c.Close(); open.Add(-1) }()
		}
	}()
	f.hosts["1.2.3.4:443"] = l.Addr().String()
	at := time.Now()
	if resp, _, _ := f.do(t, "GET", "https://example.com/", map[string]string{"Egress-Timeout-Ms": "200"}, ""); resp.StatusCode != 504 {
		t.Errorf("%d %v", resp.StatusCode, resp.Header)
	}
	until(t, "the connection ends", func() bool { return open.Load() == 0 })
	if took := time.Since(at); took > 2*time.Second {
		t.Errorf("it ended after %v", took)
	}
	_, leave := f.start(t, "https://example.com/", time.Minute)
	until(t, "a connection", func() bool { return open.Load() == 1 })
	leave()
	until(t, "it ends with its caller", func() bool { return open.Load() == 0 })
}

// What strangers have us ask can't take the room of those that have a rule.
func TestPlaces(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "reached") })
	target := f.hosts["1.2.3.4:443"]
	f.names["view.zz"], f.names["plc.zz"], f.names["app.zz"] = []string{"1.2.3.5"}, []string{"1.2.3.6"}, []string{"20.0.0.1"}
	f.names["slow.view.zz"], f.names["a.zz"], f.names["b.zz"] = []string{"20.0.0.2"}, []string{"20.0.0.3"}, []string{"20.0.0.4"}
	// They have the test server's certificate, which is example.com's.
	f.hosts["1.2.3.5:443"], f.hosts["1.2.3.6:443"] = target, target
	old, s := f.proxy.Config.Handler.(*Proxy).cfg, &silence{f: f}
	p := New(Config{Resolver: f.internet, Roots: old.Roots, Connect: s.connect, Places: Places{All: 9, Anybody: 4, Host: 3},
		Only: rules(t, "GET,POST https://view.zz/xrpc/", "GET https://plc.zz/", "GET https://slow.view.zz/", "GET https://a.zz/", "GET https://b.zz/", "TXT _atproto.view.zz", "GET https://*/", "TXT _lexicon.*")})
	p.tls = &tls.Config{InsecureSkipVerify: true}
	f.proxy = httptest.NewServer(p)
	defer f.proxy.Close()
	says := func(url, want string) {
		t.Helper()
		if resp, body, _ := f.do(t, "GET", url, nil, ""); resp.Header.Get("Egress-Error") != want || (want == ErrBusy) != (resp.StatusCode == 503) || want == "" && resp.StatusCode != 200 {
			t.Errorf("%s: %d %q", url, resp.StatusCode, body)
		}
	}
	under := func(n int) {
		t.Helper()
		until(t, fmt.Sprint(n, " under way"), func() bool { p.rooms.mu.Lock(); defer p.rooms.mu.Unlock(); return p.rooms.all == n })
	}
	var ends []func()
	hang := func(n int, url string) {
		for range n {
			_, end := f.start(t, url, time.Minute)
			ends = append(ends, end)
		}
	}
	f.txt["_lexicon.app.zz."], f.txt["_atproto.view.zz."] = []string{"x"}, []string{"y"}
	hang(4, "https://app.zz/client.json")
	under(4)
	// Whoever has a place asks for the name before anybody is dialed.
	until(t, "four are waited for", func() bool { return s.hanging.Load() == 4 })
	begun := len(f.dialed())
	for range 20 {
		says("https://app.zz/client.json", ErrBusy)
		says("https://example.com/client.json", ErrBusy)
	}
	says("http://egress/dns/txt?name=_lexicon.app.zz", ErrBusy)
	if n := len(f.dialed()); n != begun {
		t.Errorf("%d connections for what was refused", n-begun)
	}
	for range 5 {
		says("https://view.zz/xrpc/x", "")
		says("https://plc.zz/did:plc:x", "")
		says("http://egress/dns/txt?name=_atproto.view.zz", "")
	}
	// One of our own that hangs takes its own and no other's.
	hang(3, "https://slow.view.zz/")
	under(7)
	says("https://slow.view.zz/", ErrBusy)
	says("https://view.zz/xrpc/x", "")
	says("https://plc.zz/did:plc:x", "")
	// And there is an end to all of them together.
	hang(1, "https://a.zz/")
	hang(1, "https://b.zz/")
	under(9)
	says("https://plc.zz/", ErrBusy)
	for _, end := range ends {
		end()
	}
	under(0)
	until(t, "nothing is waited for", func() bool { return s.hanging.Load() == 0 })
	says("https://example.com/client.json", "")
	says("http://egress/dns/txt?name=_lexicon.app.zz", "")
	under(0)
	if p.rooms.anybody != 0 || p.rooms.hosts["slow.view.zz"] != 0 || p.rooms.hosts["view.zz"] != 0 {
		t.Errorf("places are left: %d %v", p.rooms.anybody, p.rooms.hosts)
	}
}

// An answer keeps its place until it has been passed on, and one that breaks off gives it back.
func TestPlaceUntilTheAnswersEnd(t *testing.T) {
	more := make(chan struct{})
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		io.WriteString(w, strings.Repeat("a", 100))
		w.(http.Flusher).Flush()
		<-more
		if r.URL.Path == "/cut" {
			panic(http.ErrAbortHandler)
		}
	})
	p := f.proxy.Config.Handler.(*Proxy)
	for _, path := range []string{"/whole", "/cut"} {
		answer, _ := f.start(t, "https://example.com"+path, time.Minute)
		resp, err := http.ReadResponse(answer, nil)
		if err != nil {
			t.Fatal(err)
		}
		io.ReadFull(resp.Body, make([]byte, 100))
		p.rooms.mu.Lock()
		if p.rooms.all != 1 {
			t.Errorf("%s: %d in the middle of the answer", path, p.rooms.all)
		}
		p.rooms.mu.Unlock()
		more <- struct{}{}
		until(t, "the place is free", func() bool { p.rooms.mu.Lock(); defer p.rooms.mu.Unlock(); return p.rooms.all == 0 })
	}
}

// The head of an answer is all in memory before anybody can say no to it.
func TestTheHeadOfAnAnswer(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		var n, long int
		fmt.Sscanf(r.URL.Path, "/%d/%d", &n, &long)
		for i := range n {
			w.Header().Set(fmt.Sprintf("X-%d", i), strings.Repeat("a", long))
		}
		io.WriteString(w, "reached")
	})
	for path, want := range map[string]string{"/190/1": "", "/300/1": ErrTooLarge, "/3000/1": ErrUpstream, "/3/4000": "", "/3/8000": ErrUpstream} {
		if resp, body, _ := f.do(t, "GET", "https://example.com"+path, nil, ""); resp.Header.Get("Egress-Error") != want || want == "" && body != "reached" {
			t.Errorf("%s: %d %q %.80q", path, resp.StatusCode, resp.Header.Get("Egress-Error"), body)
		}
	}
}
