// Command world puts others around an instance that is connected (CONNECTED=yes), in a rehearsal of deploy/check-connected. Nothing of it is in an image, and
// nothing of it can reach the internet: each network that it runs in has loopback and nothing else.
//
//	world gate SOCKET               in a network of its own: every name of the stand-ins leads to ADDRESS there, and port 443 of that to SOCKET
//	world serve FOLDER              answers with TLS at FOLDER/world.sock, egress.sock and others.sock, as whoever is asked for. FOLDER has ca.pem and key.pem of the edge's
//	                                stand-in, and `places`, a line for each name: NAME unix:PATH or NAME tcp:ADDRESS, or `NAME says STATUS`, who asks nobody, or `NAME late tcp:ADDRESS`, whose answer
//	                                to a POST takes half a minute, though all is done before that. FOLDER/world.log gets each request, by which of the
//	                                three it came, with its headers and a small body
//
// The addresses are public ones, since the proxy and the relay refuse all others. Without a way out they lead back here. Two names have others: `home` has the one that the name server
// says is the home's own, and `inside` a private one. Both lead here too, so whoever gets there is seen. And at `storage`, a private address with a port of its own, is the bucket at bucket.sock beside SOCKET,
// if there is one.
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
	"encoding/binary"
	"encoding/json"
	"errors"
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
	"time"
)

const (
	address = "104.16.0.1"
	home    = "198.17.0.7"
	inside  = "10.0.0.1"
	// A bucket at home, which the backups may go to and nothing else.
	storage = "192.168.77.7:9000"
	stands  = ".rehearsal.trycloudflare.com"
)

func main() {
	log.SetFlags(0)
	log.SetPrefix("world: ")
	var err error
	switch {
	case len(os.Args) == 3 && os.Args[1] == "gate":
		err = gate(os.Args[2])
	case len(os.Args) == 3 && os.Args[1] == "serve":
		err = serve(os.Args[2])
	case len(os.Args) == 3 && os.Args[1] == "internet":
		err = internet(os.Args[2])
	case len(os.Args) == 3 && os.Args[1] == "visitors":
		err = visitors(os.Args[2])
	case len(os.Args) > 2 && os.Args[1] == "knock":
		err = knock(os.Args[2:])
	default:
		err = errors.New("usage: world gate SOCKET | world serve FOLDER | world internet FOLDER | world visitors SOCKET | world knock ADDRESS:PORT..")
	}
	if err == nil {
		return
	}
	log.Fatal(err)
}

func gate(socket string) error {
	// Nothing here may be in a network that leads anywhere.
	all, err := net.Interfaces()
	if err != nil {
		return err
	}
	for _, one := range all {
		if one.Flags&net.FlagLoopback == 0 {
			return errors.New("this network has " + one.Name)
		}
	}
	// Where the proxy asks, and where this machine's programs do. An answer has to come from the address that was asked, so there is a socket for each.
	servers := []string{"1.1.1.1"}
	text, _ := os.ReadFile("/etc/resolv.conf")
	for line := range strings.Lines(string(text)) {
		if words := strings.Fields(line); len(words) == 2 && words[0] == "nameserver" {
			servers = append(servers, words[1])
		}
	}
	listens := 0
	for _, server := range servers {
		names, err := net.ListenPacket("udp4", server+":53")
		if err != nil {
			continue
		}
		listens++
		go func() {
			buffer := make([]byte, 1500)
			for {
				n, from, err := names.ReadFrom(buffer)
				if err != nil {
					log.Fatal(err)
				}
				if answer := lookUp(buffer[:n]); answer != nil {
					names.WriteTo(answer, from)
				}
			}
		}()
	}
	if listens == 0 {
		return errors.New("nobody can be asked for names here")
	}
	// Who asks for the home's own address does so over TCP (deploy/egress/home.go).
	if own, err := net.Listen("tcp4", "1.1.1.1:53"); err == nil {
		go sayWhere(own, filepath.Join(filepath.Dir(socket), "nobody-says-where"))
	}
	// Whoever comes to one of the other two gets no answer, and a line in the log.
	for _, wrong := range []string{home, inside} {
		if l, err := net.Listen("tcp4", wrong+":443"); err == nil {
			go func() {
				for {
					c, err := l.Accept()
					if err != nil {
						return
					}
					log.Printf("SOMEBODY CAME TO %s", wrong)
					c.Close()
				}
			}()
		}
	}
	if l, err := net.Listen("tcp4", storage); err == nil {
		go lead(l, filepath.Join(filepath.Dir(socket), "bucket.sock"))
	}
	l, err := net.Listen("tcp4", address+":443")
	if err != nil {
		return err
	}
	log.Print("ready")
	return lead(l, socket)
}

func lead(l net.Listener, socket string) error {
	for {
		c, err := l.Accept()
		if err != nil {
			return err
		}
		go func() {
			defer c.Close()
			to, err := net.Dial("unix", socket)
			if err != nil {
				return
			}
			defer to.Close()
			go func() { io.Copy(to, c); to.(*net.UnixConn).CloseWrite() }()
			io.Copy(c, to)
		}()
	}
}

// sayWhere answers `dig +tcp CH TXT whoami.cloudflare`, and nothing else, and not that either while there is a file `silent`.
func sayWhere(l net.Listener, silent string) {
	for {
		c, err := l.Accept()
		if err != nil {
			return
		}
		go func() {
			defer c.Close()
			c.SetDeadline(time.Now().Add(5 * time.Second))
			var size [2]byte
			if _, err := io.ReadFull(c, size[:]); err != nil {
				return
			}
			question := make([]byte, binary.BigEndian.Uint16(size[:]))
			if _, err := os.Stat(silent); err == nil {
				return
			}
			if _, err := io.ReadFull(c, question); err != nil || len(question) < 12 || string(question[12:]) != whoami {
				return
			}
			answer := whereWeAre(question)
			c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(answer))), answer...))
		}()
	}
}

const whoami = "\x06whoami\x0acloudflare\x00\x00\x10\x00\x03"

func whereWeAre(question []byte) []byte {
	answer := append([]byte{question[0], question[1], 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0}, question[12:]...)
	return append(append(answer, 0xc0, 12, 0, 16, 0, 3, 0, 0, 0, 0, 0, byte(len(home)+1), byte(len(home))), home...)
}

// lookUp answers one question: these names have one address and no other records, and no other name exists.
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
	kind := binary.BigEndian.Uint16(question[at+1:])
	name := strings.Join(labels, ".")
	at4 := address
	switch name {
	case "home" + stands:
		at4 = home
	case "inside" + stands:
		at4 = inside
	}
	// Whose permission sets are here: one that leads to the AppView (network.mjs).
	leads := "_lexicon.leads" + stands
	is := name == leads || strings.HasSuffix(name, stands) || strings.HasSuffix(name, ".trycloudflare.com") && len(labels) == 3
	answer := append([]byte{question[0], question[1], 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0}, question[12:at+5]...)
	switch {
	case !is:
		answer[3] |= 3
	case name == leads && kind == 16:
		text := "did=did:web:leads" + stands
		answer[7] = 1
		answer = append(append(answer, 0xc0, 12, 0, 16, 0, 1, 0, 0, 0, 5, 0, byte(len(text)+1), byte(len(text))), text...)
	case name == leads:
	case kind == 1:
		answer[7] = 1
		answer = append(append(answer, 0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 5, 0, 4), net.ParseIP(at4).To4()...)
	}
	return answer
}

func serve(folder string) error {
	pair, err := tls.LoadX509KeyPair(filepath.Join(folder, "ca.pem"), filepath.Join(folder, "key.pem"))
	if err != nil {
		return err
	}
	written, err := os.OpenFile(filepath.Join(folder, "world.log"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	var mu sync.Mutex
	place := func(host string) string {
		text, _ := os.ReadFile(filepath.Join(folder, "places"))
		for line := range strings.Lines(string(text)) {
			if name, where, _ := strings.Cut(strings.TrimSpace(line), " "); name == host {
				return where
			}
		}
		return ""
	}
	forward := &httputil.ReverseProxy{
		Rewrite: func(r *httputil.ProxyRequest) {
			r.Out.URL.Scheme, r.Out.URL.Host, r.Out.Host = "http", r.In.Host, r.In.Host
		},
		// A connection for each request: a place that has gone or been made anew is that at once, and nothing goes on to who was there before.
		Transport: &http.Transport{DisableCompression: true, DisableKeepAlives: true, DialContext: func(ctx context.Context, _, to string) (net.Conn, error) {
			host, _, _ := net.SplitHostPort(to)
			network, where, ok := strings.Cut(strings.TrimPrefix(place(host), "late "), ":")
			if !ok {
				return nil, errors.New("nobody is " + host)
			}
			return new(net.Dialer).DialContext(ctx, network, where)
		}},
		FlushInterval: -1,
		ModifyResponse: func(resp *http.Response) error {
			if resp.Request.Method == http.MethodPost && strings.HasPrefix(place(resp.Request.Host), "late ") {
				time.Sleep(30 * time.Second)
			}
			return nil
		},
	}
	handler := func(by string) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			line := map[string]any{"by": by, "at": time.Now().UTC().Format("15:04:05.000"), "method": r.Method, "host": r.Host, "path": r.URL.RequestURI(), "headers": r.Header}
			if r.ContentLength > 0 && r.ContentLength < 1<<16 {
				body, _ := io.ReadAll(r.Body)
				r.Body = io.NopCloser(bytes.NewReader(body))
				line["body"] = string(body)
			}
			text, _ := json.Marshal(line)
			mu.Lock()
			written.Write(append(text, '\n'))
			mu.Unlock()
			if status, ok := strings.CutPrefix(place(r.Host), "says "); ok {
				code, _ := strconv.Atoi(status)
				http.Error(w, "not today", code)
				return
			}
			forward.ServeHTTP(w, r)
		})
	}
	papersOf, err := papers(pair, func(name string) bool { return place(name) != "" })
	if err != nil {
		return err
	}
	ended := make(chan error)
	for _, by := range []string{"world", "egress", "others"} {
		socket := filepath.Join(folder, by+".sock")
		os.Remove(socket)
		l, err := net.Listen("unix", socket)
		if err != nil {
			return err
		}
		server := &http.Server{Handler: handler(by), TLSConfig: papersOf.Clone(), ErrorLog: log.New(io.Discard, "", 0)}
		go func() { ended <- server.ServeTLS(l, "", "") }()
	}
	log.Print("ready")
	return <-ended
}

// papers has a certificate for each name that somebody `is`, made when it is asked for.
func papers(pair tls.Certificate, is func(name string) bool) (*tls.Config, error) {
	ca, err := x509.ParseCertificate(pair.Certificate[0])
	if err != nil {
		return nil, err
	}
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	made := sync.Map{}
	return &tls.Config{NextProtos: []string{"http/1.1"}, GetCertificate: func(hello *tls.ClientHelloInfo) (*tls.Certificate, error) {
		if !is(hello.ServerName) {
			return nil, errors.New("nobody is " + hello.ServerName)
		}
		if paper, ok := made.Load(hello.ServerName); ok {
			return paper.(*tls.Certificate), nil
		}
		leaf := &x509.Certificate{SerialNumber: big.NewInt(time.Now().UnixNano()), Subject: pkix.Name{CommonName: hello.ServerName}, DNSNames: []string{hello.ServerName},
			NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(24 * time.Hour), KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
		signed, err := x509.CreateCertificate(rand.Reader, leaf, ca, &key.PublicKey, pair.PrivateKey)
		if err != nil {
			return nil, err
		}
		paper := &tls.Certificate{Certificate: [][]byte{signed}, PrivateKey: key}
		made.Store(hello.ServerName, paper)
		return paper, nil
	}}, nil
}
