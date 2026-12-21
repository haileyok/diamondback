package main

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"time"
)

// sweep asks for everything, in good and in broken ways, at the place where
// cloudflared would, and prints every answer as it came. deploy/check-answers
// looks for what no visitor should learn. It says nothing about right answers.
//
//	sweep SOCKET HOST METHOD...
func sweep(args []string) error {
	if len(args) < 3 {
		return errors.New("usage: sweep SOCKET HOST METHOD...")
	}
	socket, host := args[0], args[1]
	// What cloudflared adds, for an address that is nobody's.
	head := "Host: " + host + "\r\nCF-Connecting-IP: 203.0.113.7\r\nX-Forwarded-For: 203.0.113.7\r\nX-Forwarded-Proto: https\r\nConnection: close\r\n"
	n := 0
	send := func(text string) {
		n++
		first, _, _ := strings.Cut(text, "\r\n")
		if len(first) > 150 {
			first = first[:150] + "..."
		}
		fmt.Printf("\n>>> %q\n", first)
		c, err := net.Dial("unix", socket)
		if err != nil {
			fmt.Println("no connection:", err)
			return
		}
		defer c.Close()
		c.SetDeadline(time.Now().Add(15 * time.Second))
		go io.WriteString(c, text)
		answer, err := http.ReadResponse(bufio.NewReader(c), nil)
		if err != nil {
			fmt.Println("no answer:", err)
			return
		}
		body, _ := io.ReadAll(io.LimitReader(answer.Body, 1<<20))
		fmt.Println(answer.Status)
		answer.Header.Write(writer{})
		fmt.Printf("%s\n", body)
	}
	get := func(path, more string) { send("GET " + path + " HTTP/1.1\r\n" + head + more + "\r\n") }
	post := func(path, more, body string) {
		send(fmt.Sprintf("POST %s HTTP/1.1\r\n%s%sContent-Length: %d\r\n\r\n%s", path, head, more, len(body), body))
	}
	json := "Content-Type: application/json\r\n"
	for _, method := range args[2:] {
		path := "/xrpc/" + method
		get(path, "")
		get(path+"?did=did:web:"+host+"&repo=x&collection=y&rkey=z&handle=nobody."+host+"&cid=q&limit=-1&cursor=%ff", "")
		get(path+"?did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa&cid=bafkreiaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "Authorization: Bearer e30.e30.AAAA\r\n")
		post(path, json, "{}")
		post(path, json, `{"identifier":"a","password":"b","repo":"did:web:`+host+`","collection":"app.bsky.feed.post","record":{"$type":"x"},"handle":"q","email":"q","writes":[1]}`)
		post(path, json+"Authorization: Basic YWRtaW46d3Jvbmc=\r\n", "{\"a\":")
		post(path, "Content-Type: text/plain\r\n", "\x00\xff")
		send("DELETE " + path + " HTTP/1.1\r\n" + head + "\r\n")
	}
	for _, path := range []string{"/", "/xrpc/", "/xrpc/_health", "/xrpc/a", "/xrpc/%00", "/xrpc/../../etc/passwd", "//etc/passwd", "/data", "/.env", "/.git/config",
		"/.well-known/did.json", "/.well-known/atproto-did", "/.well-known/oauth-protected-resource", "/.well-known/oauth-authorization-server",
		"/robots.txt", "/account", "/oauth/authorize", "/metrics", "/debug/pprof/", "/tls-check?domain=x." + host, "/%zz", "/" + strings.Repeat("a", 9000), "*", "http://192.0.2.1/"} {
		get(path, "")
	}
	for _, broken := range []string{
		"GET / HTTP/1.1\r\n\r\n", "GET / HTTP/3.7\r\nHost: x\r\n\r\n", "\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03\r\n\r\n", "GET /\r\n\r\n", "G\x00T / HTTP/1.1\r\nHost: x\r\n\r\n",
		"POST /xrpc/x HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n", "POST /xrpc/x HTTP/1.1\r\nHost: x\r\nContent-Length: -1\r\n\r\n",
		"POST /xrpc/x HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n", "GET / HTTP/1.1\r\nHost: x\r\nHost: y\r\n\r\n", "GET / HTTP/1.1\r\nHost: x\r\n a: b\r\n\r\n",
		"GET / HTTP/1.1\r\nHost: x\r\nA: " + strings.Repeat("a", 70000) + "\r\n\r\n",
		"GET /xrpc/com.atproto.sync.subscribeRepos HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 1\r\nSec-WebSocket-Key: x\r\n\r\n",
	} {
		send(broken)
	}
	fmt.Printf("\n%d requests\n", n)
	return nil
}

type writer struct{}

func (writer) Write(b []byte) (int, error) { fmt.Print(string(b)); return len(b), nil }
