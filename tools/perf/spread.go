package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/url"
	"os"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

// Do the server's threads stand in each other's way? Everything else here has it on one core.
//
// So many clients ask as fast as they can, each over a connection of its own and, if they write, each in an account of its own, and the server has all of -cores. What a request costs then,
// beside what it costs with one client, is what the threads take from each other. The clock says little on a machine that has other work, the processor time per request says more.

// A wire is one connection that sends finished requests, since net/http takes longer for one than the server does.
type wire struct {
	conn net.Conn
	from *bufio.Reader
}

func (s *Server) wire() (*wire, error) {
	at, err := url.Parse(s.URL)
	if err != nil {
		return nil, err
	}
	conn, err := net.Dial("tcp", at.Host)
	if err != nil {
		return nil, err
	}
	return &wire{conn, bufio.NewReaderSize(conn, 1<<16)}, nil
}

func (s *Server) text(method, path, token, body string) []byte {
	text := fmt.Sprintf("%s %s HTTP/1.1\r\nHost: %s\r\nX-Forwarded-For: 192.0.2.1\r\n", method, path, s.Host)
	if token != "" {
		text += "Authorization: Bearer " + token + "\r\n"
	}
	if body != "" {
		text += fmt.Sprintf("Content-Type: application/json\r\nContent-Length: %d\r\n", len(body))
	}
	return []byte(text + "\r\n" + body)
}

func (w *wire) ask(request []byte) error {
	if _, err := w.conn.Write(request); err != nil {
		return err
	}
	line, err := w.from.ReadString('\n')
	if err != nil {
		return err
	}
	length := -1
	for {
		field, err := w.from.ReadString('\n')
		if err != nil {
			return err
		}
		if field == "\r\n" {
			break
		}
		if name, value, _ := strings.Cut(field, ":"); strings.EqualFold(name, "content-length") {
			length, _ = strconv.Atoi(strings.TrimSpace(value))
		}
	}
	if length < 0 {
		return errors.New("an answer without its length")
	}
	if !strings.HasPrefix(line, "HTTP/1.1 200") {
		body := make([]byte, min(length, 300))
		io.ReadFull(w.from, body)
		return fmt.Errorf("%s: %s", strings.TrimSpace(line), body)
	}
	_, err = w.from.Discard(length)
	return err
}

// allow lets all threads of the server run on these cores.
func (s *Server) allow(cores []int) {
	var set [16]uint64
	for _, core := range cores {
		set[core/64] |= 1 << (core % 64)
	}
	for _, pid := range append([]int{s.pid}, s.beside...) {
		tasks, err := os.ReadDir(fmt.Sprintf("/proc/%d/task", pid))
		if err != nil {
			panic(err)
		}
		for _, task := range tasks {
			tid, _ := strconv.Atoi(task.Name())
			syscall.Syscall(syscall.SYS_SCHED_SETAFFINITY, uintptr(tid), unsafe.Sizeof(set), uintptr(unsafe.Pointer(&set)))
		}
	}
}

func numbers(text string) (all []int, err error) {
	for _, part := range strings.Split(text, ",") {
		from, to, isRange := strings.Cut(part, "-")
		if !isRange {
			to = from
		}
		a, err1 := strconv.Atoi(from)
		b, err2 := strconv.Atoi(to)
		if err := errors.Join(err1, err2); err != nil {
			return nil, err
		}
		for n := a; n <= b; n++ {
			all = append(all, n)
		}
	}
	return all, nil
}

func (w *World) spread(s *Server, counts, cores []int, only string, seconds, rounds int) error {
	s.allow(cores)
	most := slices.Max(counts)
	accounts := make([]*Account, most)
	for i := range accounts {
		a := &Account{Handle: fmt.Sprintf("perf-spread%d.%s", i, s.Host)}
		var out struct{ Did, AccessJwt, RefreshJwt string }
		if _, err := s.post("com.atproto.server.createAccount", "", object{"handle": a.Handle, "email": fmt.Sprintf("perf-spread%d@conf.zz", i), "password": password}, &out); err != nil {
			return err
		}
		a.DID, a.Access, a.Refresh = out.Did, out.AccessJwt, out.RefreshJwt
		accounts[i] = a
	}
	big, write := s.accounts["big"], func(client, i int) []byte {
		a := accounts[client]
		body, _ := json.Marshal(object{"repo": a.DID, "collection": posts, "record": post(client*100_000+i, 0)})
		return s.text("POST", "/xrpc/com.atproto.repo.createRecord", a.Access, string(body))
	}
	read := func(client, i int) []byte {
		return s.text("GET", recordPath(big, pick(client, i)%w.big), "", "")
	}
	kinds := []struct {
		name string
		make func(client, i int) []byte
	}{
		{"getRecord", read},
		{"getSession", func(client, i int) []byte {
			return s.text("GET", "/xrpc/com.atproto.server.getSession", accounts[client].Access, "")
		}},
		{"createRecord", write},
		{"nine reads and a write", func(client, i int) []byte {
			if (client+i)%10 == 0 {
				return write(client, i)
			}
			return read(client, i)
		}},
	}
	made := 0
	for round := range rounds {
		for _, kind := range kinds {
			if only != "" && !slices.Contains(strings.Split(only, ";"), kind.name) {
				continue
			}
			for _, count := range counts {
				var all clients
				wires := make([]*wire, count)
				for i := range wires {
					var err error
					if wires[i], err = s.wire(); err != nil {
						return err
					}
				}
				s.settle()
				s.allow(cores)
				cpu, start := s.cpu(), time.Now()
				all.start(count, 1, func(client, i int) error { return wires[client].ask(kind.make(client, made+i)) })
				time.Sleep(time.Duration(seconds) * time.Second)
				all.stop.Store(true)
				all.wait.Wait()
				cpu, wall := s.cpu()-cpu, time.Since(start)
				if all.err != nil {
					return fmt.Errorf("%s, %d clients: %w", kind.name, count, all.err)
				}
				for _, wire := range wires {
					wire.conn.Close()
				}
				asked := all.count.Load()
				made += int(asked)
				log.Printf("%s, round %d, %s, %d clients: %.0f a second, %.1f us of CPU each, half within %.0f us, 99 %% within %.0f us", s.Name, round+1, kind.name, count,
					float64(asked)/wall.Seconds(), float64(cpu.Microseconds())/float64(asked), all.part(50), all.part(99))
			}
		}
	}
	return nil
}
