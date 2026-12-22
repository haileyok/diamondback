// Command tools holds what deploy/ needs inside containers and that isn't part of
// the running server. It is never in the server's image.
//
//	tools init DIR DATA                  make the secrets, on the first start only
//	tools ask [-admin FILE] [-unix SOCKET] [-H 'K: V'] METHOD URL [BODY]
//	tools listen ADDRESS TEXT            a canary: answers TEXT to whoever connects
//	tools attack NAME [ARGUMENTS]        see attack.go
//	tools show FILE                      a secret, for the owner
//	tools put FILE                       writes what comes in, readable by its user only
//	tools edge ADDRESS SOCKET            takes cloudflared's place in a test
//	tools identity DIR                   serves DIR/did.json and DIR/atproto-did at DIR/http.sock, see account.go
//	tools account [switches]             makes an account with a did:web of its own, or a did:plc, see account.go
//	tools end-did [switches]             ends such a did:plc for good, see directory.go
//	tools public FILE                    the did:key of the server's rotation key
//	tools drop FILE..                    takes away what `put` has written
//	tools sweep SOCKET HOST METHOD...    see sweep.go
//	tools empty DIR                      after an attempt that filled it
//	tools lift DIR NAME                  what stands in DIR/NAME goes up into DIR, see lift
//	tools pinned FIRST-LAST,.. ARGUMENTS the same program, on these CPUs only
package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"flag"
	"fmt"
	"io"
	"io/fs"
	"log"
	"net"
	"net/http"
	"net/http/httputil"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

func main() {
	log.SetFlags(0)
	log.SetPrefix("tools: ")
	if len(os.Args) < 2 {
		log.Fatal("which tool?")
	}
	name, rest := os.Args[1], os.Args[2:]
	var err error
	switch name {
	case "init":
		err = initialize(rest)
	case "ask":
		err = ask(rest)
	case "listen":
		err = listen(rest)
	case "attack":
		os.Exit(attack(rest))
	case "put":
		var text []byte
		if text, err = io.ReadAll(os.Stdin); err == nil && len(text) > 0 {
			os.Remove(rest[0] + ".new")
			// In one step: tools identity may be reading the old one.
			if err = keep(rest[0]+".new", text); err == nil {
				err = os.Rename(rest[0]+".new", rest[0])
			}
		}
	case "show":
		var text []byte
		text, err = os.ReadFile(strings.Join(rest, ""))
		os.Stdout.Write(text)
	case "edge":
		err = edge(rest)
	case "identity":
		err = identity(rest)
	case "account":
		err = account(rest)
	case "end-did":
		err = endDID(rest)
	case "public":
		err = public(rest)
	case "drop":
		for _, file := range rest {
			if wrong := os.Remove(file); !errors.Is(wrong, fs.ErrNotExist) {
				err = errors.Join(err, wrong)
			}
		}
	case "sweep":
		err = sweep(rest)
	case "empty":
		err = empty(rest)
	case "lift":
		err = lift(rest)
	case "pinned":
		err = pinned(rest)
	default:
		err = errors.New("there is no such tool")
	}
	if err != nil {
		log.Fatal(err)
	}
}

// The files that the server reads. Each is 32 random bytes as hex.
var secrets = []string{"rotation-key", "session-secret", "admin-password"}

// initialize never replaces anything. Where there is data already, a secret that
// is missing is a disaster and not a first start: with another rotation key the
// server could never again change the DIDs that it made.
func initialize(args []string) error {
	if len(args) != 2 {
		return errors.New("usage: init DIR DATA")
	}
	var missing []string
	for _, name := range secrets {
		if _, err := os.Lstat(filepath.Join(args[0], name)); errors.Is(err, fs.ErrNotExist) {
			missing = append(missing, name)
		} else if err != nil {
			return err
		}
	}
	if len(missing) == 0 {
		log.Print("the secrets are there")
		return nil
	}
	if found, err := os.ReadDir(args[1]); err != nil {
		return err
	} else if len(found) > 0 {
		return fmt.Errorf("%s has data, but %s missing: restore it from the backup", args[1], strings.Join(missing, ", "))
	}
	if len(missing) != len(secrets) {
		return fmt.Errorf("only some secrets are there; missing: %s", strings.Join(missing, ", "))
	}
	for _, name := range missing {
		key := make([]byte, 32)
		rand.Read(key)
		key[0] &= 0x7f // as a number it is below the order of both curves
		f, err := os.OpenFile(filepath.Join(args[0], name), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o400)
		if err != nil {
			return err
		}
		if _, err := f.WriteString(hex.EncodeToString(key) + "\n"); err != nil {
			return err
		}
		if err := errors.Join(f.Sync(), f.Close()); err != nil {
			return err
		}
	}
	log.Print("made ", strings.Join(missing, ", "))
	return nil
}

// keep makes a file whose content is on the disk when it returns.
func keep(file string, text []byte) error {
	f, err := os.OpenFile(file, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o400)
	if err != nil {
		return err
	}
	_, err = f.Write(text)
	return errors.Join(err, f.Sync(), f.Close())
}

type headers http.Header

func (h headers) String() string { return "" }
func (h headers) Set(s string) error {
	k, v, ok := strings.Cut(s, ":")
	if !ok {
		return errors.New("want Name: value")
	}
	http.Header(h).Add(k, strings.TrimSpace(v))
	return nil
}

// ask prints an answer as it came. Its exit status is 0 for 2xx.
func ask(args []string) error {
	f := flag.NewFlagSet("ask", flag.ExitOnError)
	admin := f.String("admin", "", "file with the admin password")
	socket := f.String("unix", "", "connect to this socket instead")
	proxy := f.String("proxy", "", "address or socket of the egress proxy: the URL is sent to it whole")
	send := headers{}
	f.Var(send, "H", "header")
	f.Parse(args)
	if f.NArg() < 2 {
		return errors.New("usage: ask METHOD URL [BODY]")
	}
	r, err := http.NewRequest(f.Arg(0), f.Arg(1), strings.NewReader(f.Arg(2)))
	if err != nil {
		return err
	}
	r.Header = http.Header(send)
	if f.Arg(2) != "" && r.Header.Get("Content-Type") == "" {
		r.Header.Set("Content-Type", "application/json")
	}
	if *admin != "" {
		password, err := os.ReadFile(*admin)
		if err != nil {
			return err
		}
		r.SetBasicAuth("admin", strings.TrimSpace(string(password)))
	}
	dial := func(ctx context.Context, network, address string) (net.Conn, error) {
		if *socket != "" {
			network, address = "unix", *socket
		}
		if *proxy != "" {
			address = *proxy
		}
		return new(net.Dialer).DialContext(ctx, network, address)
	}
	var answer *http.Response
	if *proxy != "" {
		// Go would send CONNECT for https.
		network := "tcp"
		if strings.HasPrefix(*proxy, "/") {
			network = "unix"
		}
		connection, err := dial(context.Background(), network, "")
		if err != nil {
			return err
		}
		defer connection.Close()
		if answer, err = overProxy(connection, r); err != nil {
			return err
		}
	} else {
		client := http.Client{Transport: &http.Transport{DialContext: dial, Proxy: nil}, Timeout: 60 * time.Second,
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
		if answer, err = client.Do(r); err != nil {
			return err
		}
	}
	defer answer.Body.Close()
	fmt.Println(answer.Status)
	answer.Header.Write(os.Stdout)
	fmt.Println()
	if _, err := io.Copy(os.Stdout, answer.Body); err != nil {
		return err
	}
	fmt.Println()
	if answer.StatusCode/100 != 2 {
		os.Exit(1)
	}
	return nil
}

func listen(args []string) error {
	if len(args) != 2 {
		return errors.New("usage: listen ADDRESS TEXT")
	}
	l, err := net.Listen("tcp", args[0])
	if err != nil {
		return err
	}
	log.Print("ready")
	for {
		c, err := l.Accept()
		if err != nil {
			return err
		}
		go func() {
			defer c.Close()
			c.SetDeadline(time.Now().Add(5 * time.Second))
			io.Copy(c, bytes.NewReader([]byte(args[1]+"\n")))
		}()
	}
}

// pinned is for the attempts that run without the sandbox: they burn CPUs too.
func pinned(args []string) error {
	var mask [16]uint64
	for _, part := range strings.Split(args[0], ",") {
		var from, to int
		if _, err := fmt.Sscanf(part, "%d-%d", &from, &to); err != nil {
			return err
		}
		for ; from <= to; from++ {
			mask[from/64] |= 1 << (from % 64)
		}
	}
	runtime.LockOSThread()
	if _, _, e := syscall.RawSyscall(syscall.SYS_SCHED_SETAFFINITY, 0, unsafe.Sizeof(mask), uintptr(unsafe.Pointer(&mask))); e != 0 {
		return e
	}
	return syscall.Exec("/proc/self/exe", append([]string{"tools"}, args[1:]...), os.Environ())
}

func empty(args []string) error {
	entries, err := os.ReadDir(args[0])
	for _, entry := range entries {
		err = errors.Join(err, os.RemoveAll(filepath.Join(args[0], entry.Name())))
	}
	return err
}

// lift puts what a restore has made in DIR/NAME into DIR itself: a volume can't be made anew under its name. It says what DIR was: `lifted`, or `empty`, or `full` of something else.
// If it is cut off, the next one goes on. Half a restore, NAME.unfinished, counts as nothing, as a restore goes on with that.
func lift(args []string) error {
	if len(args) != 2 {
		return errors.New("usage: lift DIR NAME")
	}
	dir, name := args[0], args[1]
	there, err := os.ReadDir(filepath.Join(dir, name))
	if errors.Is(err, fs.ErrNotExist) {
		all, err := os.ReadDir(dir)
		for _, one := range all {
			if one.Name() != name+".unfinished" {
				fmt.Println("full")
				return err
			}
		}
		fmt.Println("empty")
		return err
	}
	for _, one := range there {
		if err == nil {
			err = os.Rename(filepath.Join(dir, name, one.Name()), filepath.Join(dir, one.Name()))
		}
	}
	if err == nil {
		err = os.Remove(filepath.Join(dir, name))
	}
	if folder, wrong := os.Open(dir); err == nil && wrong == nil {
		err = errors.Join(folder.Sync(), folder.Close())
	}
	if err == nil {
		fmt.Println("lifted")
	}
	return err
}

// edge does what cloudflared does with a request, as far as the server can tell:
// it is an HTTP/1.1 client with a pool of connections, made with the same library,
// that says in two headers who the visitor is. A test names the visitor itself.
func edge(args []string) error {
	if len(args) != 2 {
		return errors.New("usage: edge ADDRESS SOCKET")
	}
	host, _, err := net.SplitHostPort(args[0])
	if err != nil || !net.ParseIP(host).IsLoopback() {
		return errors.New("this listens on loopback only")
	}
	proxy := &httputil.ReverseProxy{
		Rewrite: func(r *httputil.ProxyRequest) {
			visitor := r.In.Header.Get("Test-Visitor")
			if visitor == "" {
				visitor = "203.0.113.1"
			}
			r.Out.URL.Scheme, r.Out.URL.Host, r.Out.Host = "http", "server", r.In.Host
			r.Out.Header.Del("Test-Visitor")
			// Cloudflare refuses a request that has this already. Here both arrive, which is the worst that could happen.
			r.Out.Header.Add("CF-Connecting-IP", visitor)
			// Cloudflare appends to what the visitor sent.
			r.Out.Header.Set("X-Forwarded-For", strings.Join(append(r.In.Header.Values("X-Forwarded-For"), visitor), ", "))
			r.Out.Header.Set("X-Forwarded-Proto", "https")
		},
		Transport: &http.Transport{
			DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
				return new(net.Dialer).DialContext(ctx, "unix", args[1])
			},
			MaxIdleConnsPerHost: 100, IdleConnTimeout: 90 * time.Second, DisableCompression: true,
		},
		FlushInterval: -1,
	}
	// Cloudflare waits for the whole request body before it opens a connection to the origin, so a half-sent body never
	// reaches us through the real tunnel. With EDGE_WHOLE_BODY the stand-in does the same, so the sandbox's numbers say
	// something about the real way. Without it (the default) it streams, which is the worst case for the origin.
	var handler http.Handler = proxy
	if os.Getenv("EDGE_WHOLE_BODY") != "" {
		handler = wholeBody(proxy)
	}
	log.Print("ready")
	return http.ListenAndServe(args[0], handler)
}

// wholeBody reads each request's body in full before the inner handler sees it, as Cloudflare does. A body that never
// finishes blocks here and never reaches the origin.
func wholeBody(inner http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Body != nil {
			body, err := io.ReadAll(r.Body)
			r.Body.Close()
			if err != nil {
				http.Error(w, "the body didn't arrive", http.StatusBadRequest)
				return
			}
			r.Body = io.NopCloser(bytes.NewReader(body))
			r.ContentLength = int64(len(body))
			r.Header.Set("Content-Length", strconv.Itoa(len(body)))
			r.Header.Del("Transfer-Encoding")
			r.TransferEncoding = nil
		}
		inner.ServeHTTP(w, r)
	})
}
