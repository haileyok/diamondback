package proxy

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"strings"
	"time"
)

// StorageHeader is what the server's own backups say, and nothing else that it asks for: a request with it may
// go to Config.Storage. The server never takes a header of this name from a client, and neither a URL nor a
// redirect can bring one along. So whatever a stranger has us ask, that address stays as closed as any other.
const StorageHeader = "Egress-Storage"

// maxStored is more than one object of a backup can have.
const maxStored = 64 << 20

// ParseStorage reads the URL of a bucket or of a folder in one: http or https, a host, and perhaps a port and a path.
func ParseStorage(text string) (*url.URL, error) {
	u, err := url.Parse(text)
	if err != nil {
		return nil, errors.New("the storage's URL can't be read")
	}
	switch {
	case u.Scheme != "http" && u.Scheme != "https", u.Hostname() == "":
		return nil, errors.New("the storage has to be a URL such as http://minio.lan:9000/bucket")
	case u.User != nil, u.RawQuery != "", u.Fragment != "", u.ForceQuery:
		return nil, errors.New("the storage's URL has a host and a path, and nothing else")
	case strings.Contains(u.Path, "..") || strings.ContainsAny(u.EscapedPath(), "%\\"):
		return nil, errors.New("the storage's path can't be compared")
	}
	u.Path = strings.TrimRight(u.Path, "/")
	return u, nil
}

// isForStorage: whether a request is the backups' own, and for what the owner of this proxy has named.
func (p *Proxy) isForStorage(r *http.Request) bool {
	s := p.cfg.Storage
	if s == nil || r.Header.Get(StorageHeader) == "" || r.URL.User != nil {
		return false
	}
	switch r.Method {
	case http.MethodGet, http.MethodHead, http.MethodPut, http.MethodDelete:
	default:
		return false
	}
	path := r.URL.EscapedPath()
	isBelow := path == s.Path || strings.HasPrefix(path, s.Path+"/")
	return r.URL.Scheme == s.Scheme && strings.EqualFold(r.URL.Host, s.Host) && isBelow && !strings.Contains(path, "..") && !strings.Contains(path, "%")
}

// store passes such a request on, wherever its address is. It follows no redirect.
func (p *Proxy) store(w http.ResponseWriter, r *http.Request) {
	o, err := parseOptions(r.Header)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	leave, err := p.rooms.enter("", false)
	if err != nil {
		p.fail(w, r, err)
		return
	}
	defer leave()
	ctx, cancel := context.WithTimeoutCause(r.Context(), o.timeout, fail(ErrTimeout, "no whole answer within %v", o.timeout))
	defer cancel()
	// All of it first, so that it can be sent once more. A connection that nobody has used for a while may be closed just when it is taken, and then nobody has read
	// anything. Each of these requests can be done twice, so that isn't for the server to find out.
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxStored))
	if err != nil {
		p.fail(w, r, fail(ErrTooLarge, "the object can't be read: %w", err))
		return
	}
	r.GetBody = func() (io.ReadCloser, error) { return io.NopCloser(bytes.NewReader(body)), nil }
	r.Body, _ = r.GetBody()
	p.storage.ServeHTTP(w, r.WithContext(ctx))
}

func (p *Proxy) storageProxy(cut *log.Logger) *httputil.ReverseProxy {
	connect := p.cfg.ConnectStorage
	if connect == nil {
		connect = (&net.Dialer{Timeout: connectTimeout}).DialContext
	}
	return &httputil.ReverseProxy{
		Rewrite: p.rewrite,
		Transport: twice{&http.Transport{
			Proxy: nil,
			DialContext: func(ctx context.Context, network, address string) (net.Conn, error) {
				c, err := connect(ctx, network, address)
				if err != nil && ctx.Err() == nil {
					err = fail(ErrConnect, "%w", err)
				}
				return c, err
			},
			TLSClientConfig:        p.tls.Clone(),
			TLSHandshakeTimeout:    connectTimeout,
			DisableCompression:     true,
			MaxIdleConnsPerHost:    64,
			IdleConnTimeout:        20 * time.Second,
			MaxResponseHeaderBytes: maxHead,
		}},
		ErrorHandler: func(w http.ResponseWriter, r *http.Request, err error) {
			if cause := context.Cause(r.Context()); cause != nil && !errors.Is(cause, context.Canceled) {
				err = cause
			}
			p.fail(w, r, err)
		},
		ErrorLog: cut,
		ModifyResponse: func(resp *http.Response) error {
			resp.Header.Del("Egress-Error")
			return nil
		},
	}
}

// twice asks once more, on a new connection, if no answer came on the first one.
type twice struct{ *http.Transport }

func (t twice) RoundTrip(r *http.Request) (*http.Response, error) {
	resp, err := t.Transport.RoundTrip(r)
	var f *Failure
	if err == nil || errors.As(err, &f) || r.Context().Err() != nil {
		return resp, err
	}
	t.CloseIdleConnections()
	again := r.Clone(r.Context())
	if again.Body, err = r.GetBody(); err != nil {
		return nil, err
	}
	return t.Transport.RoundTrip(again)
}

func describeStorage(u *url.URL) string {
	return fmt.Sprintf("the server's backups may go to %s://%s%s, whatever address that has. Nothing else may", u.Scheme, u.Host, u.Path)
}
