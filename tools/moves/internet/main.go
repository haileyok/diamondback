// Command internet is everything between the programs of tools/moves/run.py: names, TLS and mail, in a network that has loopback and nothing else.
//
//	internet FOLDER NAMESERVER..       the addresses at which it is asked for names
//
// FOLDER has, and all of it is read anew each time:
//
//	places        a line for each name: NAME PORT, or NAME files, or .SUFFIX PORT for all names below it. After that it may say cap=BYTES and patience=SECONDS, as a proxy
//	              that takes no larger body, and gives up on a server that hasn't begun to answer, far=MS, for how long each request is on its way, and rate=BYTES, for how many of an answer
//	              come in a second
//	txt           NAME VALUE, the TXT records
//	files/NAME/   what a name with `files` serves
//
// and gets ca.pem, requests (a line of JSON for each) and mails/NUMBER. Each name has the one public address that the box gives itself, since the servers ask no other kind.
package main

import (
	"bufio"
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/binary"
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
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const address = "104.16.0.1"

var folder string

func main() {
	log.SetFlags(0)
	log.SetPrefix("internet: ")
	if len(os.Args) < 3 {
		log.Fatal("usage: internet FOLDER NAMESERVER..")
	}
	folder = os.Args[1]
	ended := make(chan error)
	for _, one := range os.Args[2:] {
		go func() { ended <- names(one) }()
	}
	for _, one := range []func() error{web, post} {
		go func() { ended <- one() }()
	}
	log.Fatal(<-ended)
}

type place struct {
	to       string
	cap      int64
	patience time.Duration
	far      time.Duration
	rate     int64
	unsaid   bool
	aside    bool
}

func find(host string) (place, bool) {
	text, _ := os.ReadFile(filepath.Join(folder, "places"))
	var found place
	ok := false
	for line := range strings.Lines(string(text)) {
		words := strings.Fields(line)
		if len(words) < 2 || !(words[0] == host || !ok && strings.HasPrefix(words[0], ".") && strings.HasSuffix(host, words[0])) {
			continue
		}
		found, ok = place{to: words[1]}, true
		for _, more := range words[2:] {
			name, value, _ := strings.Cut(more, "=")
			number, _ := strconv.ParseInt(value, 10, 64)
			switch name {
			case "cap":
				found.cap = number
			case "patience":
				found.patience = time.Duration(number) * time.Second
			case "far":
				found.far = time.Duration(number) * time.Millisecond
			case "rate":
				found.rate = number
			case "unsaid":
				found.unsaid = number > 0
			case "aside":
				found.aside = number > 0
			}
		}
	}
	return found, ok
}

// ---- Names

func names(at string) error {
	udp, err := net.ListenPacket("udp4", at+":53")
	if err != nil {
		return err
	}
	tcp, err := net.Listen("tcp4", at+":53")
	if err != nil {
		return err
	}
	go func() {
		for {
			c, err := tcp.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				for {
					var size [2]byte
					if _, err := io.ReadFull(c, size[:]); err != nil {
						return
					}
					question := make([]byte, binary.BigEndian.Uint16(size[:]))
					if _, err := io.ReadFull(c, question); err != nil {
						return
					}
					answer := lookUp(question)
					c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(answer))), answer...))
				}
			}()
		}
	}()
	buffer := make([]byte, 1500)
	for {
		n, from, err := udp.ReadFrom(buffer)
		if err != nil {
			return err
		}
		if answer := lookUp(buffer[:n]); answer != nil {
			udp.WriteTo(answer, from)
		}
	}
}

func lookUp(question []byte) []byte {
	if len(question) < 17 || binary.BigEndian.Uint16(question[4:]) != 1 {
		return nil
	}
	var labels []string
	at := 12
	for at < len(question) && question[at] != 0 {
		end := at + 1 + int(question[at])
		if question[at] > 63 || end >= len(question) {
			return nil
		}
		labels = append(labels, strings.ToLower(string(question[at+1:end])))
		at = end
	}
	if at+5 > len(question) {
		return nil
	}
	kind, name := binary.BigEndian.Uint16(question[at+1:]), strings.Join(labels, ".")
	answer := append([]byte{question[0], question[1], 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0}, question[12:at+5]...)
	add := func(data []byte) {
		answer[7]++
		answer = append(answer, 0xc0, 12, byte(kind>>8), byte(kind), 0, 1, 0, 0, 0, 1)
		answer = append(binary.BigEndian.AppendUint16(answer, uint16(len(data))), data...)
	}
	_, is := find(name)
	if text, _ := os.ReadFile(filepath.Join(folder, "txt")); len(text) > 0 {
		for line := range strings.Lines(string(text)) {
			if of, value, _ := strings.Cut(strings.TrimSpace(line), " "); of == name {
				is = true
				if kind == 16 {
					add(append([]byte{byte(len(value))}, value...))
				}
			}
		}
	}
	if !is {
		answer[3] |= 3
	} else if _, ok := find(name); ok && kind == 1 {
		add(net.ParseIP(address).To4())
	}
	return answer
}

// ---- The web

var requests atomic.Int64

func web() error {
	written, err := os.OpenFile(filepath.Join(folder, "requests"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	papers, err := authority()
	if err != nil {
		return err
	}
	l, err := net.Listen("tcp4", address+":443")
	if err != nil {
		return err
	}
	var mu sync.Mutex
	server := &http.Server{TLSConfig: papers, ErrorLog: log.New(io.Discard, "", 0), Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		began, number := time.Now(), requests.Add(1)
		body := &counted{ReadCloser: r.Body}
		r.Body = body
		// Or Go closes the request's body as soon as the answer begins, and takes that for a mistake if it hasn't seen the body's end yet. Then the answer is cut off.
		http.NewResponseController(w).EnableFullDuplex()
		out := &answer{ResponseWriter: w}
		serve(out, r)
		line, _ := json.Marshal(map[string]any{"number": number, "at": began.UTC().Format("15:04:05.000"), "ms": time.Since(began).Milliseconds(), "host": r.Host, "method": r.Method, "path": r.URL.RequestURI(),
			"status": out.status, "sent": body.bytes.Load(), "got": out.bytes, "origin": r.Header.Get("Origin"), "agent": r.Header.Get("User-Agent"), "type": r.Header.Get("Content-Type"), "auth": strings.SplitN(r.Header.Get("Authorization"), " ", 2)[0]})
		mu.Lock()
		written.Write(append(line, '\n'))
		mu.Unlock()
	})}
	log.Print("ready")
	return server.ServeTLS(l, "", "")
}

func serve(w http.ResponseWriter, r *http.Request) {
	to, ok := find(r.Host)
	time.Sleep(to.far)
	switch {
	case !ok:
		http.Error(w, "nobody is "+r.Host, http.StatusBadGateway)
	case to.to == "files":
		w.Header().Set("Access-Control-Allow-Origin", "*")
		path := filepath.Join(folder, "files", r.Host, filepath.Clean("/"+r.URL.Path))
		if info, err := os.Stat(path); err == nil && info.IsDir() {
			path = filepath.Join(path, "index.html")
		}
		text, err := os.ReadFile(path)
		if err != nil {
			http.Error(w, "nothing is here", http.StatusNotFound)
			return
		}
		if kind := map[string]string{".json": "application/json", ".js": "text/javascript", ".html": "text/html"}[filepath.Ext(path)]; kind != "" {
			w.Header().Set("Content-Type", kind)
		}
		w.Write(text)
	case to.aside && strings.HasSuffix(r.URL.Path, "/com.atproto.sync.getBlob"):
		// As a server does whose files are in a bucket with a name of its own
		_, domain, _ := strings.Cut(r.Host, ".")
		w.Header().Set("Access-Control-Allow-Origin", "*")
		http.Redirect(w, r, "https://aside."+domain+r.URL.RequestURI(), http.StatusFound)
	case to.cap > 0 && r.ContentLength > to.cap:
		// As Cloudflare says it.
		http.Error(w, "<html><head><title>413 Request Entity Too Large</title></head></html>", http.StatusRequestEntityTooLarge)
	default:
		if to.cap > 0 {
			r.Body = http.MaxBytesReader(w, r.Body, to.cap)
		}
		if to.rate > 0 {
			w = &slow{w, to.rate}
		}
		forward(to).ServeHTTP(w, r)
	}
}

func forward(to place) http.Handler {
	return &httputil.ReverseProxy{
		Rewrite: func(p *httputil.ProxyRequest) {
			p.SetURL(&url.URL{Scheme: "http", Host: "127.0.0.1:" + to.to})
			p.Out.Host = p.In.Host
			p.SetXForwarded()
		},
		Transport:     &http.Transport{DisableCompression: true, DisableKeepAlives: true, ResponseHeaderTimeout: to.patience},
		FlushInterval: -1,
		ModifyResponse: func(r *http.Response) error {
			if to.unsaid {
				// Then it goes out in chunks, and nobody hears before how long it is.
				r.ContentLength = -1
				r.Header.Del("Content-Length")
			}
			return nil
		},
		ErrorHandler: func(w http.ResponseWriter, r *http.Request, err error) {
			var slow net.Error
			if errors.As(err, &slow) && slow.Timeout() {
				http.Error(w, "error code: 524", 524)
				return
			}
			var long *http.MaxBytesError
			if errors.As(err, &long) {
				http.Error(w, "too large", http.StatusRequestEntityTooLarge)
				return
			}
			http.Error(w, "error code: 502", http.StatusBadGateway)
		},
	}
}

// slow lets only so many bytes through in a second.
type slow struct {
	http.ResponseWriter
	rate int64
}

func (s *slow) Write(p []byte) (int, error) {
	done := 0
	for len(p) > 0 {
		part := p[:min(int64(len(p)), max(s.rate/20, 1))]
		n, err := s.ResponseWriter.Write(part)
		done += n
		if err != nil {
			return done, err
		}
		p = p[n:]
		time.Sleep(time.Duration(int64(n)) * time.Second / time.Duration(s.rate))
	}
	return done, nil
}

func (s *slow) Unwrap() http.ResponseWriter { return s.ResponseWriter }

type counted struct {
	io.ReadCloser
	bytes atomic.Int64
}

func (c *counted) Read(p []byte) (int, error) {
	n, err := c.ReadCloser.Read(p)
	c.bytes.Add(int64(n))
	return n, err
}

type answer struct {
	http.ResponseWriter
	status int
	bytes  int64
}

func (a *answer) WriteHeader(status int) {
	if status >= 200 || status == 101 {
		a.status = status
	}
	a.ResponseWriter.WriteHeader(status)
}

func (a *answer) Write(p []byte) (int, error) {
	if a.status == 0 {
		a.status = 200
	}
	n, err := a.ResponseWriter.Write(p)
	a.bytes += int64(n)
	return n, err
}

func (a *answer) Unwrap() http.ResponseWriter { return a.ResponseWriter }

// authority makes a certificate authority, and with it a certificate for each name that is asked for.
func authority() (*tls.Config, error) {
	sign := func(of, by *x509.Certificate, key, with *ecdsa.PrivateKey) ([]byte, error) {
		return x509.CreateCertificate(rand.Reader, of, by, &key.PublicKey, with)
	}
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	begin, end := time.Now().Add(-time.Hour), time.Now().Add(48*time.Hour)
	ca := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "tools/moves"}, NotBefore: begin, NotAfter: end, IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign}
	signed, err := sign(ca, ca, key, key)
	if err != nil {
		return nil, err
	}
	// The one that is signed has the identifier that a certificate made with it has to name.
	if ca, err = x509.ParseCertificate(signed); err != nil {
		return nil, err
	}
	if err := os.WriteFile(filepath.Join(folder, "ca.pem"), pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: signed}), 0o644); err != nil {
		return nil, err
	}
	leafKey, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	var made sync.Map
	return &tls.Config{NextProtos: []string{"http/1.1"}, GetCertificate: func(hello *tls.ClientHelloInfo) (*tls.Certificate, error) {
		name := hello.ServerName
		if _, ok := find(name); !ok {
			return nil, errors.New("nobody is " + name)
		}
		if paper, ok := made.Load(name); ok {
			return paper.(*tls.Certificate), nil
		}
		leaf := &x509.Certificate{SerialNumber: big.NewInt(time.Now().UnixNano()), Subject: pkix.Name{CommonName: name}, DNSNames: []string{name}, NotBefore: begin, NotAfter: end,
			KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
		signed, err := sign(leaf, ca, leafKey, key)
		if err != nil {
			return nil, err
		}
		paper := &tls.Certificate{Certificate: [][]byte{signed}, PrivateKey: leafKey}
		made.Store(name, paper)
		return paper, nil
	}}, nil
}

// ---- Mail

// post takes every mail without a word about who sends it, and without TLS, which nobody needs on loopback.
func post() error {
	if err := os.MkdirAll(filepath.Join(folder, "mails"), 0o700); err != nil {
		return err
	}
	l, err := net.Listen("tcp4", "127.0.0.1:25")
	if err != nil {
		return err
	}
	var count atomic.Int64
	for {
		c, err := l.Accept()
		if err != nil {
			return err
		}
		go func() {
			defer c.Close()
			lines := bufio.NewReader(c)
			say := func(text string) { fmt.Fprintf(c, "%s\r\n", text) }
			say("220 mail")
			for {
				line, err := lines.ReadString('\n')
				if err != nil {
					return
				}
				switch verb := strings.ToUpper(strings.Fields(line + " x")[0]); verb {
				case "EHLO":
					say("250-mail")
					say("250-AUTH PLAIN")
					say("250 8BITMIME")
				case "AUTH":
					say("235 whoever that is")
				case "DATA":
					say("354 go on")
					var mail bytes.Buffer
					for {
						line, err := lines.ReadString('\n')
						if err != nil {
							return
						}
						if line == ".\r\n" {
							break
						}
						mail.WriteString(strings.TrimPrefix(line, "."))
					}
					name := filepath.Join(folder, "mails", fmt.Sprintf("%06d", count.Add(1)))
					if os.WriteFile(name+".new", mail.Bytes(), 0o600) != nil || os.Rename(name+".new", name) != nil {
						say("451 no")
						return
					}
					say("250 taken")
				case "QUIT":
					say("221 bye")
					return
				default:
					say("250 yes")
				}
			}
		}()
	}
}
