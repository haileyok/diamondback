package main

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"log"
	"net"
	"net/netip"
	"sync/atomic"
	"time"

	"diamondback/conformance/egress/proxy"
)

// home finds out which public address this home has. The name server is asked, over TCP, as somebody elsewhere could make up an answer that comes over UDP. It is the one
// that is asked for all names here, so nobody hears anything new by it. A home's address changes now and then: what was heard last counts until something else is.
type home struct {
	server string
	last   atomic.Value
}

func (h *home) address() netip.Addr {
	a, _ := h.last.Load().(netip.Addr)
	return a
}

// watch says each change of what it knows, and an address that nobody can say once more each hour, as a log loses its oldest lines. `deploy/quick state` reads
// the last line with these words. The address itself is in none.
func (h *home) watch(ctx context.Context) {
	var said string
	var when time.Time
	for {
		wait, says := 5*time.Minute, "is known"
		if a, err := ask(ctx, h.server); err == nil {
			h.last.Store(a)
		} else {
			wait, says = 10*time.Second, "isn't known, and until it is GET https://*/ lets nothing out"
			if h.address().IsValid() {
				says = "is as it was, as far as anybody knows"
			}
			if says != said || time.Since(when) >= time.Hour {
				log.Printf("the name server: %v", err)
			}
		}
		if says != said || says != "is known" && time.Since(when) >= time.Hour {
			log.Printf("this home's own address %s", says)
			said, when = says, time.Now()
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
	}
}

// question is `dig CH TXT whoami.cloudflare`: id, one question, no recursion needed.
var question = append([]byte{0xdb, 0x01, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0}, "\x06whoami\x0acloudflare\x00\x00\x10\x00\x03"...)

var errAnswer = errors.New("the name server's answer isn't an address")

func ask(ctx context.Context, server string) (none netip.Addr, err error) {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	c, err := new(net.Dialer).DialContext(ctx, "tcp4", server)
	if err != nil {
		return none, err
	}
	defer c.Close()
	end, _ := ctx.Deadline()
	c.SetDeadline(end)
	if _, err := c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(question))), question...)); err != nil {
		return none, err
	}
	var size [2]byte
	if _, err := io.ReadFull(c, size[:]); err != nil {
		return none, err
	}
	answer := make([]byte, binary.BigEndian.Uint16(size[:]))
	if _, err := io.ReadFull(c, answer); err != nil {
		return none, err
	}
	return read(answer)
}

// read takes an answer that repeats the question and has one text, or more that all say the same address.
func read(answer []byte) (found netip.Addr, err error) {
	if len(answer) < len(question) || answer[0] != question[0] || answer[1] != question[1] || answer[2]&0x82 != 0x80 || answer[3]&15 != 0 || string(answer[12:len(question)]) != string(question[12:]) {
		return found, errAnswer
	}
	rest := answer[len(question):]
	for range binary.BigEndian.Uint16(answer[6:]) {
		// Its name: labels, or two bytes that lead back to the question.
		for len(rest) > 0 && rest[0] != 0 && rest[0] < 0xc0 {
			if len(rest) <= int(rest[0]) {
				return netip.Addr{}, errAnswer
			}
			rest = rest[1+int(rest[0]):]
		}
		skip := 1
		if len(rest) > 0 && rest[0] >= 0xc0 {
			skip = 2
		}
		if len(rest) < skip+11 {
			return netip.Addr{}, errAnswer
		}
		head := rest[skip:]
		length := int(binary.BigEndian.Uint16(head[8:]))
		if len(head) < 10+length || binary.BigEndian.Uint16(head) != 16 || int(head[10])+1 != length {
			return netip.Addr{}, errAnswer
		}
		a, err := netip.ParseAddr(string(head[11 : 10+length]))
		if err != nil || !proxy.IsPublic(a) || found.IsValid() && a.Unmap() != found {
			return netip.Addr{}, errAnswer
		}
		found, rest = a.Unmap(), head[10+length:]
	}
	if !found.IsValid() {
		return found, errAnswer
	}
	return found, nil
}
