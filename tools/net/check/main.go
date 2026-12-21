// Checks crates/http's demo server (tools/net/tests/serve.rs) with Go's client, and compares its answers with Go's server.
//
//	check client  ADDRESS                    Go's net/http client: keep-alive, bodies both ways, many at once
//	check compare ADDRESS                    odd requests, sent to it and to Go's net/http
//	check load    ADDRESS PID PATH CLIENTS SECONDS     closed loop on keep-alive connections; CPU time per request
//	check sockets ADDRESS PID COUNT EVENTS SIZE EVERY  idle WebSockets, and then a stream of events to all of them
//	check hello                              Go's net/http with a small answer, to load the same way
package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

func must(err error) {
	if err != nil {
		panic(err)
	}
}

func number(text string) int {
	n, err := strconv.Atoi(text)
	must(err)
	return n
}

func main() {
	// Linux remembers each connection of the whole machine for up to two minutes, and beyond 262,144 nobody on it gets a new one.
	if interfaces, err := net.Interfaces(); err != nil || len(interfaces) != 1 || interfaces[0].Flags&net.FlagLoopback == 0 {
		fmt.Fprintln(os.Stderr, "this opens thousands of connections and runs only on a loopback of its own, with the server in there, too: bwrap --dev-bind / / --unshare-net --unshare-pid --proc /proc --die-with-parent sh -c 'SERVER .. & check ..'")
		os.Exit(2)
	}
	switch os.Args[1] {
	case "client":
		client(os.Args[2])
	case "compare":
		compare(os.Args[2])
	case "load":
		load(os.Args[2], os.Args[3], os.Args[4], number(os.Args[5]), number(os.Args[6]))
	case "sockets":
		sockets(os.Args[2], os.Args[3], number(os.Args[4]), number(os.Args[5]), number(os.Args[6]), number(os.Args[7]))
	case "hello":
		listener, err := net.Listen("tcp", "127.0.0.1:0")
		must(err)
		fmt.Println(listener.Addr(), os.Getpid())
		must(http.Serve(listener, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			w.Header().Set("Content-Type", "application/json")
			w.Write([]byte(`{"version":"0.4.0"}`))
		})))
	}
}

// What the process has used, in seconds: user, system.
func cpu(pid string) (float64, float64) {
	bytes, err := os.ReadFile("/proc/" + pid + "/stat")
	must(err)
	fields := strings.Fields(string(bytes[strings.LastIndexByte(string(bytes), ')')+2:]))
	user, _ := strconv.ParseFloat(fields[11], 64)
	system, _ := strconv.ParseFloat(fields[12], 64)
	return user / 100, system / 100
}

func resident(pid string) int {
	bytes, err := os.ReadFile("/proc/" + pid + "/statm")
	must(err)
	return number(strings.Fields(string(bytes))[1]) * 4
}

// ---- Go's client

func client(address string) {
	checks := 0
	ok := func(is bool, what string, args ...any) {
		checks++
		if !is {
			fmt.Printf("WRONG: "+what+"\n", args...)
			os.Exit(1)
		}
	}
	transport := &http.Transport{MaxIdleConnsPerHost: 64, ExpectContinueTimeout: 2 * time.Second}
	c := &http.Client{Transport: transport, Timeout: 60 * time.Second}
	base := "http://" + address
	read := func(response *http.Response, err error) (int, []byte) {
		must(err)
		body, err := io.ReadAll(response.Body)
		must(err)
		response.Body.Close()
		return response.StatusCode, body
	}
	status, body := read(c.Get(base + "/hello"))
	ok(status == 200 && string(body) == `{"version":"0.4.0"}`, "hello: %d %s", status, body)

	// 64 at once, on connections that are kept
	var wait sync.WaitGroup
	var bad atomic.Int64
	for i := 0; i < 64; i++ {
		wait.Add(1)
		go func() {
			defer wait.Done()
			for j := 0; j < 200; j++ {
				sent := bytes.Repeat([]byte{byte(i), byte(j)}, i*j%5000)
				status, got := read(c.Post(base+"/echo", "application/octet-stream", bytes.NewReader(sent)))
				if status != 200 || !bytes.Equal(got, sent) {
					bad.Add(1)
				}
			}
		}()
	}
	wait.Wait()
	ok(bad.Load() == 0, "%d echoes were wrong", bad.Load())
	fmt.Println("12800 echoes over 64 connections")

	// Bodies of 50 MB, with a length and in chunks, and with `Expect: 100-continue`
	big := make([]byte, 50_000_000)
	for i := range big {
		big[i] = byte(i / 13)
	}
	sum := uint64(0)
	for _, b := range big {
		sum = sum*31 + uint64(b)
	}
	want := fmt.Sprintf("%d %d", len(big), sum)
	status, body = read(c.Post(base+"/upload", "x", bytes.NewReader(big)))
	ok(status == 200 && string(body) == want, "upload: %d %s", status, body)
	status, body = read(c.Post(base+"/upload", "x", io.MultiReader(bytes.NewReader(big))))
	ok(status == 200 && string(body) == want, "upload in chunks: %d %s", status, body)
	request, _ := http.NewRequest("PUT", base+"/upload", bytes.NewReader(big))
	request.Header.Set("Expect", "100-continue")
	status, body = read(c.Do(request))
	ok(status == 200 && string(body) == want, "upload that asks first: %d %s", status, body)
	request, _ = http.NewRequest("PUT", base+"/refuse", bytes.NewReader(big))
	request.Header.Set("Expect", "100-continue")
	status, body = read(c.Do(request))
	ok(status == 401, "refused before the body: %d", status)
	status, _ = read(c.Post(base+"/echo?max=1000", "x", bytes.NewReader(big[:2000])))
	ok(status == 413, "too large: %d", status)

	for _, path := range []string{"/bytes?n=30000000", "/shared?n=30000000", "/stream?n=30000000", "/stream?n=30000000&length=30000000"} {
		response, err := c.Get(base + path)
		must(err)
		length := response.ContentLength
		_, body = read(response, nil)
		ok(len(body) == 30_000_000, "%s gave %d bytes", path, len(body))
		ok((length == -1) == (path == "/stream?n=30000000"), "%s has length %d", path, length)
	}
	response, err := c.Head(base + "/bytes?n=12345")
	must(err)
	ok(response.ContentLength == 12345, "HEAD: %d", response.ContentLength)
	response, err = c.Get(base + "/stream?n=300000&fail=100000")
	must(err)
	_, err = io.ReadAll(response.Body)
	ok(err != nil, "a stream that failed looked whole")
	response, err = c.Get(base + "/file")
	must(err)
	_, body = read(response, nil)
	file, err := os.ReadFile(os.Getenv("FILE"))
	must(err)
	ok(sha256.Sum256(body) == sha256.Sum256(file), "the file differs")
	fmt.Printf("%d checks passed\n", checks)
}

// ---- The same odd requests to two servers

func goHandler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, err := io.ReadAll(r.Body)
		if err != nil {
			w.WriteHeader(400)
			return
		}
		w.Write(body)
	})
}

type outcome struct {
	statuses []string
	closes   bool
}

func (o outcome) String() string {
	end := " open"
	if o.closes {
		end = " closed"
	}
	return strings.Join(o.statuses, ",") + end
}

// Sends bytes, and gives the statuses that come back within a while.
func try(address, request string) outcome {
	conn, err := net.Dial("tcp", address)
	must(err)
	defer conn.Close()
	conn.Write([]byte(request))
	reader := bufio.NewReader(conn)
	var result outcome
	for {
		conn.SetReadDeadline(time.Now().Add(400 * time.Millisecond))
		response, err := http.ReadResponse(reader, nil)
		if err != nil {
			if timeout, is := err.(net.Error); !is || !timeout.Timeout() {
				result.closes = true
			}
			return result
		}
		body, _ := io.ReadAll(response.Body)
		text := strconv.Itoa(response.StatusCode)
		if response.StatusCode == 200 {
			text += fmt.Sprintf("(%d)", len(body))
		}
		result.statuses = append(result.statuses, text)
	}
}

func compare(address string) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	must(err)
	quiet := &http.Server{Handler: goHandler(), ErrorLog: log.New(io.Discard, "", 0)}
	go quiet.Serve(listener)
	next := "GET /echo HTTP/1.1\r\nHost: a\r\n\r\n"
	cases := []struct{ what, request string }{
		{"a plain GET, twice", next + next},
		{"HTTP/1.0", "GET /echo HTTP/1.0\r\n\r\n"},
		{"HTTP/1.0, kept", "GET /echo HTTP/1.0\r\nConnection: keep-alive\r\n\r\n" + next},
		{"Connection: close", "GET /echo HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n" + next},
		{"an empty line first", "\r\n" + next},
		{"bare LF", "GET /echo HTTP/1.1\nHost: a\n\n"},
		{"bare LF in one field", "GET /echo HTTP/1.1\r\nHost: a\nX: y\r\n\r\n"},
		{"a folded field", "GET /echo HTTP/1.1\r\nHost: a\r\nX: y\r\n z\r\n\r\n"},
		{"a space before the colon", "GET /echo HTTP/1.1\r\nHost : a\r\n\r\n"},
		{"a field with no colon", "GET /echo HTTP/1.1\r\nHost: a\r\nX\r\n\r\n"},
		{"an empty name", "GET /echo HTTP/1.1\r\nHost: a\r\n: x\r\n\r\n"},
		{"a zero byte in a value", "GET /echo HTTP/1.1\r\nHost: a\r\nX: \x00\r\n\r\n"},
		{"a lone CR in a value", "GET /echo HTTP/1.1\r\nHost: a\r\nX: a\rb\r\n\r\n"},
		{"no Host", "GET /echo HTTP/1.1\r\n\r\n"},
		{"two Hosts", "GET /echo HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n"},
		{"a wrong Host", "GET /echo HTTP/1.1\r\nHost: a/b\r\n\r\n"},
		{"an absolute target", "GET http://a/echo HTTP/1.1\r\nHost: a\r\n\r\n"},
		{"OPTIONS *", "OPTIONS * HTTP/1.1\r\nHost: a\r\n\r\n"},
		{"a # in the target", "GET /echo#x HTTP/1.1\r\nHost: a\r\n\r\n"},
		{"a wrong % code", "GET /echo%zz HTTP/1.1\r\nHost: a\r\n\r\n"},
		{"two spaces", "GET  /echo HTTP/1.1\r\nHost: a\r\n\r\n"},
		{"no version", "GET /echo\r\nHost: a\r\n\r\n"},
		{"HTTP/1.2", "GET /echo HTTP/1.2\r\nHost: a\r\n\r\n"},
		{"HTTP/2.0", "GET /echo HTTP/2.0\r\nHost: a\r\n\r\n"},
		{"HTTP/2's preface", "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"},
		{"a method that isn't a token", "G@T /echo HTTP/1.1\r\nHost: a\r\n\r\n"},
		{"TLS", "\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03" + strings.Repeat("x", 500)},
		{"a body", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nhello" + next},
		{"length and coding", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n" + next},
		{"the same length twice", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\nhello"},
		{"two lengths", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello"},
		{"a list of lengths", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5, 5\r\n\r\nhello"},
		{"length +5", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: +5\r\n\r\nhello"},
		{"length 05", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 05\r\n\r\nhello"},
		{"an empty length", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: \r\n\r\n"},
		{"a huge length", "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 99999999999999999999\r\n\r\n"},
		{"gzip, chunked", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n"},
		{"identity", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: identity\r\n\r\n"},
		{"chunked twice", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"},
		{"chunked in 1.0", "POST /echo HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"},
		{"chunks", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n" + next},
		{"chunks with an extension", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5;x=y\r\nhello\r\n0\r\n\r\n" + next},
		{"chunks with trailers", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\nX: y\r\n\r\n" + next},
		{"chunks with bare LF", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5\nhello\n0\n\n"},
		{"a chunk's size with a space", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5 \r\nhello\r\n0\r\n\r\n" + next},
		{"a chunk's size 0x5", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n0x5\r\nhello\r\n0\r\n\r\n"},
		{"a chunk that is too long", "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nhello\r\n0\r\n\r\n"},
		{"Expect: something else", "POST /echo HTTP/1.1\r\nHost: a\r\nExpect: tea\r\nContent-Length: 0\r\n\r\n"},
		{"a field of 30 KB", "GET /echo HTTP/1.1\r\nHost: a\r\nX: " + strings.Repeat("x", 30_000) + "\r\n\r\n"},
		{"1100 fields", "GET /echo HTTP/1.1\r\nHost: a\r\n" + strings.Repeat("X: y\r\n", 1100) + "\r\n"},
	}
	same := 0
	fmt.Printf("%-32s %-22s %s\n", "", "ours", "Go")
	for _, it := range cases {
		ours, theirs := try(address, it.request), try(listener.Addr().String(), it.request)
		mark := ""
		if ours.String() == theirs.String() {
			same++
		} else {
			mark = "  <-"
		}
		fmt.Printf("%-32s %-22v %v%s\n", it.what, ours, theirs, mark)
	}
	fmt.Printf("%d of %d the same\n", same, len(cases))
}

// ---- Load

func load(address, pid, path string, clients, seconds int) {
	request := []byte("GET " + path + " HTTP/1.1\r\nHost: pds.example.com\r\nUser-Agent: check/1.0\r\nAccept: */*\r\n" +
		"Accept-Encoding: gzip\r\nAuthorization: Bearer " + strings.Repeat("x", 300) + "\r\n\r\n")
	var done atomic.Int64
	var measuring, stop atomic.Bool
	var wait sync.WaitGroup
	times := make([][]time.Duration, clients)
	for i := 0; i < clients; i++ {
		conn, err := net.Dial("tcp", address)
		must(err)
		wait.Add(1)
		go func() {
			defer wait.Done()
			defer conn.Close()
			buffer := make([]byte, 256*1024)
			for !stop.Load() {
				start := time.Now()
				_, err := conn.Write(request)
				must(err)
				got, need := 0, 0
				for need == 0 || got < need {
					n, err := conn.Read(buffer[got:])
					must(err)
					got += n
					if need == 0 {
						if end := bytes.Index(buffer[:got], []byte("\r\n\r\n")); end >= 0 {
							at := bytes.Index(buffer[:end], []byte("Content-Length: "))
							text := buffer[at+16 : end+2]
							need = end + 4 + number(string(text[:bytes.IndexByte(text, '\r')]))
						}
					}
				}
				if measuring.Load() {
					done.Add(1)
					times[i] = append(times[i], time.Since(start))
				}
			}
		}()
	}
	time.Sleep(500 * time.Millisecond)
	user, system := cpu(pid)
	measuring.Store(true)
	start := time.Now()
	time.Sleep(time.Duration(seconds) * time.Second)
	measuring.Store(false)
	passed := time.Since(start).Seconds()
	user2, system2 := cpu(pid)
	count := float64(done.Load())
	stop.Store(true)
	wait.Wait()
	var all []time.Duration
	for _, some := range times {
		all = append(all, some...)
	}
	sort.Slice(all, func(i, j int) bool { return all[i] < all[j] })
	fmt.Printf("%-10s %4d clients  %8.0f requests/s  CPU us/request: %5.2f user %5.2f system %5.2f both  core %3.0f%%  p50 %v p99 %v\n",
		path, clients, count/passed, (user2-user)*1e6/count, (system2-system)*1e6/count, (user2-user+system2-system)*1e6/count,
		(user2-user+system2-system)/passed*100, all[len(all)/2], all[len(all)*99/100])
}

// ---- WebSockets

func sockets(address, pid string, count, events, size, every int) {
	var limit syscall.Rlimit
	must(syscall.Getrlimit(syscall.RLIMIT_NOFILE, &limit))
	limit.Cur = limit.Max
	must(syscall.Setrlimit(syscall.RLIMIT_NOFILE, &limit))
	before := resident(pid)
	conns := make([]net.Conn, count)
	start := time.Now()
	for i := range conns {
		// Loopback has room for many more ports if each group has its own source address.
		dialer := net.Dialer{LocalAddr: &net.TCPAddr{IP: net.IPv4(127, 0, 1, byte(1+i/5000))}}
		conn, err := dialer.Dial("tcp", address)
		must(err)
		fmt.Fprintf(conn, "GET /events?cursor=%s HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"+
			"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n", os.Getenv("CURSOR"))
		conns[i] = conn
	}
	buffer := make([]byte, 1024)
	for _, conn := range conns {
		n, err := conn.Read(buffer)
		must(err)
		if !strings.HasPrefix(string(buffer[:n]), "HTTP/1.1 101 ") {
			panic(string(buffer[:n]))
		}
	}
	fmt.Printf("%d WebSockets opened in %v; %.1f KiB each in the server's memory\n", count, time.Since(start).Round(time.Millisecond),
		float64(resident(pid)-before)/float64(count))

	user, system := cpu(pid)
	time.Sleep(5 * time.Second)
	user2, system2 := cpu(pid)
	fmt.Printf("idle: %.2f%% of a core\n", (user2-user+system2-system)/5*100)

	frame := size + 2
	if size >= 126 {
		frame = size + 4
	}
	if size >= 65536 {
		frame = size + 10
	}
	var wait sync.WaitGroup
	var wrong atomic.Int64
	for _, conn := range conns {
		wait.Add(1)
		go func() {
			defer wait.Done()
			head := make([]byte, frame-size)
			for left := events; left > 0; {
				_, err := io.ReadFull(conn, head[:2])
				must(err)
				if head[0] == 0x89 && head[1] == 0 {
					continue // a ping, since opening them all took a while
				}
				_, err = io.ReadFull(conn, head[2:])
				must(err)
				if head[0] != 0x82 || (size >= 126 && size < 65536 && int(binary.BigEndian.Uint16(head[2:])) != size) {
					wrong.Add(1)
				}
				_, err = io.CopyN(io.Discard, conn, int64(size))
				must(err)
				left--
			}
			var err error
			must(err)
		}()
	}
	user, system = cpu(pid)
	start = time.Now()
	response, err := http.Get(fmt.Sprintf("http://%s/emit?n=%d&size=%d&every_us=%d", address, events, size, every))
	must(err)
	response.Body.Close()
	wait.Wait()
	passed := time.Since(start).Seconds()
	user2, system2 = cpu(pid)
	total := float64(count * events)
	fmt.Printf("%d events of %d bytes to each, %d wrong: %.2f s, %.0f messages/s, CPU us/message: %.2f user %.2f system; %.0f%% of a core; now %.1f KiB each\n",
		events, size, wrong.Load(), passed, total/passed, (user2-user)*1e6/total, (system2-system)*1e6/total,
		(user2-user+system2-system)/passed*100, float64(resident(pid)-before)/float64(count))
	for _, conn := range conns {
		conn.Close()
	}
}
