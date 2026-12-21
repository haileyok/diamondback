// Sends the same odd bytes to our server, to Go's and to Node's, and compares what each of them read. Then it lets our client and
// Go's read the same odd responses. Everything is on loopback.
//
//	differ requests SEED COUNT MIRROR NODE_SCRIPT
//	differ responses SEED COUNT FUZZ
//
// MIRROR is the program made from ../mirror.rs, and FUZZ the one made from ../fuzz.rs, whose `serve` relays with `/through`.
// What ours refuses is fine. What ours takes, the others have to read the same, or refuse.
package main

import (
	"bufio"
	"bytes"
	"encoding/hex"
	"fmt"
	"io"
	"log"
	"math/rand"
	"net"
	"net/http"
	"os"
	"os/exec"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

// Set if a server ended by itself or not all was compared. Then the counts say less than they seem to.
var silent bool

func child(name string, args ...string) (string, func()) {
	command := exec.Command(name, args...)
	in, _ := command.StdinPipe()
	out, _ := command.StdoutPipe()
	command.Stderr = os.Stderr
	if err := command.Start(); err != nil {
		panic(err)
	}
	line, err := bufio.NewReader(out).ReadString('\n')
	if err != nil {
		panic(err)
	}
	return strings.TrimSpace(line), func() {
		in.Close()
		if err := command.Wait(); err != nil {
			fmt.Println("WRONG:", name, "ended with", err)
			silent = true
		}
	}
}

// ---- What went differently

type tally struct {
	sync.Mutex
	counts  map[string]int
	samples map[string]string
}

func (t *tally) add(kind, sample string) {
	t.Lock()
	defer t.Unlock()
	t.counts[kind]++
	if old, ok := t.samples[kind]; !ok || len(sample) < len(old) {
		t.samples[kind] = sample
	}
}

func (t *tally) print() {
	kinds := []string{}
	for kind := range t.counts {
		kinds = append(kinds, kind)
	}
	sort.Strings(kinds)
	for _, kind := range kinds {
		fmt.Printf("%7d  %s\n", t.counts[kind], kind)
		if t.samples[kind] != "" {
			fmt.Printf("         %.900s\n", t.samples[kind])
		}
	}
}

func pick(rng *rand.Rand, from ...string) string { return from[rng.Intn(len(from))] }

// ---- Requests

var odd = "\r\n\x00 :,;\t\x0b\x0c\x7f\x80\xa0\xff%#?/0123456789aAxX\"\\+-_()"

// Fields that proxies and servers have been known to read differently
var fields = []string{
	"Content-Length: 5", "Content-Length: 05", "Content-Length: +5", "Content-Length: 5 ", "Content-Length:\t5", "Content-Length: 5, 5", "Content-Length: 5,5",
	"Content-Length : 5", "Content-Length: 0x5", "Content-Length: 5\r\nContent-Length: 5", "Content-Length: 5\r\nContent-Length: 6", "Content-Length: -0", "Content-Length:",
	"Content-Length: 5;", "Content-Length: 5\x0b", "Content-Length: \x0b5", "Content_Length: 5", "Content-Length: 0", "Content-Length: 00", "Content-Length: 5\r", "Content-Length: 5_0",
	"Content-Length: 18446744073709551621", "Content-Length: 4294967301", "Content-Length\t: 5", "content-length:5", "Content-Length: 5\r\n ", "X: y\r\n Content-Length: 5",
	"Transfer-Encoding: chunked", "Transfer-Encoding: Chunked", "Transfer-Encoding:chunked", "Transfer-Encoding:\tchunked", "Transfer-Encoding: chunked ", "Transfer-Encoding: chunked,",
	"Transfer-Encoding: ,chunked", "Transfer-Encoding: chunked, chunked", "Transfer-Encoding: identity", "Transfer-Encoding: identity, chunked", "Transfer-Encoding: chunked, identity",
	"Transfer-Encoding: gzip, chunked", "Transfer-Encoding: xchunked", "Transfer-Encoding: chunkedx", "Transfer-Encoding: \"chunked\"", "Transfer-Encoding: chunked;q=1", "Transfer-Encoding : chunked",
	"Transfer-Encoding: \x0bchunked", "Transfer-Encoding: chunked\x0b", "Transfer-Encoding: \x00chunked", "Transfer-Encoding:\r\n chunked", "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked",
	"Transfer-Encoding: chunked\r\nTransfer-Encoding: identity", "Transfer-Encoding: x\r\nTransfer-Encoding: chunked", "Transfer_Encoding: chunked", "Transfer-Encoding", "Transfer-Encoding:",
	" Transfer-Encoding: chunked", "X: a\nTransfer-Encoding: chunked", "X: a\rTransfer-Encoding: chunked", "Transfer-Encoding: chunk\u00e9d", "Transfer-Encoding: chun\u212aed",
	"Host: b.example", "Host: a.example", "Host:", "Host: a.example:80", "Host: a.example, b.example", "Host: a b", "Host: a/b", "Host: u@a", "Host: [::1]", "Host: a\x80", "Host : a", "hOsT: c.example",
	"Connection: close", "Connection: keep-alive", "Connection: Content-Length", "Connection: Transfer-Encoding, close", "Connection: upgrade\r\nUpgrade: h2c", "Connection: upgrade\r\nUpgrade: websocket",
	"Expect: 100-continue", "Expect: 100-Continue", "Expect: 200-ok", "TE: trailers", "Trailer: Content-Length", "Trailer: X-T",
	"X-A: 1", "X-A:  two  words \t", "X-A:", "X-A: \x80\xff", "X-A: \x01", "X-A: a\x7fb", "X-A: a\r\n b", "X-A: a\r\n\tb", "X-A: a\rb", "X-A: a\nb", "X-A : 1", "X A: 1", "X-(A): 1", ": 1", "X-A", "X-A=1", "X-\x80: 1",
	"X-Host: z", "X-Http-Method-Override: PUT", "X-A: " + strings.Repeat("a", 7000),
}

var targets = []string{
	"/", "/a", "/a?b=c", "/a?b", "//a", "//b.example/a", "/../a", "/%2e%2e/a", "/a%00", "/a%zz", "/a#b", "/a\\b", "/a?b#c", "*", "", "a", "http://b.example/a", "http://b.example", "http://a.example/a",
	"HTTP://b.example/a", "/a\x80", "/a\"b", "/a<b>", "/a|b", "/a\x7f", "/a\x01", "/a\tb", "/{a}", "?a", "http:/a", "b.example:80", "/" + strings.Repeat("a", 3000),
}

var bodies = []string{
	"hello", "", "0\r\n\r\n", "5\r\nhello\r\n0\r\n\r\n", "5\r\nhello\r\n0\r\n", "5\nhello\n0\n\n", "05\r\nhello\r\n00\r\n\r\n", "5 \r\nhello\r\n0\r\n\r\n", " 5\r\nhello\r\n0\r\n\r\n", "5;a=b\r\nhello\r\n0;x\r\n\r\n",
	"5;a\nb\r\nhello\r\n0\r\n\r\n", "5;a\rb\r\nhello\r\n0\r\n\r\n", "5;\"\r\nhello\r\n0\r\n\r\n", "5\t;a\r\nhello\r\n0\r\n\r\n", "0x5\r\nhello\r\n0\r\n\r\n", "+5\r\nhello\r\n0\r\n\r\n", "-5\r\nhello\r\n0\r\n\r\n",
	"5\r\nhello0\r\n\r\n", "5\r\nhelloXX0\r\n\r\n", "5\r\nhello\n0\r\n\r\n", "5\r\nhello\r0\r\n\r\n", "00000000000000005\r\nhello\r\n0\r\n\r\n", "000000005\r\nhello\r\n0\r\n\r\n", "00000005\r\nhello\r\n0\r\n\r\n",
	"100000005\r\nhello\r\n0\r\n\r\n", "10000000000000005\r\nhello\r\n0\r\n\r\n", "5\r\nhello\r\n0\r\nX-T: 1\r\n\r\n", "5\r\nhello\r\n0\r\nContent-Length: 5\r\n\r\n", "5\r\nhello\r\n0\r\nX-T\r\n\r\n",
	"5\r\nhello\r\n0\r\n X-T: 1\r\n\r\n", "5\r\nhello\r\n0\r\nX-T: 1\n\n", "5\r\nhello\r\n0\r\nX-T: a\rb\r\n\r\n", "5\r\nhello\r\n0\r\nX-T : 1\r\n\r\n", "5\r\nhello\r\n0\n\r\n", "5\r\nhello\r\n0\r\n\n", "5\r\nhello\r\n\r\n0\r\n\r\n",
	"\r\n5\r\nhello\r\n0\r\n\r\n", "5\r\nhello\r\n;\r\n\r\n", "a\r\n0123456789\r\nA\r\n0123456789\r\n0\r\n\r\n", "5\r\n\r\n\r\n\r\n\r\n0\r\n\r\n", "5;\x01\r\nhello\r\n0\r\n\r\n", "5;\x80\r\nhello\r\n0\r\n\r\n",
	"GET /inner HTTP/1.1\r\nHost: i\r\n\r\n", "0\r\n\r\nGET /inner HTTP/1.1\r\nHost: i\r\n\r\n", "5\r\nhello\r\n0\r\n\r\nGET /inner HTTP/1.1\r\nHost: i\r\nX: ",
}

func request(rng *rand.Rand) []byte {
	target := "/a"
	if rng.Intn(6) == 0 {
		target = targets[rng.Intn(len(targets))]
	}
	method := pick(rng, "GET", "POST", "POST", "POST", "PUT", "HEAD", "DELETE", "OPTIONS", "PATCH")
	if rng.Intn(15) == 0 {
		method = pick(rng, "get", "Post", "PURGE", "CONNECT", "TRACE", "G\tET", "GET ", " GET", "M-SEARCH", "PRI", "", "GE\x80", "\r\nGET", "\r\n\r\nGET", "\nGET", "\rGET", "G(T")
	}
	version := "HTTP/1.1"
	if rng.Intn(12) == 0 {
		version = pick(rng, "HTTP/1.0", "HTTP/1.2", "HTTP/1.01", "HTTP/2.0", "HTTP/0.9", "http/1.1", "HTTP/1.1 ", " HTTP/1.1", "HTTP/1.1x", "HTTP/01.1", "", "HTTP/1", "HTTP/1,1", "\tHTTP/1.1")
	}
	space := func() string {
		if rng.Intn(60) == 0 {
			return pick(rng, "  ", "\t", "\x0b", "", "\r")
		}
		return " "
	}
	end := "\r\n"
	lines := []string{}
	if rng.Intn(40) != 0 {
		lines = append(lines, "Host: a.example")
	}
	for range rng.Intn(3) {
		lines = append(lines, fields[rng.Intn(len(fields))])
	}
	// Mostly a body that fits what the head says
	body := bodies[rng.Intn(len(bodies))]
	if rng.Intn(3) == 0 {
		body = "5\r\nhello\r\n0\r\n\r\n"
	}
	if method != "GET" && method != "HEAD" || rng.Intn(4) == 0 {
		switch rng.Intn(5) {
		case 0, 1:
			lines = append(lines, "Transfer-Encoding: chunked")
		case 2:
			lines = append(lines, fmt.Sprintf("Content-Length: %d", len(body)))
		}
	} else if rng.Intn(3) != 0 {
		body = ""
	}
	rng.Shuffle(len(lines), func(i, j int) { lines[i], lines[j] = lines[j], lines[i] })
	out := bytes.NewBufferString(method + space() + target + space() + version + end)
	for _, line := range lines {
		out.WriteString(line)
		if rng.Intn(80) == 0 {
			out.WriteString(pick(rng, "\n", "\r", "\r\r\n", "\n\r\n", "\x00\r\n"))
		} else {
			out.WriteString(end)
		}
	}
	out.WriteString(end + body)
	bytes := out.Bytes()
	for rng.Intn(6) == 0 && len(bytes) > 2 {
		bytes = spoil(rng, bytes)
	}
	return bytes
}

func spoil(rng *rand.Rand, bytes []byte) []byte {
	at := rng.Intn(len(bytes))
	switch rng.Intn(5) {
	case 0:
		return append(bytes[:at:at], bytes[at+1:]...)
	case 1:
		return append(append(bytes[:at:at], odd[rng.Intn(len(odd))]), bytes[at:]...)
	case 2:
		out := append([]byte{}, bytes...)
		out[at] = odd[rng.Intn(len(odd))]
		return out
	case 3:
		out := append([]byte{}, bytes...)
		out[at] ^= 1 << rng.Intn(8)
		return out
	default:
		end := min(at+1+rng.Intn(12), len(bytes))
		return append(append(bytes[:end:end], bytes[at:end]...), bytes[end:]...)
	}
}

const marker = "GET /marker HTTP/1.1\r\nHost: m.example\r\n\r\n"

// What a server read, request by request, up to the first that it refused
func readings(address string, sent []byte) []string {
	conn, err := net.Dial("tcp", address)
	if err != nil {
		panic(err)
	}
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(10 * time.Second))
	conn.Write(sent)
	conn.(*net.TCPConn).CloseWrite()
	all, err := io.ReadAll(conn)
	out := []string{}
	for len(all) > 0 {
		end := bytes.Index(all, []byte("\r\n\r\n"))
		if end < 0 {
			return append(out, "half an answer")
		}
		head := string(all[:end])
		all = all[end+4:]
		if strings.HasPrefix(head, "HTTP/1.1 100") {
			continue
		}
		if !strings.HasPrefix(head, "HTTP/1.1 200") {
			return append(out, "no: "+strings.SplitN(head, "\r\n", 2)[0])
		}
		_, read, ok := strings.Cut(head, "X-Read: ")
		if !ok {
			return append(out, "odd: "+head)
		}
		read, _, _ = strings.Cut(read, "\r\n")
		out = append(out, strings.TrimRight(read, " "))
		if !strings.HasPrefix(read, "HEAD ") {
			all = bytes.TrimPrefix(all, []byte("4\r\nread\r\n0\r\n\r\n"))
			all = bytes.TrimPrefix(all, []byte("read"))
		}
	}
	if err != nil && !strings.Contains(err.Error(), "reset") {
		return append(out, "no: "+err.Error()[max(0, len(err.Error())-20):])
	}
	return append(out, "end")
}

func shown(read string) string {
	parts := strings.Split(read, " ")
	for i, part := range parts {
		words := strings.Split(part, ".")
		for j, word := range words {
			if raw, err := hex.DecodeString(strings.TrimLeft(word, "=,")); err == nil && len(raw) > 0 {
				words[j] = fmt.Sprintf("%q", raw)
			}
		}
		parts[i] = strings.Join(words, "")
	}
	return strings.Join(parts, " ")
}

type goMirror struct{}

func (goMirror) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(r.Body)
	if err != nil {
		panic(http.ErrAbortHandler)
	}
	list := []string{}
	for name, values := range r.Header {
		if name = strings.ToLower(name); strings.HasPrefix(name, "x-") {
			for _, value := range values {
				list = append(list, hex.EncodeToString([]byte(name))+".="+hex.EncodeToString([]byte(value))+".")
			}
		}
	}
	sort.Strings(list)
	method := r.Method
	if !strings.Contains(" GET HEAD POST PUT DELETE OPTIONS PATCH ", " "+method+" ") {
		method = "OTHER"
	}
	w.Header().Set("X-Read", fmt.Sprintf("%s %x. %x. %x. %s", method, r.RequestURI, r.Host, body, strings.Join(list, ",")))
	io.WriteString(w, "read")
}

func requests(seed int64, count int, mirror, script string) {
	ours, stopOurs := child(mirror)
	defer stopOurs()
	node, stopNode := child("node", script)
	defer stopNode()
	listener, _ := net.Listen("tcp", "127.0.0.1:0")
	quiet := &http.Server{Handler: goMirror{}, ErrorLog: log.New(io.Discard, "", 0)}
	go quiet.Serve(listener)
	others := map[string]string{"Go": listener.Addr().String(), "Node": node}
	tally := &tally{counts: map[string]int{}, samples: map[string]string{}}
	var next atomic.Int64
	var group sync.WaitGroup
	for range 12 {
		group.Add(1)
		go func() {
			defer group.Done()
			for {
				index := next.Add(1)
				if index > int64(count) {
					return
				}
				rng := rand.New(rand.NewSource(seed*50_000_017 + index))
				sent := append(request(rng), marker...)
				sent = append(sent, marker...)
				our := readings(ours, sent)
				if len(our) > 1 {
					tally.add("a request that ours takes", "")
				} else {
					tally.add("a request that ours refuses first: "+our[0], "")
				}
				for name, address := range others {
					their := readings(address, sent)
					if len(their) > 1 {
						tally.add("a request that "+name+" takes", "")
					}
					for i := range our {
						is_end := i == len(our)-1
						if i >= len(their) {
							break
						}
						if is_end {
							if our[i] == "end" && their[i] != "end" && !strings.HasPrefix(their[i], "no") && !strings.HasPrefix(their[i], "half") {
								tally.add(name+" read more requests than ours, which ended without a refusal", fmt.Sprintf("%q\n         %s", sent, shown(their[i])))
							}
							break
						}
						if i == len(their)-1 {
							tally.add(fmt.Sprintf("ours took what %s refused: %.40s", name, their[i]), fmt.Sprintf("%q\n         ours: %s", sent, shown(our[i])))
							break
						}
						if our[i] != their[i] {
							a, b := strings.Split(our[i], " "), strings.Split(their[i], " ")
							what := ""
							for j, part := range []string{"method", "target", "host", "body", "fields"} {
								if j < len(a) && j < len(b) && a[j] != b[j] {
									what += " " + part
								}
							}
							tally.add(name+" read another"+what, fmt.Sprintf("%q\n         ours: %s\n         %s: %s", sent, shown(our[i]), name, shown(their[i])))
							break
						}
					}
				}
			}
		}()
	}
	group.Wait()
	tally.print()
}

// ---- Responses

var responseFields = append([]string{
	"Connection: X-A", "Connection: keep-alive", "Keep-Alive: timeout=5", "Content-Encoding: gzip", "Date: x", "Server: x", "Set-Cookie: a=b\r\nSet-Cookie: c=d", "Location: /x", "Location: http://a\r\n b",
	"Proxy-Connection: x", "Upgrade: x", "Trailer: X", "Content-Type: a/b",
}, fields...)

func response(rng *rand.Rand) []byte {
	status := pick(rng, "200 OK", "200 OK", "200 OK", "200 OK", "200", "200 ", "404 Not Found", "500 X", "204 No Content", "304 Not Modified", "302 Found", "206 P", "101 S", "199 X", "600 X", "999 X", "099 X", "2000 X", "20 X", "+20 X", "200\tOK",
		"200 \x80", "200 a\rb", "200 a\x01")
	version := "HTTP/1.1"
	if rng.Intn(12) == 0 {
		version = pick(rng, "HTTP/1.0", "HTTP/1.2", "HTTP/2.0", "http/1.1", "ICY", " HTTP/1.1", "HTTP/1.1 ", "HTTP/1.10", "\r\nHTTP/1.1", "")
	}
	out := ""
	for rng.Intn(8) == 0 {
		out += pick(rng, "HTTP/1.1 100 Continue\r\n\r\n", "HTTP/1.1 103 Early\r\nLink: x\r\n\r\n", "HTTP/1.1 100 Continue\r\nContent-Length: 5\r\n\r\n", "HTTP/1.1 102 P\r\nTransfer-Encoding: chunked\r\n\r\n", "HTTP/1.1 100\r\n\r\n", "HTTP/1.1 101 S\r\n\r\n")
	}
	out += version + " " + status + "\r\n"
	lines := []string{}
	for range rng.Intn(4) {
		lines = append(lines, responseFields[rng.Intn(len(responseFields))])
	}
	body := bodies[rng.Intn(len(bodies))]
	switch rng.Intn(5) {
	case 0, 1:
		lines = append(lines, "Transfer-Encoding: chunked")
	case 2:
		lines = append(lines, fmt.Sprintf("Content-Length: %d", len(body)))
	}
	rng.Shuffle(len(lines), func(i, j int) { lines[i], lines[j] = lines[j], lines[i] })
	for _, line := range lines {
		out += line
		if rng.Intn(80) == 0 {
			out += pick(rng, "\n", "\r", "\r\r\n", "\n\r\n", "\x00\r\n")
		} else {
			out += "\r\n"
		}
	}
	bytes := []byte(out + "\r\n" + body)
	for rng.Intn(6) == 0 && len(bytes) > 2 {
		bytes = spoil(rng, bytes)
	}
	return bytes
}

func fetch(client *http.Client, method, url string) string {
	request, err := http.NewRequest(method, url, nil)
	if err != nil {
		panic(err)
	}
	answer, err := client.Do(request)
	if err != nil {
		return "no: " + err.Error()[strings.LastIndex(err.Error(), "\": ")+3:]
	}
	defer answer.Body.Close()
	body, err := io.ReadAll(answer.Body)
	if err != nil {
		return "no: cut, " + err.Error()
	}
	list := []string{}
	for name, values := range answer.Header {
		if strings.HasPrefix(name, "X-") && name != "X-Id" || name == "Location" || name == "Set-Cookie" || name == "Content-Type" {
			list = append(list, fmt.Sprintf("%s=%q", name, values))
		}
	}
	sort.Strings(list)
	return fmt.Sprintf("%d | %q | %s", answer.StatusCode, body, strings.Join(list, ", "))
}

func responses(seed int64, count int, fuzz string) {
	listener, _ := net.Listen("tcp", "127.0.0.1:0")
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				request, err := http.ReadRequest(bufio.NewReader(conn))
				if err != nil {
					fmt.Println("our client sent something odd:", err)
					return
				}
				path := request.URL.Path
				index, _ := strconv.ParseInt(path[strings.LastIndex(path, "/")+1:], 10, 64)
				conn.Write(response(rand.New(rand.NewSource(seed*50_000_017 + index))))
			}()
		}
	}()
	_, port, _ := net.SplitHostPort(listener.Addr().String())
	ours, stop := child(fuzz, "serve", port, "536870912")
	defer stop()
	client := &http.Client{
		Transport:     &http.Transport{DisableCompression: true, MaxIdleConnsPerHost: 20},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		Timeout:       10 * time.Second,
	}
	alone := &http.Client{Transport: &http.Transport{DisableCompression: true, DisableKeepAlives: true}, CheckRedirect: client.CheckRedirect, Timeout: 10 * time.Second}
	tally := &tally{counts: map[string]int{}, samples: map[string]string{}}
	var next atomic.Int64
	var group sync.WaitGroup
	for range 12 {
		group.Add(1)
		go func() {
			defer group.Done()
			for {
				index := next.Add(1)
				if index > int64(count) {
					return
				}
				method := []string{"GET", "GET", "GET", "HEAD", "DELETE"}[index%5]
				their := fetch(alone, method, fmt.Sprintf("http://127.0.0.1:%s/%d", port, index))
				gather := ""
				if index%2 == 0 {
					gather = "&gather=100000"
				}
				our := fetch(client, method, fmt.Sprintf("http://%s/through?id=x&to=/%d%s", ours, index, gather))
				sent := func() string {
					return fmt.Sprintf("%s: %q", method, response(rand.New(rand.NewSource(seed*50_000_017+index))))
				}
				switch {
				case strings.HasPrefix(our, "no: "):
					// The answer broke off, as it has to when the upstream's did.
					if strings.HasPrefix(their, "no: ") {
						tally.add("both refuse, ours after it began to pass it on: "+our, "")
					} else {
						tally.add("ours began, and broke off what Go took: "+our, sent()+"\n         Go: "+their)
					}
				case strings.HasPrefix(our, "502 "):
					if strings.HasPrefix(their, "no: ") {
						tally.add("both refuse", "")
					} else {
						tally.add("ours refuses what Go takes", "")
						if os.Getenv("SHOW") != "" {
							fmt.Println("refused:", sent())
						}
					}
				case strings.HasPrefix(their, "no: "):
					tally.add("ours took what Go refused: "+their, sent()+"\n         ours: "+our)
				case our != their:
					a, b := strings.SplitN(our, " | ", 3), strings.SplitN(their, " | ", 3)
					what := ""
					for i, part := range []string{"status", "body", "fields"} {
						if a[i] != b[i] {
							what += " " + part
						}
					}
					tally.add("read differently:"+what, sent()+"\n         ours: "+our+"\n         Go:   "+their)
				default:
					tally.add("both read the same", "")
				}
			}
		}()
	}
	group.Wait()
	tally.print()
	compared := 0
	for _, number := range tally.counts {
		compared += number
	}
	silent = silent || compared != count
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
	seed, _ := strconv.ParseInt(os.Args[2], 10, 64)
	count, _ := strconv.Atoi(os.Args[3])
	start := time.Now()
	if os.Args[1] == "requests" {
		requests(seed, count, os.Args[4], os.Args[5])
	} else {
		responses(seed, count, os.Args[4])
	}
	fmt.Printf("seed %d, %d of %s in %.0f s\n", seed, count, os.Args[1], time.Since(start).Seconds())
	if silent {
		fmt.Println("WRONG: a server was gone, or not all were compared")
		os.Exit(1)
	}
}
