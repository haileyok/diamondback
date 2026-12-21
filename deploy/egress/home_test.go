package main

import (
	"context"
	"encoding/binary"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"strings"
	"sync"
	"testing"
	"time"
)

// answer is what a name server sends back, with these texts.
func answer(texts ...string) []byte {
	a := append([]byte{}, question...)
	a[2], a[3], a[7] = 0x81, 0x80, byte(len(texts))
	for _, text := range texts {
		a = append(a, 0xc0, 12, 0, 16, 0, 3, 0, 0, 0, 0, 0, byte(len(text)+1), byte(len(text)))
		a = append(a, text...)
	}
	return a
}

func changed(a []byte, at int, to byte) []byte {
	a = append([]byte{}, a...)
	a[at] = to
	return a
}

func TestRead(t *testing.T) {
	good := answer("1.2.3.4")
	for _, a := range [][]byte{good, answer("1.2.3.4", "1.2.3.4"), answer("::ffff:1.2.3.4")} {
		if got, err := read(a); err != nil || got != netip.MustParseAddr("1.2.3.4") {
			t.Errorf("%q: %v %v", a, got, err)
		}
	}
	for what, a := range map[string][]byte{
		"none": answer(), "a private one": answer("10.0.0.1"), "a tailnet's": answer("100.64.1.1"), "two that differ": answer("1.2.3.4", "1.2.3.5"), "no address": answer("hello"), "nothing": nil,
		"another id": changed(good, 0, 1), "a question": changed(good, 2, 1), "one that was cut": changed(good, 2, 0x83), "a refusal": changed(good, 3, 0x85), "to another question": changed(good, 13, 'x'),
		"another type": changed(good, len(question)+3, 1), "too long a text": changed(good, len(question)+11, 200), "a text in two": changed(good, len(question)+12, 3),
		"a name without an end": append(changed(answer(), 7, 1), 63, 'a'),
	} {
		if got, err := read(a); err == nil {
			t.Errorf("%s: %v", what, got)
		}
	}
	for n := range good {
		if got, err := read(good[:n]); err == nil {
			t.Errorf("%d bytes: %v", n, got)
		}
	}
}

func FuzzRead(f *testing.F) {
	f.Add(answer("1.2.3.4", "1.2.3.4"))
	f.Fuzz(func(t *testing.T, a []byte) { read(a) })
}

// It is unknown until somebody says it, and then the last one counts, also while nobody answers.
func TestWatch(t *testing.T) {
	l, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	says := make(chan []byte, 1)
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			asked := make([]byte, 2+len(question))
			io.ReadFull(c, asked)
			if string(asked[2:]) != string(question) {
				t.Errorf("asked %q", asked)
			}
			a := <-says
			c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(a))), a...))
			c.Close()
		}
	}()
	h := &home{server: l.Addr().String()}
	var words written
	log.SetOutput(&words)
	defer log.SetOutput(os.Stderr)
	ctx, stop := context.WithCancel(context.Background())
	first, second := make(chan struct{}), make(chan struct{})
	go func() { h.watch(ctx); close(first) }()
	time.Sleep(50 * time.Millisecond)
	if a := h.address(); a.IsValid() {
		t.Errorf("%v before anybody has said it", a)
	}
	says <- answer("1.2.3.4")
	for range 100 {
		if h.address().IsValid() {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	stop()
	<-first
	if a := h.address(); a != netip.MustParseAddr("1.2.3.4") {
		t.Errorf("%v", a)
	}
	ctx, stop = context.WithCancel(context.Background())
	go func() { h.watch(ctx); close(second) }()
	says <- answer("hello")
	time.Sleep(50 * time.Millisecond)
	if a := h.address(); a != netip.MustParseAddr("1.2.3.4") {
		t.Errorf("%v after an answer that was none", a)
	}
	stop()
	<-second
	// And one that was never told.
	never := &home{server: "127.0.0.1:1"}
	ctx, stop = context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer stop()
	never.watch(ctx)
	got := words.lines()
	// `deploy/quick state` looks for these words, in the last line about it.
	want := []string{"this home's own address is known", "the name server: ", "this home's own address is as it was", "the name server: ", "this home's own address isn't known"}
	if len(got) != len(want) {
		t.Fatalf("%q", got)
	}
	for i := range want {
		if !strings.Contains(got[i], want[i]) || strings.Contains(got[i], "1.2.3.4") {
			t.Errorf("%q, and not %q", got[i], want[i])
		}
	}
}

// written is what the log has said.
type written struct {
	mu   sync.Mutex
	text strings.Builder
}

func (w *written) Write(b []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.text.Write(b)
}

func (w *written) lines() []string {
	w.mu.Lock()
	defer w.mu.Unlock()
	return strings.Split(strings.TrimSpace(w.text.String()), "\n")
}
