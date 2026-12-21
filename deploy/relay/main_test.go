package main

import (
	"bytes"
	"crypto/rand"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// pair starts a relay from a unix socket to a TCP server, and gives a client's
// connection and the server's.
func pair(t *testing.T) (client, server halfCloser) {
	t.Helper()
	behind, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "s")
	in := listen("unix", path)
	if info, err := os.Stat(path); err != nil || info.Mode().Perm() != 0o660 {
		t.Fatalf("the socket has mode %v, %v", info.Mode(), err)
	}
	go serve(in, "tcp", behind.Addr().String(), nil, defaultMost)
	a, err := net.Dial("unix", path)
	if err != nil {
		t.Fatal(err)
	}
	b, err := behind.Accept()
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range []net.Conn{a, b} {
		c.SetDeadline(time.Now().Add(20 * time.Second))
		t.Cleanup(func() { c.Close() })
	}
	return a.(halfCloser), b.(halfCloser)
}

// The request ends, and the answer still comes: 20 MB, unchanged.
func TestHalfClosed(t *testing.T) {
	client, server := pair(t)
	client.Write([]byte("question"))
	client.CloseWrite()
	if got, err := io.ReadAll(server); string(got) != "question" || err != nil {
		t.Fatalf("%q, %v", got, err)
	}
	sent := make([]byte, 20<<20)
	rand.Read(sent)
	go func() { server.Write(sent); server.CloseWrite() }()
	if got, err := io.ReadAll(client); !bytes.Equal(got, sent) || err != nil {
		t.Fatalf("%d bytes, %v", len(got), err)
	}
}

// Bytes go on in both directions while neither side is done, as in a WebSocket.
func TestBothWays(t *testing.T) {
	client, server := pair(t)
	for range 1000 {
		for _, way := range [][2]net.Conn{{client, server}, {server, client}} {
			way[0].Write([]byte("frame"))
			got := make([]byte, 5)
			if _, err := io.ReadFull(way[1], got); err != nil || string(got) != "frame" {
				t.Fatalf("%q, %v", got, err)
			}
		}
	}
}

// No more than `most` connections are open at once: the ones above it are closed at the door, before they reach the server,
// and the ones below it get through. The control is that with a higher `most` the same connections all reach the server.
func TestMost(t *testing.T) {
	for _, most := range []int{10, 40} {
		behind, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		defer behind.Close()
		path := filepath.Join(t.TempDir(), "s")
		in := listen("unix", path)
		go serve(in, "tcp", behind.Addr().String(), nil, most)
		// Open 40 and hold them, each with a byte so the relay has dialled the server.
		var held []net.Conn
		for range 40 {
			c, err := net.Dial("unix", path)
			if err != nil {
				t.Fatal(err)
			}
			c.Write([]byte("x"))
			held = append(held, c)
			t.Cleanup(func() { c.Close() })
		}
		// Count how many reached the server within a moment.
		reached := 0
		done := time.Now().Add(3 * time.Second)
		for reached < 40 && time.Now().Before(done) {
			behind.(*net.TCPListener).SetDeadline(time.Now().Add(200 * time.Millisecond))
			s, err := behind.Accept()
			if err != nil {
				break
			}
			reached++
			defer s.Close()
		}
		if reached != most {
			t.Fatalf("most %d: %d connections reached the server, want %d", most, reached, most)
		}
	}
}

// A client that goes away is noticed at the server's side.
func TestClientGone(t *testing.T) {
	client, server := pair(t)
	client.Close()
	if _, err := server.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
		t.Fatal(err)
	}
	// Writing to somebody who is gone breaks the connection within a few writes.
	for range 100 {
		if _, err := server.Write(make([]byte, 1<<16)); err != nil {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("the server can write for ever")
}
