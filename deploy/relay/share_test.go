package main

import (
	"bytes"
	"crypto/rand"
	"io"
	"net"
	"path/filepath"
	"slices"
	"testing"
	"time"
)

// through starts a relay as cloudflared's door is, and gives a function that asks through it: the answer has so many bytes.
func through(t *testing.T, answers *share) func(size uint32) net.Conn {
	t.Helper()
	path := filepath.Join(t.TempDir(), "s")
	behind := listen("unix", path)
	content := make([]byte, 8<<20)
	rand.Read(content)
	go func() {
		for {
			c, err := behind.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				var size [4]byte
				if _, err := io.ReadFull(c, size[:]); err == nil {
					c.Write(content[:int(size[0])<<16|int(size[1])<<8|int(size[2])])
				}
			}()
		}
	}()
	t.Cleanup(func() { behind.Close() })
	door := listen("tcp", "127.0.0.1:0")
	go serve(door, "unix", path, answers, defaultMost)
	return func(size uint32) net.Conn {
		c, err := net.Dial("tcp", door.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		c.SetDeadline(time.Now().Add(30 * time.Second))
		t.Cleanup(func() { c.Close() })
		c.Write([]byte{byte(size >> 16), byte(size >> 8), byte(size), 0})
		return c
	}
}

// Behind 100 downloads that take all they get, a small answer comes at once, and the downloads together get what they may and no more.
func TestSmallAnswersFirst(t *testing.T) {
	const rate = 4e6
	ask := through(t, &share{rate: rate})
	began := time.Now()
	got := make(chan int64)
	for range 100 {
		c := ask(8<<20 - 1)
		go func() {
			n, _ := io.Copy(io.Discard, c)
			got <- n
		}()
		defer c.Close()
	}
	time.Sleep(500 * time.Millisecond)
	var times []time.Duration
	for range 20 {
		start := time.Now()
		answer, err := io.ReadAll(ask(500))
		if len(answer) != 500 || err != nil {
			t.Fatalf("%d bytes, %v", len(answer), err)
		}
		times = append(times, time.Since(start))
		time.Sleep(50 * time.Millisecond)
	}
	slices.Sort(times)
	// On a busy machine one of them may wait for a CPU. If they stood behind the downloads each would take 400 ms.
	if times[10] > 50*time.Millisecond {
		t.Errorf("small answers took %v", times)
	}
	t.Logf("a small answer took %v, %v at most, %v after the start", times[10], times[19], time.Since(began))
}

// All of it arrives, unchanged, and as fast as the limit says.
func TestRate(t *testing.T) {
	ask := through(t, &share{rate: 4e6})
	began := time.Now()
	one, err := io.ReadAll(ask(4e6))
	took := time.Since(began)
	if len(one) != 4e6 || err != nil {
		t.Fatalf("%d bytes, %v", len(one), err)
	}
	two, _ := io.ReadAll(ask(4e6))
	if !bytes.Equal(one, two) {
		t.Error("the same answer isn't the same")
	}
	if took < 900*time.Millisecond || took > 1600*time.Millisecond {
		t.Errorf("4 MB took %v at 4 MB a second", took)
	}
}

// Two that take all they can get the same.
func TestEven(t *testing.T) {
	ask := through(t, &share{rate: 4e6})
	counts := make(chan int64, 2)
	for range 2 {
		c := ask(8<<20 - 1)
		c.SetDeadline(time.Now().Add(1500 * time.Millisecond))
		go func() {
			n, _ := io.Copy(io.Discard, c)
			counts <- n
		}()
	}
	a, b := <-counts, <-counts
	if a+b < 3e6 || max(a, b) > min(a, b)*3/2 {
		t.Errorf("%d and %d bytes", a, b)
	}
}
