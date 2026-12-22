package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

// A Server is one PDS, and what the driver knows of it.
type Server struct {
	Name, URL, Host string
	pid             int
	beside          []int // processes that belong to it, such as a proxy
	core            int
	client          *http.Client

	accounts  map[string]*Account
	export    []byte
	consumers []*Consumer
	cursor    int64           // from before the commits that catchUp made
	passed    []byte          // the hash of their events
	blobs     int             // how many the account has that is asked for its list
	app       *App            // nil if the server lets none in
	lacks     map[string]bool // kinds that it doesn't know
}

type Account struct {
	Handle, DID, Access, Refresh string
	made                         int // records, for load.go
	isMixed                      bool
}

func newServer(words string, core int) (*Server, error) {
	parts := strings.Split(words, "=")
	if len(parts) != 4 {
		return nil, fmt.Errorf("%q isn't NAME=URL=HOSTNAME=PID[,PID...]", words)
	}
	s := &Server{Name: parts[0], URL: parts[1], Host: parts[2], core: core, accounts: map[string]*Account{}, lacks: map[string]bool{}}
	for i, text := range strings.Split(parts[3], ",") {
		pid, err := strconv.Atoi(text)
		if err != nil {
			return nil, err
		}
		if i == 0 {
			s.pid = pid
		} else {
			s.beside = append(s.beside, pid)
		}
	}
	// No answer is compressed: whether a server does that, and how hard it tries, is a question of its own.
	s.client = &http.Client{Transport: &http.Transport{MaxIdleConnsPerHost: 256, DisableCompression: true}, Timeout: 5 * time.Minute}
	s.pin()
	return s, nil
}

// ---- Time

func monotonic() int64 {
	var ts syscall.Timespec
	syscall.Syscall(syscall.SYS_CLOCK_GETTIME, 1, uintptr(unsafe.Pointer(&ts)), 0)
	return ts.Nano()
}

// clock is the CPU time of all threads of a process so far, also of those that have ended. See clock_getcpuclockid(3).
func clock(pid int) time.Duration {
	var ts syscall.Timespec
	id := uintptr(int32(^pid<<3 | 2))
	if _, _, errno := syscall.Syscall(syscall.SYS_CLOCK_GETTIME, id, uintptr(unsafe.Pointer(&ts)), 0); errno != 0 {
		panic(fmt.Sprintf("the clock of process %d: %v", pid, errno))
	}
	return time.Duration(ts.Nano())
}

// machineLoad is the mean of the last minute.
func machineLoad() (load float64) {
	text, _ := os.ReadFile("/proc/loadavg")
	fmt.Sscan(string(text), &load)
	return load
}

func (s *Server) cpu() time.Duration { return clock(s.pid) }

func (s *Server) side() (sum time.Duration) {
	for _, pid := range s.beside {
		sum += clock(pid)
	}
	return sum
}

// ticks is the same in user and system mode, in ms. The kernel counts it in steps of 10.
func (s *Server) ticks() (user, system int64) {
	text, err := os.ReadFile(fmt.Sprintf("/proc/%d/stat", s.pid))
	if err != nil {
		panic(err)
	}
	words := strings.Fields(string(text[bytes.LastIndexByte(text, ')')+1:]))
	user, _ = strconv.ParseInt(words[11], 10, 64)
	system, _ = strconv.ParseInt(words[12], 10, 64)
	return user * 10, system * 10
}

// settle waits until the server has nothing left to do.
func (s *Server) settle() {
	for range 100 {
		before := s.cpu()
		time.Sleep(30 * time.Millisecond)
		if s.cpu()-before < 150*time.Microsecond {
			return
		}
	}
}

func (s *Server) resident() int64 {
	text, _ := os.ReadFile(fmt.Sprintf("/proc/%d/status", s.pid))
	for line := range strings.Lines(string(text)) {
		if rest, found := strings.CutPrefix(line, "VmRSS:"); found {
			kb, _ := strconv.ParseInt(strings.Fields(rest)[0], 10, 64)
			return kb
		}
	}
	return 0
}

// pin puts all threads of the server on its core.
func (s *Server) pin() {
	var set [16]uint64
	set[s.core/64] = 1 << (s.core % 64)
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

// ---- Requests

func (s *Server) send(method, path, token, kind string, body []byte) (int, []byte, error) {
	req, err := http.NewRequest(method, s.URL+path, bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	req.Host = s.Host
	req.Header.Set("X-Forwarded-For", "192.0.2.1") // The driver stands where the proxy does, and a proxy names the client.
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	if kind != "" {
		req.Header.Set("Content-Type", kind)
	}
	res, err := s.client.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer res.Body.Close()
	answer, err := io.ReadAll(res.Body)
	return res.StatusCode, answer, err
}

// raw asks for something that has to succeed.
func (s *Server) raw(method, path, token, kind string, body []byte) ([]byte, error) {
	status, answer, err := s.send(method, path, token, kind, body)
	if err != nil {
		return nil, err
	}
	if status != 200 {
		return nil, fmt.Errorf("%s %s: %d %.300s", method, path, status, answer)
	}
	return answer, nil
}

func (s *Server) get(path string, into any) (int64, error) {
	answer, err := s.raw("GET", path, "", "", nil)
	if err != nil {
		return 0, err
	}
	return int64(len(answer)), json.Unmarshal(answer, into)
}

func (s *Server) post(method, token string, body, into any) (int64, error) {
	var text []byte
	kind := ""
	if body != nil {
		var err error
		if text, err = json.Marshal(body); err != nil {
			return 0, err
		}
		kind = "application/json"
	}
	answer, err := s.raw("POST", "/xrpc/"+method, token, kind, text)
	if err != nil || into == nil {
		return int64(len(answer)), err
	}
	return int64(len(answer)), json.Unmarshal(answer, into)
}
