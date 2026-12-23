// Package proxy is diamondback's way out to the internet. The server has no TLS
// of its own (docs/ARCHITECTURE.md, decision 2), so it sends plain HTTP to this
// proxy on loopback and names the real target in the request line:
//
//	GET https://plc.directory/did:plc:abc HTTP/1.1
//	Host: plc.directory
//	Egress-Timeout-Ms: 3000
//	Egress-Max-Body: 524288
//	Egress-Redirects: 3
//
// The proxy resolves the name, refuses every address that isn't public, does TLS
// with the system's roots, and passes the answer on. Redirects are the caller's
// business unless it asks for some to be followed, and each hop is checked like
// the first.
//
// An answer that this proxy made itself, because there was none from the target,
// is a 502, 503 or 504 with an Egress-Error header, whose value is one of the Err
// constants. A target can't forge that header: it is removed from its answer, and
// its interim answers (1xx) and trailers aren't passed on at all.
//
// GET /dns/txt?name=N answers with the TXT records of N, for handles. That is a
// request to the proxy itself, and as a client of a proxy always sends a whole
// URL, it may also be written http://egress/dns/txt?name=N.
//
// GET /state, or http://egress/state, says how it is (State).
//
// A request with an Egress-Storage header may go to the one place that Config.Storage names (storage.go).
//
// POST /mail, or http://egress/mail, with {"from":..,"to":..,"subject":..,
// "text":..} sends a mail by the server that Config.Mail names, and answers 204
// once that has taken it.
package proxy

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httputil"
	"net/netip"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
	"unicode"
)

// What Egress-Error can say.
const (
	ErrTarget   = "bad-target"        // not https, no host, or credentials in the URL
	ErrName     = "no-such-name"      // the name doesn't exist, or has no address
	ErrDNS      = "dns-failure"       // the lookup itself failed
	ErrAddress  = "forbidden-address" // private, loopback, link-local, ...
	ErrConnect  = "connect-failure"
	ErrTLS      = "tls-failure"
	ErrTimeout  = "timeout"
	ErrTooLarge = "too-large"
	ErrRedirect = "bad-redirect"
	ErrUpstream = "upstream-failure" // it closed the connection, or didn't speak HTTP
	ErrBusy     = "busy"             // as many requests are under way as may be (Places). Nobody was asked
	ErrNoMail   = "no-mail-server"   // none is configured
	ErrMail     = "mail-refused"     // the mail server answered, and doesn't take this mail
	// It takes none from us, as with a wrong password.
	ErrMailServer = "mail-server-refused"
	// It said that nobody has this address.
	ErrNoMailbox = "no-such-mailbox"
)

const (
	defaultTimeout = 10 * time.Second
	maxTimeout     = 5 * time.Minute
	maxRedirects   = 10
	connectTimeout = 5 * time.Second
	// For name, addresses and TLS together, or until the request ends, whichever is sooner.
	dialTimeout = 10 * time.Second
	// How many of a name's addresses are tried. Whoever has the name says how many there are, and that can be thousands.
	maxAddresses = 4
	// Of an answer's head: as many bytes as undici takes, the reference's client, and as many lines as anybody would need. The shortest lines
	// take a hundred times their length in memory, and twice, as the answer is a copy.
	maxHead      = 16 << 10
	maxHeadLines = 200
	// Of each connection to a target, in either direction. The kernel would let it grow to megabytes, and an answer that its reader doesn't fetch fills it.
	socketBuffer = 128 << 10
)

// Failure is why there is no answer from the target.
type Failure struct {
	Code string
	Err  error
}

func (f *Failure) Error() string { return f.Code + ": " + f.Err.Error() }
func (f *Failure) Unwrap() error { return f.Err }

func fail(code, format string, args ...any) error {
	return &Failure{code, fmt.Errorf(format, args...)}
}

// Resolver is the part of net.Resolver that the proxy uses.
type Resolver interface {
	LookupNetIP(ctx context.Context, network, host string) ([]netip.Addr, error)
	LookupTXT(ctx context.Context, name string) ([]string, error)
}

// Config has no switch that turns the address check off. Tests replace Connect,
// which runs after it.
type Config struct {
	Resolver Resolver       // default: net.DefaultResolver
	Roots    *x509.CertPool // default: the system's, or SSL_CERT_FILE
	Log      *log.Logger    // default: none
	// ReadOnly are hosts that get only GET and HEAD, with all names below them.
	ReadOnly []string
	// Only are all requests that there may be, if there is one at all in here.
	Only []Rule
	// Home says which public address this machine has itself, or none if nobody knows. It is refused like a private one: the home's router may
	// answer there to somebody who comes from inside. As long as nobody knows it, nothing goes out by the rule for any host, and without rules it isn't refused. Default: not asked.
	Home func() netip.Addr
	// NoCrawl refuses each request that asks a relay to come and read (com.atproto.sync.requestCrawl), unless one of Only names it.
	NoCrawl bool
	// Places are how many requests may be under way at once. Default: Places{}'s own.
	Places Places
	// Writes are how many requests go out in an hour by a rule for one DID in a directory, whatever became of them. Default 20.
	Writes int
	// Mails are how many go out in an hour and in a day. Default: there is no limit.
	Mails Mails
	// Ledger is a file in which this proxy keeps when each of these went out, so that whoever starts anew counts on. Default: none, and then a new start begins with nothing.
	Ledger string
	// Pace is how often a host is asked that has a rule for all of /xrpc/, an AppView, and how often a relay is asked to come. Default: Pace{}'s own.
	Pace Pace
	// Connect opens a connection to an address that has passed the check.
	Connect func(ctx context.Context, network, address string) (net.Conn, error)
	// Mail is the way out for POST /mail. Default: none.
	Mail *MailServer
	// Storage is where the server's backups go, if that is no public address or has no TLS, such as a bucket at home.
	// Only requests that say so get there (storage.go). Default: none, and then backups go out as everything else does.
	Storage *url.URL
	// ConnectStorage opens a connection to it, wherever it is.
	ConnectStorage func(ctx context.Context, network, address string) (net.Conn, error)
	// ConnectMail opens a connection to it, wherever it is: whoever runs the
	// proxy has named it.
	ConnectMail func(ctx context.Context, network, address string) (net.Conn, error)
}

// Proxy is an http.Handler. Serve it on loopback only.
type Proxy struct {
	cfg       Config
	tls       *tls.Config
	transport *http.Transport
	forward   *httputil.ReverseProxy
	storage   *httputil.ReverseProxy
	rooms     rooms
	held      weights
	ledger    *ledger
	paces     paces
}

func New(cfg Config) *Proxy {
	if cfg.Resolver == nil {
		cfg.Resolver = net.DefaultResolver
	}
	if cfg.Connect == nil {
		// Checks the address again in the kernel's own terms, just before the
		// connect: whatever happens above, no socket goes to a private address.
		d := &net.Dialer{Timeout: connectTimeout, Control: func(_, address string, _ syscall.RawConn) error {
			ap, err := netip.ParseAddrPort(address)
			if err != nil || !IsPublic(ap.Addr()) {
				return fail(ErrAddress, "%s is not a public address", address)
			}
			return nil
		}}
		cfg.Connect = d.DialContext
	}
	if cfg.Writes <= 0 {
		cfg.Writes = 20
	}
	cfg.Pace = cfg.Pace.orDefault()
	if cfg.ConnectMail == nil {
		cfg.ConnectMail = (&net.Dialer{Timeout: connectTimeout}).DialContext
	}
	// An answer that ends too soon can't be told to the caller any more: its connection is cut, and only this log has the reason.
	// It names no URL.
	cut := log.New(io.Discard, "", 0)
	if cfg.Log != nil {
		cfg.Log = log.New(oneLine{cfg.Log.Writer()}, cfg.Log.Prefix(), cfg.Log.Flags())
		cut = cfg.Log
	}
	p := &Proxy{cfg: cfg, tls: &tls.Config{MinVersion: tls.VersionTLS12, RootCAs: cfg.Roots}, rooms: rooms{most: cfg.Places.orDefault()}, held: weights{most: maxHeld}}
	var err error
	if p.ledger, err = openLedger(cfg.Ledger, time.Now()); err != nil {
		p.say("%v", err)
	}
	p.transport = &http.Transport{
		Proxy:          nil, // never HTTPS_PROXY: it would skip the checks
		DialTLSContext: p.dialTLS,
		DialContext: func(context.Context, string, string) (net.Conn, error) {
			return nil, fail(ErrTarget, "only https is forwarded")
		},
		DisableCompression:     true, // the caller's Accept-Encoding, and the target's own bytes
		MaxIdleConns:           256,
		MaxIdleConnsPerHost:    64,
		IdleConnTimeout:        60 * time.Second,
		MaxResponseHeaderBytes: maxHead,
	}
	if cfg.Storage != nil {
		p.storage = p.storageProxy(cut)
		p.say("%s", describeStorage(cfg.Storage))
	}
	p.forward = &httputil.ReverseProxy{
		Rewrite:       p.rewrite,
		Transport:     roundTripper{p},
		FlushInterval: -1,
		ErrorHandler: func(w http.ResponseWriter, r *http.Request, err error) {
			p.wrote(r, 0, code(err))
			p.fail(w, r, err)
		},
		ErrorLog: cut,
		ModifyResponse: func(resp *http.Response) error {
			p.wrote(resp.Request, resp.StatusCode, "")
			p.answered(resp.Request.URL.Hostname(), resp.StatusCode)
			resp.Header.Del("Egress-Error")
			return nil
		},
	}
	return p
}

// rewrite takes what is meant for this proxy out of a request.
func (p *Proxy) rewrite(r *httputil.ProxyRequest) {
	r.Out.Host = r.Out.URL.Host
	r.Out.URL.RawQuery = r.In.URL.RawQuery // as sent, also where Go can't parse it
	for name := range r.Out.Header {
		if strings.HasPrefix(name, "Egress-") {
			r.Out.Header.Del(name)
		}
	}
	if _, ok := r.Out.Header["User-Agent"]; !ok {
		r.Out.Header["User-Agent"] = nil // don't add Go's
	}
}

// options are what the Egress-* headers of a request ask for.
type options struct {
	timeout   time.Duration // until the answer's headers
	maxBody   int64         // of the answer; negative if there is no limit
	redirects int
}

type optionsKey struct{}

func parseOptions(h http.Header) (options, error) {
	o := options{defaultTimeout, -1, 0}
	for _, f := range []struct {
		name string
		max  int64
		set  func(int64)
	}{
		{"Egress-Timeout-Ms", maxTimeout.Milliseconds(), func(v int64) { o.timeout = time.Duration(v) * time.Millisecond }},
		{"Egress-Max-Body", 1 << 40, func(v int64) { o.maxBody = v }},
		{"Egress-Redirects", maxRedirects, func(v int64) { o.redirects = int(v) }},
	} {
		text := h.Get(f.name)
		if text == "" {
			continue
		}
		v, err := strconv.ParseInt(text, 10, 64)
		if err != nil || v < 0 || v > f.max {
			return o, fmt.Errorf("%s: want 0 to %d, got %q", f.name, f.max, text)
		}
		f.set(v)
	}
	return o, nil
}

// self is the proxy's own name in a request line. It has no dot, so it can't be
// anybody's on the internet, and https://egress/ is refused like any such name.
const self = "egress"

func isForSelf(r *http.Request) bool {
	if r.Method == http.MethodConnect {
		return false
	}
	u := r.URL
	return !u.IsAbs() || u.Scheme == "http" && strings.EqualFold(u.Host, self) && u.User == nil
}

func (p *Proxy) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if isForSelf(r) {
		p.local(w, r)
		return
	}
	if p.isForStorage(r) {
		p.store(w, r)
		return
	}
	if err := p.checkTarget(r.Method, r.URL); err != nil {
		p.fail(w, r, err)
		return
	}
	if err := p.checkMethod(r); err != nil {
		p.fail(w, r, err)
		return
	}
	o, err := parseOptions(r.Header)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	leave, err := p.enter(r.URL.Hostname())
	if err != nil {
		p.fail(w, r, err)
		return
	}
	defer leave()
	if did := p.written(r.Method, r.URL); did != "" {
		nth, err := p.oneWrite(time.Now())
		if err != nil {
			p.fail(w, r, err)
			return
		}
		// Whoever wants to know which DIDs are there because of this server reads these lines: what follows may be cut off, and then it may have been written.
		p.say("%s: %s is asked to write it, number %d of %d within an hour", did, r.URL.Hostname(), nth, p.cfg.Writes)
	}
	if wait, is := p.tooOften(r, time.Now()); is {
		tooMany(w, wait)
		return
	}
	if r.ContentLength > 0 {
		r.Body = &upload{r.Body, r.ContentLength}
	}
	p.forward.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), optionsKey{}, o)))
}

// upload is a request's body that says itself when it has ended. So nobody has to read once more after the last byte of
// Content-Length to see whether there is more: by then the target may have answered, and the server that we run in may
// have closed the body, as it does when an answer's headers go out.
type upload struct {
	io.ReadCloser
	left int64
}

func (u *upload) Read(b []byte) (int, error) {
	if u.left <= 0 {
		return 0, io.EOF
	}
	n, err := u.ReadCloser.Read(b)
	u.left -= int64(n)
	return n, err
}

// checkMethod keeps everything but GET and HEAD from the hosts in ReadOnly. A
// redirect needs no such check, as only those two are ever redirected.
func (p *Proxy) checkMethod(r *http.Request) error {
	if r.Method == http.MethodGet || r.Method == http.MethodHead || len(p.cfg.ReadOnly) == 0 {
		return nil
	}
	host := strings.TrimRight(strings.ToLower(r.URL.Hostname()), ".")
	for _, c := range []byte(host) {
		// The transport maps such names to ASCII ones, so this could still be any host.
		if c >= 0x80 {
			return fail(ErrTarget, "%s to a name that isn't ASCII", r.Method)
		}
	}
	for _, name := range p.cfg.ReadOnly {
		if host == name || strings.HasSuffix(host, "."+name) {
			return fail(ErrTarget, "%s is only read from here, so there is no %s", name, r.Method)
		}
	}
	return nil
}

func (p *Proxy) checkTarget(method string, u *url.URL) error {
	switch {
	case u.Scheme != "https":
		return fail(ErrTarget, "only https is forwarded, not %q", u.Scheme)
	case u.Hostname() == "":
		return fail(ErrTarget, "no host")
	case u.User != nil:
		return fail(ErrTarget, "credentials in the URL")
	}
	return p.checkRules(method, u)
}

// roundTripper adds the deadline, the redirects and the size limit.
type roundTripper struct{ p *Proxy }

func (t roundTripper) RoundTrip(req *http.Request) (*http.Response, error) {
	o, _ := req.Context().Value(optionsKey{}).(options)
	// The deadline covers name, connection, TLS, redirects and headers. A body
	// may take longer: its reader decides when it has waited enough.
	ctx, cancel := context.WithCancel(bare{req.Context()})
	until := time.Now().Add(o.timeout)
	ctx = context.WithValue(ctx, waitingKey{}, waiting{ctx, until})
	var timedOut atomic.Bool
	timer := time.AfterFunc(o.timeout, func() { timedOut.Store(true); cancel() })

	resp, err := t.follow(req.WithContext(ctx), o.redirects)
	if !timer.Stop() && err == nil {
		resp.Body.Close()
		err = context.DeadlineExceeded
	}
	if err != nil {
		cancel()
		// The connection has the same end, and may meet it before the timer does.
		if timedOut.Load() || errors.Is(err, context.DeadlineExceeded) || !time.Now().Before(until) {
			return nil, fail(ErrTimeout, "no answer within %v", o.timeout)
		}
		return nil, err
	}
	if o.maxBody >= 0 {
		if resp.ContentLength > o.maxBody && req.Method != http.MethodHead {
			resp.Body.Close()
			cancel()
			return nil, fail(ErrTooLarge, "%d bytes, limit %d", resp.ContentLength, o.maxBody)
		}
		resp.Body = &limited{resp.Body, o.maxBody}
	}
	resp.Body = &closer{resp.Body, cancel}
	// Trailers are put into the transport's own Response when the body ends. The
	// forwarder gets a copy, so it never sees them.
	whole := *resp
	whole.Trailer = nil
	return &whole, nil
}

// bare is a context without values. ReverseProxy puts a hook into the context
// that passes each interim answer on with all its headers; the transport doesn't
// find it here, and drops those answers.
type bare struct{ context.Context }

func (bare) Value(any) any { return nil }

// waiting is the request that a connection is made for. The transport hands on a
// context whose end it has taken out, as it would like to have the connection for
// a later request. But then nobody waits for it, and whoever has the name decides
// how long it takes, and how many such connections there are.
type waiting struct {
	request context.Context
	until   time.Time
}

type waitingKey struct{}

func (t roundTripper) follow(req *http.Request, left int) (*http.Response, error) {
	for {
		resp, err := t.p.transport.RoundTrip(req)
		if err == nil {
			lines := 0
			for _, values := range resp.Header {
				lines += len(values)
			}
			if lines > maxHeadLines {
				resp.Body.Close()
				return nil, fail(ErrTooLarge, "%d headers", lines)
			}
		}
		if err != nil || left == 0 || (req.Method != http.MethodGet && req.Method != http.MethodHead) {
			return resp, err
		}
		switch resp.StatusCode {
		case 301, 302, 303, 307, 308:
		default:
			return resp, nil
		}
		location := resp.Header.Get("Location")
		if location == "" {
			return resp, nil
		}
		io.CopyN(io.Discard, resp.Body, 4<<10)
		resp.Body.Close()
		next, err := req.URL.Parse(location)
		if err != nil {
			return nil, fail(ErrRedirect, "to what can't be read")
		}
		err = t.p.checkTarget(req.Method, next)
		// Who is asked by a rule of their own is asked by our server. Another host can't send us there: that would be a question that nobody has counted, for somebody
		// whom nobody has asked who they are.
		if to := plain(next.Hostname()); err == nil && to != plain(req.URL.Hostname()) && len(t.p.cfg.Only) > 0 {
			err = t.p.checkAnybody(to)
		}
		if err != nil {
			// Neither the query nor anything else that a host could write into the log as it likes: a path has no spaces.
			shown := url.URL{Scheme: next.Scheme, Host: next.Host, Path: next.Path, RawPath: next.RawPath}
			return nil, fail(ErrRedirect, "to %s: %w", &shown, err)
		}
		again := req.Clone(req.Context())
		if next.Host != req.URL.Host {
			again.Header.Del("Authorization")
			again.Header.Del("Cookie")
			again.Header.Del("DPoP")
		}
		again.URL, again.Host = next, next.Host
		req = again
		left--
	}
}

// dialTLS is where every connection starts, a redirect's too. It ends with the
// request at the latest, with whatever it was at.
func (p *Proxy) dialTLS(ctx context.Context, network, address string) (net.Conn, error) {
	host, port, err := net.SplitHostPort(address)
	if err != nil {
		return nil, fail(ErrTarget, "%w", err)
	}
	until := time.Now().Add(dialTimeout)
	of, ok := ctx.Value(waitingKey{}).(waiting)
	if !ok {
		return nil, fail(ErrConnect, "nobody waits for this connection")
	}
	if of.until.Before(until) {
		until = of.until
	}
	ctx, cancel := context.WithDeadline(ctx, until)
	defer cancel()
	defer context.AfterFunc(of.request, cancel)()
	if err := of.request.Err(); err != nil {
		return nil, err
	}
	conn, err := p.dial(ctx, network, host, port)
	if err != nil {
		return nil, err
	}
	config := p.tls.Clone()
	config.ServerName = host
	secure := tls.Client(conn, config)
	ctx, stop := context.WithTimeout(ctx, connectTimeout)
	defer stop()
	if err := secure.HandshakeContext(ctx); err != nil {
		conn.Close()
		if errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return nil, fail(ErrTLS, "the handshake took too long")
		}
		return nil, err
	}
	return secure, nil
}

// dial: the name is resolved once, all of its addresses are checked, and the
// connection goes to addresses that were checked, not to the name.
func (p *Proxy) dial(ctx context.Context, network, host, port string) (net.Conn, error) {
	var addrs []netip.Addr
	if ip, err := netip.ParseAddr(host); err == nil {
		addrs = []netip.Addr{ip}
	} else {
		if isLocalName(host) {
			return nil, fail(ErrAddress, "%s is not a public name", host)
		}
		if addrs, err = p.cfg.Resolver.LookupNetIP(ctx, "ip", host); err != nil {
			return nil, dnsFailure(err)
		}
		if len(addrs) == 0 {
			return nil, fail(ErrName, "%s has no address", host)
		}
	}
	// One bad address refuses them all, as in the reference: a name that points
	// at both a public and a private address is an attack, not an accident.
	for _, a := range addrs {
		if !IsPublic(a) {
			return nil, fail(ErrAddress, "%s is %s, which is not a public address", host, a)
		}
		// It isn't named: this log is read by others than the proxy's owner.
		if p.cfg.Home != nil && a.Unmap() == p.cfg.Home() {
			return nil, fail(ErrAddress, "%s has the address of this home", host)
		}
	}
	addrs = some(addrs)
	var last error
	for i, a := range addrs {
		if last = ctx.Err(); last != nil {
			break
		}
		c, err := p.connect(ctx, len(addrs)-i, network, net.JoinHostPort(a.Unmap().String(), port))
		if err == nil {
			return c, nil
		}
		last = err
	}
	var f *Failure
	if errors.As(last, &f) {
		return nil, last
	}
	return nil, fail(ErrConnect, "%w", last)
}

// some of a name's addresses, in the order in which they came. If both families are there the second is of the other one.
func some(addrs []netip.Addr) []netip.Addr {
	isFour := addrs[0].Unmap().Is4()
	tried := append(make([]netip.Addr, 0, maxAddresses), addrs[0])
	other := slices.IndexFunc(addrs, func(a netip.Addr) bool { return a.Unmap().Is4() != isFour })
	if other > 0 {
		tried = append(tried, addrs[other])
	}
	for i, a := range addrs[1:] {
		if len(tried) == maxAddresses {
			break
		}
		if i+1 != other {
			tried = append(tried, a)
		}
	}
	return tried
}

// connect tries one address. The time that is left is for all that are left, so one that doesn't answer leaves some to the next.
func (p *Proxy) connect(ctx context.Context, left int, network, address string) (net.Conn, error) {
	long := connectTimeout
	if until, ok := ctx.Deadline(); ok {
		long = min(long, time.Until(until)/time.Duration(left))
	}
	ctx, cancel := context.WithTimeout(ctx, long)
	defer cancel()
	c, err := p.cfg.Connect(ctx, network, address)
	if tcp, ok := c.(*net.TCPConn); ok && err == nil {
		tcp.SetReadBuffer(socketBuffer)
		tcp.SetWriteBuffer(socketBuffer)
	}
	return c, err
}

func dnsFailure(err error) error {
	var d *net.DNSError
	if errors.As(err, &d) && d.IsNotFound {
		return fail(ErrName, "%w", err)
	}
	return fail(ErrDNS, "%w", err)
}

// code sorts an error into one of the Err constants.
func code(err error) string {
	var f *Failure
	if errors.As(err, &f) {
		return f.Code
	}
	var (
		record  tls.RecordHeaderError
		alert   tls.AlertError
		cert    *tls.CertificateVerificationError
		timeout net.Error
	)
	switch {
	case errors.As(err, &cert), errors.As(err, &record), errors.As(err, &alert):
		return ErrTLS
	case errors.As(err, &timeout) && timeout.Timeout():
		if strings.Contains(err.Error(), "TLS handshake") {
			return ErrTLS
		}
		return ErrTimeout
	case strings.Contains(err.Error(), "tls: "), strings.Contains(err.Error(), "remote error: tls"):
		return ErrTLS
	}
	return ErrUpstream
}

func (p *Proxy) say(format string, args ...any) {
	if p.cfg.Log != nil {
		p.cfg.Log.Printf(format, args...)
	}
}

func (p *Proxy) fail(w http.ResponseWriter, r *http.Request, err error) {
	c := code(err)
	if p.cfg.Log != nil {
		// Not the query: it can hold what belongs to a user.
		shown := *r.URL
		shown.RawQuery, shown.User = "", nil
		p.cfg.Log.Printf("%s %s: %s", r.Method, &shown, err)
	}
	status := http.StatusBadGateway
	switch c {
	case ErrTimeout:
		status = http.StatusGatewayTimeout
	case ErrBusy:
		status = http.StatusServiceUnavailable
	}
	w.Header().Set("Egress-Error", c)
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.WriteHeader(status)
	io.WriteString(w, visible(err.Error())+"\n")
}

// oneLine is a log in which each message stays one line. An error can repeat what a target has written, a name in its certificate for one, and with a line
// break in there it could write lines of its own, which look like ours.
type oneLine struct{ to io.Writer }

func (l oneLine) Write(b []byte) (int, error) {
	if _, err := io.WriteString(l.to, visible(strings.TrimSuffix(string(b), "\n"))+"\n"); err != nil {
		return 0, err
	}
	return len(b), nil
}

func visible(text string) string {
	return strings.Map(func(r rune) rune {
		if !unicode.IsPrint(r) {
			return unicode.ReplacementChar
		}
		return r
	}, text)
}

// local answers requests that are for the proxy itself.
func (p *Proxy) local(w http.ResponseWriter, r *http.Request) {
	if r.Method == http.MethodPost && r.URL.Path == "/mail" {
		leave, err := p.rooms.enter("", false)
		if err != nil {
			p.fail(w, r, err)
			return
		}
		defer leave()
		p.mail(w, r)
		return
	}
	if r.Method == http.MethodGet && r.URL.Path == "/state" {
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(p.state(time.Now()))
		return
	}
	if r.Method != http.MethodGet || r.URL.Path != "/dns/txt" {
		http.Error(w, "the request line needs an absolute https:// URL, GET /dns/txt, GET /state, or POST /mail", http.StatusBadRequest)
		return
	}
	name := strings.TrimSuffix(r.URL.Query().Get("name"), ".")
	if name == "" {
		p.fail(w, r, fail(ErrTarget, "no name"))
		return
	}
	if !p.mayAskFor(name) {
		p.fail(w, r, fail(ErrTarget, "the TXT records of %s are none of those that this proxy asks for", name))
		return
	}
	o, err := parseOptions(r.Header)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	leave, err := p.enter(name)
	if err != nil {
		p.fail(w, r, err)
		return
	}
	defer leave()
	ctx, cancel := context.WithTimeout(r.Context(), o.timeout)
	defer cancel()
	var records []string
	// Nobody is asked about a local name, and it has no public records. So a handle
	// under .test is one that leads nowhere, and not a lookup that failed.
	if !isLocalName(name) {
		// The dot at the end keeps the host's search domains out of it.
		records, err = p.cfg.Resolver.LookupTXT(ctx, name+".")
	}
	if err != nil {
		if ctx.Err() != nil {
			err = fail(ErrTimeout, "%w", err)
		} else {
			err = dnsFailure(err)
		}
		if code(err) != ErrName {
			p.fail(w, r, err)
			return
		}
	}
	if records == nil {
		records = []string{} // a name without records is an answer
	}
	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string][]string{"records": records})
}

// State is what whoever runs this wants to know of it, without a word about whom anybody has asked.
type State struct {
	// Home is "known", "unknown", in which case nothing goes out by a rule for any host, or "not asked".
	Home string `json:"home"`
	// Mail is whether there is a mail server, and the next how many went out in the last hour and the last day, and how many may. 0: there is no limit.
	Mail      bool `json:"mail"`
	MailsHour int  `json:"mailsHour"`
	MailsDay  int  `json:"mailsDay"`
	MostHour  int  `json:"mostHour"`
	MostDay   int  `json:"mostDay"`
	// Writes are how many went to a directory in the last hour, and MostWrites how many may. 0 if none may.
	Writes     int `json:"writes"`
	MostWrites int `json:"mostWrites"`
	// Ledger is "kept" if the file with what counts for these limits is well, "can't be written" if not, and then nothing goes that has a limit, or "none".
	Ledger string `json:"ledger"`
	// UnderWay are the requests that have no whole answer yet.
	UnderWay int `json:"underWay"`
}

func (p *Proxy) state(now time.Time) State {
	s := State{Home: "not asked", Mail: p.cfg.Mail != nil, MostHour: p.cfg.Mails.Hour, MostDay: p.cfg.Mails.Day,
		MailsHour: p.ledger.count(ofMails, now, time.Hour), MailsDay: p.ledger.count(ofMails, now, longest), Ledger: p.ledger.says()}
	if p.cfg.Home != nil {
		s.Home = "unknown"
		if p.cfg.Home().IsValid() {
			s.Home = "known"
		}
	}
	if slices.ContainsFunc(p.cfg.Only, Rule.IsForDIDs) {
		s.Writes, s.MostWrites = p.ledger.count(ofWrites, now, time.Hour), p.cfg.Writes
	}
	p.rooms.mu.Lock()
	defer p.rooms.mu.Unlock()
	s.UnderWay = p.rooms.all
	return s
}

// limited fails a body that is longer than the caller asked for. ReverseProxy
// then cuts the connection, so the caller can't take it for the whole.
type limited struct {
	io.ReadCloser
	left int64
}

func (l *limited) Read(b []byte) (int, error) {
	if int64(len(b)) > l.left+1 {
		b = b[:l.left+1]
	}
	n, err := l.ReadCloser.Read(b)
	if int64(n) > l.left {
		return int(l.left), fail(ErrTooLarge, "the answer is longer than the limit")
	}
	l.left -= int64(n)
	return n, err
}

type closer struct {
	io.ReadCloser
	cancel context.CancelFunc
}

func (c *closer) Close() error {
	defer c.cancel()
	return c.ReadCloser.Close()
}

// Listen opens the proxy's listener, and refuses an address that other machines
// could reach: the proxy has no authentication.
func Listen(address string) (net.Listener, error) {
	l, err := net.Listen("tcp", address)
	if err != nil {
		return nil, err
	}
	if ap, err := netip.ParseAddrPort(l.Addr().String()); err != nil || !ap.Addr().Unmap().IsLoopback() {
		l.Close()
		return nil, fmt.Errorf("%s is not a loopback address", address)
	}
	return l, nil
}

// Server is the proxy with the limits that a server on loopback needs.
func Server(p *Proxy) *http.Server {
	return &http.Server{Handler: p, ReadHeaderTimeout: 10 * time.Second, IdleTimeout: 2 * time.Minute, MaxHeaderBytes: 64 << 10}
}

// Few lets only so many connections in at once. The others wait in the kernel, which holds next to nothing for them. Each has buffers in the kernel and a head of up to 64 KB here, so
// whoever opens all that they can would end this process.
func Few(l net.Listener, most int) net.Listener {
	return &few{l, make(chan struct{}, most)}
}

type few struct {
	net.Listener
	places chan struct{}
}

func (f *few) Accept() (net.Conn, error) {
	f.places <- struct{}{}
	c, err := f.Listener.Accept()
	if err != nil {
		<-f.places
		return nil, err
	}
	if c, ok := c.(interface{ SetReadBuffer(int) error }); ok {
		c.SetReadBuffer(socketBuffer)
	}
	return &placed{Conn: c, leave: sync.OnceFunc(func() { <-f.places })}, nil
}

type placed struct {
	net.Conn
	leave func()
}

func (c *placed) Close() error {
	defer c.leave()
	return c.Conn.Close()
}

// CloseWrite is what net/http asks for, so that whoever is refused before all of their request was read still hears why.
func (c *placed) CloseWrite() error {
	if half, ok := c.Conn.(interface{ CloseWrite() error }); ok {
		return half.CloseWrite()
	}
	return nil
}
