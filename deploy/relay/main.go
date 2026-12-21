// Command relay is the only way in to the server and the only way out of it. The
// server's network has nothing but a loopback interface, and unix sockets in two
// folders, which the server can't see, lead out of it:
//
//	relay -in /in/http.sock=127.0.0.1:2583 -out 127.0.0.1:2584=/out/egress.sock
//
// Bytes pass unchanged. A half-closed connection stays half-closed. There is no
// time limit: the server has its own, and so have cloudflared and the egress proxy.
package main

import (
	"flag"
	"io"
	"log"
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"diamondback/deploy/backlog"
)

// What waits in the kernel counts for the container, and left alone the kernel keeps megabytes for each connection. So one
// visitor with 4,000 requests that never end could have this process killed, and the server would be cut off. With these a connection takes
// 420 KiB at most (the kernel counts a buffer twice), and all of them less than the memory that start gives. Smaller ones
// than 128 KiB make long bodies crawl: over loopback a segment has 64.
//
// -most is how many connections may be open at once, above which a new one is closed at the door. It has to be above the
// server's own DIAMONDBACK_CONNECTIONS, with room, so that the server decides whose request gives way (it ends idle ones, then
// those that only wait for a close, then the slowest unfinished of the client with the most) and the relay turns nobody away
// as long as the server is well. deploy sets both. The default is for a relay that is run by hand.
const (
	defaultMost = 4000
	tcpBuffer   = 128 << 10
	unixBuffer  = 64 << 10
)

func bound(c net.Conn) {
	switch c := c.(type) {
	case *net.TCPConn:
		c.SetReadBuffer(tcpBuffer)
		c.SetWriteBuffer(tcpBuffer)
	case *net.UnixConn:
		c.SetWriteBuffer(unixBuffer) // what the other side has sent counts for the other side
	}
}

func main() {
	log.SetFlags(0)
	log.SetPrefix("relay: ")
	in := flag.String("in", "", "unix socket=server's address")
	out := flag.String("out", "", "address=unix socket")
	rate := flag.Float64("rate", 0, "how many bytes a second all connections of -out get together from its socket, evenly shared; 0: no limit")
	most := flag.Int("most", defaultMost, "how many connections may be open at once; set above the server's DIAMONDBACK_CONNECTIONS, with room")
	flag.Parse()
	if *most < 1 {
		log.Fatal("most has to be at least 1")
	}
	from, server, ok := strings.Cut(*in, "=")
	address, proxy, ok2 := strings.Cut(*out, "=")
	if !ok && *in != "" || !ok2 || *rate < 0 {
		log.Fatal("usage: relay [-in SOCKET=ADDRESS] -out ADDRESS=SOCKET [-rate BYTES]")
	}
	var inside net.Listener
	if *in != "" {
		inside = listen("unix", from)
	}
	outside := listen("tcp", address)
	log.Print("ready")
	if inside != nil {
		go serve(inside, "tcp", server, nil, *most)
	}
	var answers *share
	if *rate > 0 {
		answers = &share{rate: *rate}
	}
	serve(outside, "unix", proxy, answers, *most)
}

func listen(network, address string) net.Listener {
	if network == "unix" {
		// Left behind by one that was killed.
		if err := os.Remove(address); err != nil && !os.IsNotExist(err) {
			log.Fatal(err)
		}
	}
	l, err := net.Listen(network, address)
	if err != nil {
		log.Fatal(err)
	}
	if network == "unix" {
		// The folder's group may connect, and nobody else.
		if err := os.Chmod(address, 0o660); err != nil {
			log.Fatal(err)
		}
	}
	if err := backlog.Raise(l.(syscall.Conn)); err != nil {
		log.Fatal(err)
	}
	if network == "tcp" && !l.Addr().(*net.TCPAddr).IP.IsLoopback() {
		log.Fatalf("%s is not a loopback address", address)
	}
	return l
}

type halfCloser interface {
	net.Conn
	CloseWrite() error
}

// serve passes on each connection to the address. answers, if there is one, says when what comes back may go. No more than
// most are open at once; beyond that a new one is closed at the door, and a line says how many were turned away, at most one
// a minute. The server's own limit should bite first, so a line here means something is wrong: the server is down, or its
// limit is set too high for this most.
func serve(l net.Listener, network, address string, answers *share, most int) {
	var open atomic.Int64
	var said atomic.Int64
	// At most one line a second, whatever a visitor does.
	say := func(what string, err error) {
		if now := time.Now().Unix(); said.Swap(now) != now {
			log.Printf("%s %s: %v", what, filepath.Base(address), err)
		}
	}
	// Turned away since the last line about it, and when that line was. At most one line a minute, so a flood can't fill the log.
	var away struct {
		sync.Mutex
		count int64
		told  time.Time
	}
	for {
		from, err := l.Accept()
		if err != nil {
			say("accept for", err)
			time.Sleep(50 * time.Millisecond)
			continue
		}
		if open.Add(1) > int64(most) {
			open.Add(-1)
			from.Close()
			away.Lock()
			away.count++
			if now := time.Now(); now.Sub(away.told) >= time.Minute {
				log.Printf("%s is full at %d connections, and turns requests away: %d since the last such line. The server's DIAMONDBACK_CONNECTIONS may be too near this, or the server may be down", filepath.Base(address), most, away.count)
				away.count, away.told = 0, now
			}
			away.Unlock()
			continue
		}
		go func() {
			defer open.Add(-1)
			defer from.Close()
			to, err := net.DialTimeout(network, address, 5*time.Second)
			if err != nil {
				say("no connection to", err)
				return
			}
			defer to.Close()
			bound(from)
			bound(to)
			join(from.(halfCloser), to.(halfCloser), answers)
		}()
	}
}

func join(a, b halfCloser, answers *share) {
	done := make(chan struct{})
	pipe := func(to, from halfCloser, share *share) {
		var words io.Writer = to
		if share != nil {
			words = &writer{Writer: to, share: share}
		}
		if _, err := io.Copy(words, from); err != nil {
			// Broken: the other direction ends as well, and the client must not
			// take what it has for the whole.
			reset(a)
			reset(b)
		} else {
			to.CloseWrite()
		}
		done <- struct{}{}
	}
	go pipe(b, a, nil)
	go pipe(a, b, answers)
	<-done
	<-done
}

func reset(c net.Conn) {
	if t, ok := c.(*net.TCPConn); ok {
		t.SetLinger(0)
	}
	c.Close()
}
