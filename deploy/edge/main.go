//go:build cloudflared

// Command edge takes Cloudflare's place in a test, with the real cloudflared on the other side: that connects to this
// program and nothing else, so no tunnel is opened. Build it with deploy/edge/build, which uses cloudflared's own code for
// what the two say to each other.
//
//	edge ca DIR                                          make DIR/ca.pem and DIR/key.pem, for this test only
//	edge quick                                           what api.trycloudflare.com answers, with a name that nobody has
//	edge serve DIR CREDENTIALS SOCKET [MOST [ADDRESS]]   accept cloudflared at ADDRESS (127.0.0.1:7844), and visitors at SOCKET
//	edge egress SOCKET NAME=SOCKET..                     the egress proxy's place: these names lead to those sockets (* is any other)
//
// It takes the tunnel whose secret is in the file CREDENTIALS, and refuses others. MOST is how many requests may be under
// way, 200 for a quick tunnel; the next gets a 429. As with the other stand-in (tools edge), Test-Visitor says which address
// the visitor has, and what he writes into CF-Connecting-IP himself gets through, which Cloudflare wouldn't let happen.
// While there is a file DIR/uplink with a number in it, the way from cloudflared has so many bytes a second.
// If there is a file DIR/config.json, each connection gets it as the tunnel's configuration, as from Cloudflare's dashboard for a cloudflared that has only a token.
package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/http"
	"net/http/httputil"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/google/uuid"
	"golang.org/x/net/http2"

	"github.com/cloudflare/cloudflared/connection"
	"github.com/cloudflare/cloudflared/tunnelrpc"
	"github.com/cloudflare/cloudflared/tunnelrpc/pogs"
)

// The name that cloudflared asks for, whatever address it was given.
const serverName = "h2.cftunnel.com"

func main() {
	log.SetFlags(log.LstdFlags)
	log.SetPrefix("edge: ")
	var err error
	switch {
	case len(os.Args) == 3 && os.Args[1] == "ca":
		err = makeCA(os.Args[2])
	case len(os.Args) == 2 && os.Args[1] == "quick":
		err = quick()
	case len(os.Args) >= 3 && os.Args[1] == "egress":
		err = egress(os.Args[2], os.Args[3:])
	case len(os.Args) >= 5 && len(os.Args) <= 7 && os.Args[1] == "serve":
		most, address := int64(1<<40), "127.0.0.1:7844"
		if len(os.Args) > 5 {
			most, err = strconv.ParseInt(os.Args[5], 10, 64)
		}
		if len(os.Args) > 6 {
			address = os.Args[6]
		}
		if err == nil {
			err = serve(os.Args[2], os.Args[3], os.Args[4], most, address)
		}
	default:
		err = errors.New("usage: edge ca DIR | quick | serve DIR CREDENTIALS SOCKET [MOST [ADDRESS]] | egress SOCKET NAME=SOCKET..")
	}
	if err != nil {
		log.Fatal(err)
	}
}

func makeCA(folder string) error {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return err
	}
	paper := &x509.Certificate{
		SerialNumber: big.NewInt(time.Now().UnixNano()), Subject: pkix.Name{CommonName: "a test's edge"}, DNSNames: []string{serverName, "probe.cftunnel.com"},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(24 * time.Hour), IsCA: true, BasicConstraintsValid: true,
		KeyUsage: x509.KeyUsageCertSign | x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	signed, err := x509.CreateCertificate(rand.Reader, paper, paper, &key.PublicKey, key)
	if err != nil {
		return err
	}
	secret, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(folder, "ca.pem"), pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: signed}), 0o644); err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(folder, "key.pem"), pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: secret}), 0o600)
}

// quick has the fields of cloudflared's QuickTunnelResponse.
func quick() error {
	secret := make([]byte, 32)
	rand.Read(secret)
	return json.NewEncoder(os.Stdout).Encode(map[string]any{"success": true, "errors": []any{}, "result": map[string]any{
		"id": uuid.New(), "name": "qt-stand-in", "hostname": "stand-in-" + strings.ToLower(rand.Text()[:12]) + ".trycloudflare.com",
		"account_tag": strings.Repeat("0", 32), "secret": secret,
	}})
}

// listen makes a socket where a burst of a test finds room. Go's own number for the queue is what the kernel's settings say.
func listen(path string) (net.Listener, error) {
	os.Remove(path)
	l, err := net.Listen("unix", path)
	if err != nil {
		return nil, err
	}
	if raw, err := l.(*net.UnixListener).SyscallConn(); err == nil {
		raw.Control(func(fd uintptr) { syscall.Listen(int(fd), 4096) })
	}
	return l, os.Chmod(path, 0o666)
}

func egress(socket string, names []string) error {
	known := map[string]string{}
	for _, one := range names {
		name, path, _ := strings.Cut(one, "=")
		known[name] = path
	}
	l, err := listen(socket)
	if err != nil {
		return err
	}
	return http.Serve(l, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/dns/txt" {
			w.Header().Set("Content-Type", "application/json")
			io.WriteString(w, `{"records":[]}`)
			return
		}
		path, ok := known[r.URL.Hostname()]
		if !ok {
			path, ok = known["*"]
		}
		if !ok || r.URL.Scheme != "https" {
			w.Header().Set("Egress-Error", "no-such-name")
			w.WriteHeader(http.StatusBadGateway)
			return
		}
		proxy := &httputil.ReverseProxy{
			Rewrite: func(p *httputil.ProxyRequest) { p.Out.URL.Scheme, p.Out.Host = "http", r.URL.Host },
			Transport: &http.Transport{DisableKeepAlives: true, DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
				return new(net.Dialer).DialContext(ctx, "unix", path)
			}},
		}
		log.Print("for the server: ", r.Method, " ", r.URL)
		proxy.ServeHTTP(w, r)
	}))
}

type edge struct {
	tunnel  connection.Credentials
	config  []byte // or none
	most    int64
	open    atomic.Int64
	mu      sync.Mutex
	tunnels []*http2.ClientConn
}

func serve(folder, credentials, socket string, most int64, address string) error {
	e := &edge{most: most}
	e.config, _ = os.ReadFile(filepath.Join(folder, "config.json"))
	text, err := os.ReadFile(credentials)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(text, &e.tunnel); err != nil {
		return err
	}
	if host, _, err := net.SplitHostPort(address); err != nil || !net.ParseIP(host).IsLoopback() {
		return errors.New("this listens on loopback only")
	}
	paper, err := tls.LoadX509KeyPair(filepath.Join(folder, "ca.pem"), filepath.Join(folder, "key.pem"))
	if err != nil {
		return err
	}
	plain, err := net.Listen("tcp", address)
	if err != nil {
		return err
	}
	tunnels := tls.NewListener(uplinks{plain, filepath.Join(folder, "uplink")}, &tls.Config{Certificates: []tls.Certificate{paper}})
	visitors, err := listen(socket)
	if err != nil {
		return err
	}
	log.Print("ready")
	go func() { log.Fatal(http.Serve(visitors, http.HandlerFunc(e.visit))) }()
	for {
		c, err := tunnels.Accept()
		if err != nil {
			return err
		}
		go e.take(c)
	}
}

// uplinks stands for what lies between cloudflared and Cloudflare. While the file says a number, so many bytes a second get through, and in front of
// that 4 MB may wait in order: as much as the host's socket holds, to which the rootless Docker's network copies all that a container sends.
type uplinks struct {
	net.Listener
	file string
}

type uplink struct {
	net.Conn
	waiting chan []byte
	rest    []byte
	file    string
	free    time.Time
}

func (u uplinks) Accept() (net.Conn, error) {
	c, err := u.Listener.Accept()
	if err != nil {
		return nil, err
	}
	const piece = 16 << 10
	link := &uplink{Conn: c, waiting: make(chan []byte, 4<<20/piece), file: u.file}
	go func() {
		defer close(link.waiting)
		for {
			part := make([]byte, piece)
			n, err := c.Read(part)
			if n > 0 {
				link.waiting <- part[:n]
			}
			if err != nil {
				return
			}
		}
	}()
	return link, nil
}

func (u *uplink) Read(p []byte) (int, error) {
	if len(u.rest) == 0 {
		part, ok := <-u.waiting
		if !ok {
			return 0, io.EOF
		}
		if text, err := os.ReadFile(u.file); err == nil {
			if rate, _ := strconv.ParseFloat(strings.TrimSpace(string(text)), 64); rate > 0 {
				if now := time.Now(); u.free.Before(now.Add(-20 * time.Millisecond)) {
					u.free = now.Add(-20 * time.Millisecond)
				}
				u.free = u.free.Add(time.Duration(float64(len(part)) / rate * float64(time.Second)))
				time.Sleep(time.Until(u.free))
			}
		}
		u.rest = part
	}
	n := copy(p, u.rest)
	u.rest = u.rest[n:]
	return n, nil
}

type both struct {
	io.Reader
	io.WriteCloser
}

// take makes a tunnel of a connection: the first request asks cloudflared to say who it is.
func (e *edge) take(c net.Conn) {
	defer c.Close()
	if err := c.(*tls.Conn).Handshake(); err != nil {
		log.Print("no tunnel: ", err)
		return
	}
	// Or it would ask for gzip in the visitor's name, and not see that it got it: cloudflared wraps the origin's headers in one of its own.
	peer, err := (&http2.Transport{DisableCompression: true}).NewClientConn(c)
	if err != nil {
		log.Print("no tunnel: ", err)
		return
	}
	body, words := io.Pipe()
	r, _ := http.NewRequest("GET", "https://edge/", body)
	r.Header.Set(connection.InternalUpgradeHeader, connection.ControlStreamUpgrade)
	answer, err := peer.RoundTrip(r)
	if err != nil {
		log.Print("no tunnel: ", err)
		return
	}
	registration := &registration{edge: e, peer: peer}
	err = tunnelrpc.NewRegistrationServer(registration).Serve(context.Background(), both{answer.Body, words})
	registration.UnregisterConnection(context.Background())
	log.Print("a tunnel's connection ended: ", err)
}

type registration struct {
	edge *edge
	peer *http2.ClientConn
}

func (r *registration) RegisterConnection(_ context.Context, auth pogs.TunnelAuth, id uuid.UUID, index byte, options *pogs.ConnectionOptions) (*pogs.ConnectionDetails, error) {
	known := r.edge.tunnel
	if id != known.TunnelID || auth.AccountTag != known.AccountTag || !bytes.Equal(auth.TunnelSecret, known.TunnelSecret) || len(auth.TunnelSecret) == 0 {
		log.Printf("refused tunnel %s", id)
		return nil, errors.New("Unauthorized: Invalid tunnel secret")
	}
	log.Printf("connection %d of tunnel %s, cloudflared %s", index, id, options.Client.Version)
	r.edge.mu.Lock()
	r.edge.tunnels = append(r.edge.tunnels, r.peer)
	r.edge.mu.Unlock()
	if r.edge.config != nil {
		go r.configure()
	}
	return &pogs.ConnectionDetails{UUID: uuid.New(), Location: "test"}, nil
}

// configure says to cloudflared where the names lead.
func (r *registration) configure() {
	// cloudflared takes one only if its number is higher than that of the last.
	q, _ := http.NewRequest("POST", "https://edge/", strings.NewReader(fmt.Sprintf(`{"version":%d,"config":%s}`, time.Now().Unix(), r.edge.config)))
	q.Header.Set(connection.InternalUpgradeHeader, connection.ConfigurationUpdate)
	answer, err := r.peer.RoundTrip(q)
	if err != nil {
		log.Print("no configuration: ", err)
		return
	}
	defer answer.Body.Close()
	said, _ := io.ReadAll(answer.Body)
	log.Printf("the configuration: %d %s", answer.StatusCode, said)
}

func (r *registration) UnregisterConnection(context.Context) {
	r.edge.mu.Lock()
	defer r.edge.mu.Unlock()
	for i, one := range r.edge.tunnels {
		if one == r.peer {
			r.edge.tunnels = append(r.edge.tunnels[:i], r.edge.tunnels[i+1:]...)
			return
		}
	}
}

func (r *registration) UpdateLocalConfiguration(context.Context, []byte) error { return nil }

func (e *edge) next() *http2.ClientConn {
	e.mu.Lock()
	defer e.mu.Unlock()
	if len(e.tunnels) == 0 {
		return nil
	}
	first := e.tunnels[0]
	e.tunnels = append(e.tunnels[1:], first)
	return first
}

func (e *edge) visit(w http.ResponseWriter, r *http.Request) {
	defer e.open.Add(-1)
	// An answer goes out though the request's body is still coming. Otherwise Go reads that first.
	http.NewResponseController(w).EnableFullDuplex()
	if e.open.Add(1) > e.most {
		http.Error(w, "edge: too many requests under way", http.StatusTooManyRequests)
		return
	}
	peer := e.next()
	if peer == nil {
		http.Error(w, "edge: error 1033", 530)
		return
	}
	visitor := r.Header.Get("Test-Visitor")
	if visitor == "" {
		visitor = "203.0.113.1"
	}
	header := r.Header.Clone()
	header.Del("Test-Visitor")
	isSocket := strings.EqualFold(header.Get("Upgrade"), "websocket")
	for _, name := range append(strings.Split(header.Get("Connection"), ","), "Connection", "Upgrade", "Keep-Alive", "Proxy-Connection", "Transfer-Encoding", "Te") {
		header.Del(strings.TrimSpace(name))
	}
	header.Add("CF-Connecting-IP", visitor)
	header.Set("X-Forwarded-For", strings.Join(append(r.Header.Values("X-Forwarded-For"), visitor), ", "))
	header.Set("X-Forwarded-Proto", "https")
	header.Set("Cf-Ray", "0000000000000000-TST")

	out := r.Clone(r.Context())
	// Close would be about the connection with cloudflared.
	out.RequestURI, out.Header, out.Close = "", header, false
	out.URL.Scheme, out.URL.Host = "https", r.Host
	if r.ContentLength != 0 {
		// Through a pipe, since r.Body can't be closed while somebody waits for more of it. A request that has its answer would then keep its place.
		body, rest := io.Pipe()
		out.Body = body
		go func() {
			_, err := io.Copy(rest, r.Body)
			rest.CloseWithError(err)
		}()
	}
	var words *io.PipeWriter
	if isSocket {
		header.Set(connection.InternalUpgradeHeader, connection.WebsocketUpgrade)
		out.Body, words = io.Pipe()
		out.ContentLength = -1
	}
	answer, err := peer.RoundTrip(out)
	if err != nil {
		if r.Context().Err() == nil {
			log.Print("no answer: ", err)
		}
		http.Error(w, "edge: error 502", http.StatusBadGateway)
		return
	}
	defer answer.Body.Close()
	fields, err := connection.DeserializeHeaders(answer.Header.Get(connection.ResponseUserHeaders))
	if err != nil {
		log.Print("the headers can't be read: ", err)
	}
	if isSocket && answer.StatusCode == http.StatusOK {
		join(w, answer, fields, words)
		return
	}
	for _, field := range fields {
		w.Header().Add(field.Name, field.Value)
	}
	w.WriteHeader(answer.StatusCode)
	control := http.NewResponseController(w)
	control.Flush()
	piece := make([]byte, 32<<10)
	for {
		n, err := answer.Body.Read(piece)
		if n > 0 {
			if _, err := w.Write(piece[:n]); err != nil {
				return
			}
			control.Flush()
		}
		if err == io.EOF {
			return
		}
		if err != nil {
			// The visitor must not take what he has for the whole.
			panic(http.ErrAbortHandler)
		}
	}
}

// join connects a WebSocket's two ends.
func join(w http.ResponseWriter, answer *http.Response, fields []connection.HTTPHeader, words *io.PipeWriter) {
	c, buffered, err := http.NewResponseController(w).Hijack()
	if err != nil {
		log.Print(err)
		return
	}
	defer c.Close()
	fmt.Fprint(buffered, "HTTP/1.1 101 Switching Protocols\r\n")
	for _, field := range fields {
		fmt.Fprintf(buffered, "%s: %s\r\n", field.Name, field.Value)
	}
	fmt.Fprint(buffered, "\r\n")
	buffered.Flush()
	go func() {
		io.Copy(words, buffered)
		words.Close()
		answer.Body.Close()
	}()
	io.Copy(c, answer.Body)
}
