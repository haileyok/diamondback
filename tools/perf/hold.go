package main

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// What a server keeps while nobody asks for anything: for connections that are open, and for many records.

// connections opens as many as each number of the list says, and prints how much memory the server has with them. They come from many clients, 16 of each. `isHose`:
// consumers of the firehose. Otherwise clients that have had one answer and might ask again.
func (s *Server) connections(list string) error {
	var limit syscall.Rlimit
	if err := syscall.Getrlimit(syscall.RLIMIT_NOFILE, &limit); err == nil {
		limit.Cur = limit.Max
		syscall.Setrlimit(syscall.RLIMIT_NOFILE, &limit)
	}
	for _, isHose := range []bool{false, true} {
		var open []net.Conn
		s.settle()
		first := s.resident() // a heap keeps what it has freed, so the first connections may take nothing
		fmt.Printf("%s, hose %v: %d connections, %.1f MB resident\n", s.Name, isHose, 0, float64(first)/1024)
		for _, text := range strings.Split(list, ",") {
			wanted, err := strconv.Atoi(text)
			if err != nil {
				return err
			}
			if isHose && wanted > 1000 { // ours has places for 1,024
				continue
			}
			for i := len(open); i < wanted; i++ {
				connection, err := net.Dial("tcp", strings.TrimPrefix(s.URL, "http://"))
				if err != nil {
					return fmt.Errorf("connection %d: %w", i, err)
				}
				open = append(open, connection)
				client := fmt.Sprintf("10.%d.%d.%d", i/16/65536, i/16/256%256, i/16%256)
				path, more, status := "/xrpc/com.atproto.server.describeServer", "", 200
				if isHose {
					path, status = "/xrpc/com.atproto.sync.subscribeRepos", 101
					more = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n"
				}
				fmt.Fprintf(connection, "GET %s HTTP/1.1\r\nHost: %s\r\nX-Forwarded-For: %s\r\n%s\r\n", path, s.Host, client, more)
				res, err := http.ReadResponse(bufio.NewReader(connection), nil)
				if err != nil {
					return fmt.Errorf("connection %d: %w", i, err)
				}
				if res.StatusCode != status {
					return fmt.Errorf("connection %d: %s", i, res.Status)
				}
				if !isHose {
					io.Copy(io.Discard, res.Body)
				}
			}
			s.settle()
			before := s.cpu()
			time.Sleep(5 * time.Second)
			idle := float64((s.cpu() - before).Microseconds()) / 5
			now := s.resident()
			fmt.Printf("%s, hose %v: %d connections, %.1f MB resident, %.2f KB for each, %.0f us of CPU per second\n", s.Name, isHose, wanted, float64(now)/1024, float64(now-first)/float64(wanted), idle)
		}
		for _, connection := range open {
			connection.Close()
		}
		time.Sleep(2 * time.Second)
	}
	return nil
}

// fill gives an account so many records, 200 with each commit, and prints what that took.
func (w *World) fill(s *Server, count int) error {
	a := &Account{Handle: "perf-full." + s.Host, isMixed: true}
	var out struct{ Did, AccessJwt, RefreshJwt string }
	body := object{"handle": a.Handle, "email": "perf-full@conf.zz", "password": password}
	if _, err := s.post("com.atproto.server.createAccount", "", body, &out); err != nil {
		return err
	}
	a.DID, a.Access, a.Refresh = out.Did, out.AccessJwt, out.RefreshJwt
	s.settle()
	cpu, start := s.cpu(), time.Now()
	for from := 0; from < count; from += 200 {
		if _, err := w.apply(s, a, true, from, min(200, count-from)); err != nil {
			// The store is full until the housekeeper has written some files.
			fmt.Fprintln(os.Stderr, "again in a second:", err)
			time.Sleep(time.Second)
			from -= 200
		}
		clear(w.cids)
		if from > 0 && from%600_000 == 0 { // an access token is good for two hours, but nobody knows how busy the machine is
			if _, err := refresh(s, a); err != nil {
				return err
			}
		}
	}
	s.settle()
	fmt.Printf("%s: %d records in %.1f s, %.1f s of CPU, %.0f MB resident, account %s\n", s.Name, count, time.Since(start).Seconds(), (s.cpu() - cpu).Seconds(), float64(s.resident())/1024, a.DID)
	return nil
}
