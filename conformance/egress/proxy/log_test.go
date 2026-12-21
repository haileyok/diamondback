package proxy

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"log"
	"math/big"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"
)

// The names in a target's certificate come into the error, and so into the log and the answer. No line of the log may be the target's own.
func TestALineOfTheLogIsOurs(t *testing.T) {
	f := setup(t, func(http.ResponseWriter, *http.Request) {})
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	paper := &x509.Certificate{SerialNumber: big.NewInt(1), NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour), DNSNames: []string{"a\negress: a line of theirs\r\x1b[2J\nb"}}
	signed, err := x509.CreateCertificate(rand.Reader, paper, paper, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	l, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{Certificates: []tls.Certificate{{Certificate: [][]byte{signed}, PrivateKey: key}}})
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			c.(*tls.Conn).Handshake()
			c.Close()
		}
	}()
	f.hosts["1.2.3.4:443"] = l.Addr().String()
	var said strings.Builder
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Connect: f.connect, Log: log.New(&said, "egress: ", 0)}))
	_, body, _ := f.do(t, "GET", "https://example.com/", nil, "")
	f.proxy.Close()
	for what, text := range map[string]string{"the log": said.String(), "the answer": body} {
		if strings.Count(text, "\n") != 1 || !strings.Contains(text, "a line of theirs") || strings.ContainsAny(text, "\r\x1b") {
			t.Errorf("%s: %q", what, text)
		}
	}
}

// A host that leads somewhere else says where, and only host and path of that come into the log.
func TestARedirectWritesNothingOfItsOwn(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Location", r.URL.Query().Get("to"))
		w.WriteHeader(302)
	})
	old := f.proxy.Config.Handler.(*Proxy).cfg
	var said strings.Builder
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, Log: log.New(&said, "egress: ", 0)}))
	t.Cleanup(f.proxy.Close)
	const theirs = "egress: view.zz: NO MORE THAN"
	for _, to := range []string{"http://x.zz/?" + theirs, "http://x.zz/a#" + theirs, "http://x.zz/" + theirs, "http://" + theirs, "http://x y/?" + theirs, "x:" + theirs, "http://a:" + theirs + "@x.zz/", "http://[fe80::1%25" + theirs + "]/"} {
		said.Reset()
		resp, _, err := f.do(t, "GET", "https://example.com/?to="+url.QueryEscape(to), map[string]string{"Egress-Redirects": "3"}, "")
		if err != nil || resp.Header.Get("Egress-Error") != ErrRedirect || strings.Contains(said.String(), "NO MORE THAN") || !strings.HasPrefix(said.String(), "egress: GET https://example.com/: ") {
			t.Errorf("%s: %v %v %s", to, err, resp, &said)
		}
	}
}
