package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"errors"
	"fmt"
	"hash"
	"io"
	"net"
	"net/http"
	"strings"
	"time"
)

// hose is a kind whose commits also go to consumers of the firehose. It ends when each has got them all.
func (w *World) hose(name string, consumers, commits int, create func(*Server, int) (int64, error), clear func(*Server, int) error) Kind {
	return Kind{name: name, requests: commits,
		before: func(s *Server, round int) error {
			for range consumers {
				c, err := listen(s, commits, -1)
				if err != nil {
					return err
				}
				s.consumers = append(s.consumers, c)
			}
			return nil
		},
		run: func(s *Server, round int) (int64, error) {
			sum, err := create(s, round)
			if err != nil {
				return 0, err
			}
			deadline := time.After(time.Minute)
			for i, c := range s.consumers {
				select {
				case err := <-c.done:
					if err != nil {
						return 0, fmt.Errorf("consumer %d: %w", i, err)
					}
				case <-deadline:
					return 0, fmt.Errorf("consumer %d has only %d of %d commits", i, c.count, commits)
				}
				if !bytes.Equal(c.sum.Sum(nil), s.consumers[0].sum.Sum(nil)) {
					return 0, fmt.Errorf("consumer %d got other events than the first", i)
				}
				sum += c.size
			}
			return sum, nil
		},
		after: func(s *Server, round int) error {
			for _, c := range s.consumers {
				c.connection.Close()
			}
			s.consumers = nil
			return clear(s, round)
		},
	}
}

// catchUp is a kind where the commits are there already, and one consumer comes with a cursor from before them, like a relay that was away.
// It is per commit.
func (w *World) catchUp(name string, commits int, create func(*Server, int) (int64, error), clear func(*Server, int) error) Kind {
	return Kind{name: name, requests: commits,
		before: func(s *Server, round int) error {
			c, err := listen(s, commits, -1)
			if err != nil {
				return err
			}
			defer c.connection.Close()
			if _, err := create(s, round); err != nil {
				return err
			}
			if err := <-c.done; err != nil {
				return err
			}
			s.cursor, s.passed = c.first-1, c.sum.Sum(nil)
			return nil
		},
		run: func(s *Server, round int) (int64, error) {
			c, err := listen(s, commits, s.cursor)
			if err != nil {
				return 0, err
			}
			defer c.connection.Close()
			if err := <-c.done; err != nil {
				return 0, err
			}
			if !bytes.Equal(c.sum.Sum(nil), s.passed) {
				return 0, errors.New("a consumer with a cursor got other events than one that was there")
			}
			return c.size, nil
		},
		after: clear,
	}
}

// A Consumer reads events until it has as many commits as it was told.
type Consumer struct {
	connection net.Conn
	count      int
	first      int64 // the first commit's seq
	size       int64
	sum        hash.Hash
	done       chan error
}

// listen connects, with a cursor unless that is below 0. Each consumer is another client, since diamondback lets one have only 16.
func listen(s *Server, commits int, cursor int64) (*Consumer, error) {
	connection, err := net.Dial("tcp", strings.TrimPrefix(s.URL, "http://"))
	if err != nil {
		return nil, err
	}
	query := ""
	if cursor >= 0 {
		query = fmt.Sprintf("?cursor=%d", cursor)
	}
	fmt.Fprintf(connection, "GET /xrpc/com.atproto.sync.subscribeRepos%s HTTP/1.1\r\nHost: %s\r\nX-Forwarded-For: 198.51.%d.%d\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"+
		"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n", query, s.Host, 100+len(s.consumers)/250, 1+len(s.consumers)%250)
	in := bufio.NewReader(connection)
	res, err := http.ReadResponse(in, nil)
	if err != nil {
		return nil, err
	}
	if res.StatusCode != 101 || res.Header.Get("Sec-WebSocket-Accept") != "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=" {
		return nil, fmt.Errorf("subscribeRepos answered %s", res.Status)
	}
	c := &Consumer{connection: connection, sum: sha256.New(), done: make(chan error, 1)}
	go func() { c.done <- c.read(in, commits) }()
	return c, nil
}

func (c *Consumer) read(in *bufio.Reader, commits int) error {
	for c.count < commits {
		var head [2]byte
		if _, err := io.ReadFull(in, head[:]); err != nil {
			return err
		}
		size := uint64(head[1] & 0x7f)
		switch size {
		case 126:
			var more [2]byte
			if _, err := io.ReadFull(in, more[:]); err != nil {
				return err
			}
			size = uint64(binary.BigEndian.Uint16(more[:]))
		case 127:
			var more [8]byte
			if _, err := io.ReadFull(in, more[:]); err != nil {
				return err
			}
			size = binary.BigEndian.Uint64(more[:])
		}
		payload := make([]byte, size)
		if _, err := io.ReadFull(in, payload); err != nil {
			return err
		}
		switch head[0] {
		case 0x89: // A ping, whose answer has to be masked: here by zeros.
			if _, err := c.connection.Write(append([]byte{0x8a, 0x80 | byte(size), 0, 0, 0, 0}, payload...)); err != nil {
				return err
			}
		case 0x82:
			if !bytes.Contains(payload[:min(len(payload), 24)], []byte("#commit")) {
				return fmt.Errorf("an event that is no commit: %q", payload[:min(len(payload), 60)])
			}
			if c.count == 0 {
				var err error
				if c.first, err = seq(payload); err != nil {
					return err
				}
			}
			c.count++
			c.size += int64(size)
			c.sum.Write(payload)
		default:
			return fmt.Errorf("a frame that starts with %#x", head[0])
		}
	}
	return nil
}

// seq finds an event's number in its CBOR, where only `ops` and `rev` come before it.
func seq(payload []byte) (int64, error) {
	_, rest, found := bytes.Cut(payload, []byte("cseq"))
	if !found || len(rest) < 9 {
		return 0, fmt.Errorf("an event without a seq: %q", payload[:min(len(payload), 60)])
	}
	size, more := rest[0]&0x1f, rest[1:]
	switch {
	case rest[0]>>5 != 0:
	case size < 24:
		return int64(size), nil
	case size == 24:
		return int64(more[0]), nil
	case size == 25:
		return int64(binary.BigEndian.Uint16(more)), nil
	case size == 26:
		return int64(binary.BigEndian.Uint32(more)), nil
	case size == 27:
		return int64(binary.BigEndian.Uint64(more)), nil
	}
	return 0, fmt.Errorf("a seq that starts with %#x", rest[0])
}
