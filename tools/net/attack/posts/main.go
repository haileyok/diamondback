// Our client against the real egress proxy, with many small requests over few connections that are kept: does one ever fail though the proxy did nothing
// wrong? The proxy goes to a TLS server here, which answers as the PLC directory does. Whatever the proxy closes first is told with where in Go that was.
//
//	posts PROGRAM [ARGUMENT...]    starts PROGRAM with the proxy's port as its first argument
//
// To see that it finds something, CUT=1000 has the directory cut each thousandth answer after its head. RUNS=1000 starts PROGRAM so many times, each time
// with its last argument, the seed, one higher: with 0 seconds that is mostly first requests of new connections.
package main

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"os/exec"
	"runtime/debug"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"crypto/x509"

	"diamondback/conformance/egress/proxy"
)

type anywhere struct{}

func (anywhere) LookupNetIP(_ context.Context, _, host string) ([]netip.Addr, error) {
	switch host {
	case "nobody.example.com":
		return nil, &net.DNSError{Err: "no such host", Name: host, IsNotFound: true}
	case "inside.example.com":
		return []netip.Addr{netip.MustParseAddr("10.0.0.1")}, nil
	}
	return []netip.Addr{netip.MustParseAddr("1.2.3.4")}, nil
}
func (anywhere) LookupTXT(context.Context, string) ([]string, error) {
	return []string{"did=did:web:x"}, nil
}

// quiet drops the proxy's lines about what was asked for so that it fails.
type quiet struct{}

func (quiet) Write(b []byte) (int, error) {
	for _, one := range []string{"no-such-name", "forbidden-address", "too-large", "timeout"} {
		if bytes.Contains(b, []byte(one)) {
			return len(b), nil
		}
	}
	return os.Stderr.Write(b)
}

var opened, closedHere atomic.Int64

// tapped knows who ended it, and how much came and went.
type tapped struct {
	net.Conn
	mu             sync.Mutex
	number         int64
	in, out        int
	ended          bool // the client closed, or something broke
	closed         bool
	since, touched time.Time
}

func (t *tapped) Read(b []byte) (int, error) {
	n, err := t.Conn.Read(b)
	t.mu.Lock()
	defer t.mu.Unlock()
	t.in += n
	if n > 0 {
		t.touched = time.Now()
	}
	if err != nil && !os.IsTimeout(err) {
		t.ended = true
		if err != io.EOF {
			log.Printf("connection %d, read: %v, after %d bytes in and %d out", t.number, err, t.in, t.out)
		}
	}
	return n, err
}

func (t *tapped) Write(b []byte) (int, error) {
	n, err := t.Conn.Write(b)
	t.mu.Lock()
	defer t.mu.Unlock()
	t.out += n
	t.touched = time.Now()
	if err != nil {
		log.Printf("connection %d, write: %v, after %d bytes in and %d out", t.number, err, t.in, t.out)
	}
	return n, err
}

func (t *tapped) Close() error {
	t.mu.Lock()
	if !t.ended && !t.closed {
		closedHere.Add(1)
		log.Printf("connection %d: the proxy closes it, %v after it began and %v after the last bytes, with %d bytes in and %d out\n%s",
			t.number, time.Since(t.since), time.Since(t.touched), t.in, t.out, debug.Stack())
	}
	t.closed = true
	t.mu.Unlock()
	return t.Conn.Close()
}

type taps struct{ net.Listener }

func (t taps) Accept() (net.Conn, error) {
	c, err := t.Listener.Accept()
	if err != nil {
		return nil, err
	}
	now := time.Now()
	return &tapped{Conn: c, number: opened.Add(1), since: now, touched: now}, nil
}

// Linux remembers each connection of the whole machine for up to two minutes, and beyond 262,144 nobody on it gets a new one. So this starts itself once more on a loopback of its own, unless it has one.
func goAlone() {
	if interfaces, err := net.Interfaces(); err == nil && len(interfaces) == 1 && interfaces[0].Flags&net.FlagLoopback != 0 {
		return
	}
	program, _ := os.Executable()
	bwrap, err := exec.LookPath("bwrap")
	if err == nil {
		err = syscall.Exec(bwrap, append([]string{"bwrap", "--dev-bind", "/", "/", "--unshare-net", "--unshare-pid", "--proc", "/proc", "--die-with-parent", program}, os.Args[1:]...), os.Environ())
	}
	fmt.Fprintln(os.Stderr, "this opens thousands of connections and runs only on a loopback of its own, but bwrap doesn't start:", err)
	os.Exit(2)
}

func main() {
	goAlone()
	var asked, cut atomic.Int64
	each, _ := strconv.ParseInt(os.Getenv("CUT"), 10, 64)
	directory := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		number := asked.Add(1)
		body, _ := io.ReadAll(r.Body)
		if pause, _ := strconv.Atoi(r.URL.Query().Get("pause")); pause > 0 {
			time.Sleep(time.Duration(pause) * time.Microsecond)
		}
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		// What a server may be asked for between two sign-ups
		size, _ := strconv.Atoi(r.URL.Query().Get("size"))
		switch r.URL.Path {
		case "/counted":
			w.Header().Set("Content-Length", strconv.Itoa(size))
			w.Write(make([]byte, size))
			return
		case "/chunked":
			w.(http.Flusher).Flush()
			w.Write(make([]byte, size))
			return
		case "/status":
			w.WriteHeader(size)
			return
		case "/redirect":
			if size > 0 {
				http.Redirect(w, r, "/redirect?size="+strconv.Itoa(size-1), http.StatusFound)
				return
			}
			w.WriteHeader(http.StatusOK)
			return
		}
		if each > 0 && number%each == 0 {
			cut.Add(1)
			w.Header().Set("Content-Length", "100")
			w.(http.Flusher).Flush()
			panic(http.ErrAbortHandler)
		}
		if did := strings.TrimPrefix(r.URL.Path, "/"); r.URL.RawQuery == "" && strings.HasPrefix(did, "did:plc:") {
			// For a whole server: a directory that takes every DID
			w.Header().Set("Content-Type", "application/json")
			if r.Method == http.MethodPost {
				io.WriteString(w, "{}")
				return
			}
			fmt.Fprintf(w, `{"id":%q,"alsoKnownAs":["at://a.pds.test"],"service":[{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"https://pds.test"}]}`, did)
			return
		}
		if r.Method == http.MethodPost {
			fmt.Fprintf(w, "%d %s", len(body), r.URL.Query().Get("id"))
			return
		}
		// Chunked, as it isn't known how long it is.
		w.(http.Flusher).Flush()
		fmt.Fprintf(w, "0 %s", r.URL.Query().Get("id"))
	}))
	roots := x509.NewCertPool()
	roots.AddCert(directory.Certificate())
	to := directory.Listener.Addr().String()
	p := proxy.New(proxy.Config{
		Resolver: anywhere{},
		Roots:    roots,
		Connect: func(ctx context.Context, network, _ string) (net.Conn, error) {
			return new(net.Dialer).DialContext(ctx, network, to)
		},
		Log: log.New(quiet{}, "", log.LstdFlags),
	})
	listener, err := proxy.Listen("127.0.0.1:0")
	if err != nil {
		log.Fatal(err)
	}
	go proxy.Server(p).Serve(taps{listener})

	runs, _ := strconv.Atoi(os.Getenv("RUNS"))
	runs = max(runs, 1)
	arguments := append([]string{strconv.Itoa(listener.Addr().(*net.TCPAddr).Port)}, os.Args[2:]...)
	seed, _ := strconv.Atoi(arguments[len(arguments)-1])
	failed := 0
	for run := range runs {
		arguments[len(arguments)-1] = strconv.Itoa(seed + run)
		program := exec.Command(os.Args[1], arguments...)
		said, err := program.CombinedOutput()
		if err != nil || runs == 1 {
			fmt.Printf("%sseed %d ended with %v\n", said, seed+run, err)
		}
		if err != nil {
			failed++
		}
	}
	// It has to close first after an answer that it can't finish. Any other is worth a look.
	fmt.Printf("%d of %d runs failed; proxy: %d connections, of which it closed %d first; %d requests reached the directory, which cut %d answers\n",
		failed, runs, opened.Load(), closedHere.Load(), asked.Load(), cut.Load())
	if failed > 0 || asked.Load() == 0 {
		os.Exit(1)
	}
}
