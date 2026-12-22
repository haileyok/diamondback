package main

// The server as a program, and all others that it asks: the PLC directory and the account's old PDS. Nothing leaves this machine.

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"
)

// monotonic is the time by which the samples go.
func monotonic() int64 {
	var now syscall.Timespec
	syscall.RawSyscall(syscall.SYS_CLOCK_GETTIME, 1, uintptr(unsafe.Pointer(&now)), 0)
	return now.Nano()
}

const host, directory, old = "pds.test", "plc.test", "old.test"

// World is the proxy that the server sends everything to. It knows one DID, whose key it has, and that one's old PDS.
type World struct {
	DID  string
	key  *ecdsa.PrivateKey
	port int
	// What the old PDS answers. Nothing if there is none.
	Old http.HandlerFunc
}

func base58(b []byte) string {
	const letters = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
	n, zero, base, rest := new(big.Int).SetBytes(b), new(big.Int), big.NewInt(58), new(big.Int)
	var out []byte
	for n.Cmp(zero) > 0 {
		n.DivMod(n, base, rest)
		out = append([]byte{letters[rest.Int64()]}, out...)
	}
	return string(out)
}

func NewWorld(did string) (*World, error) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	world := &World{DID: did, key: key}
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	world.port = listener.Addr().(*net.TCPAddr).Port
	go http.Serve(listener, world)
	return world, nil
}

func (w *World) ServeHTTP(out http.ResponseWriter, r *http.Request) {
	switch {
	case r.URL.Host == directory && r.Method == "POST":
		// The others' sign-ups
		io.Copy(io.Discard, r.Body)
		out.Write([]byte("{}"))
	case r.URL.Host == directory && strings.TrimPrefix(r.URL.Path, "/") == w.DID:
		w.document(out)
	case r.URL.Host == old && w.Old != nil:
		w.Old(out, r)
	case r.URL.Host == directory:
		http.Error(out, `{"message":"DID not registered"}`, 404)
	default:
		out.Header().Set("Egress-Error", "no-such-name")
		http.Error(out, "nobody is there", 502)
	}
}

func (w *World) document(out http.ResponseWriter) {
	point, _ := w.key.PublicKey.Bytes()
	// 04 x y, and here it is 02 or 03 and x
	short := append([]byte{0x80, 0x24, 2 + point[64]&1}, point[1:33]...)
	out.Header().Set("Content-Type", "application/did+ld+json")
	json.NewEncoder(out).Encode(map[string]any{
		"@context": []string{"https://www.w3.org/ns/did/v1"}, "id": w.DID, "alsoKnownAs": []string{"at://mover." + old},
		"verificationMethod": []any{map[string]string{"id": w.DID + "#atproto", "type": "Multikey", "controller": w.DID, "publicKeyMultibase": "z" + base58(short)}},
		"service":            []any{map[string]string{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": "https://" + old}},
	})
}

// token says that the DID's owner wants this method done, as the old PDS signs it.
func (w *World) token(method string) string {
	part := func(it any) string {
		text, _ := json.Marshal(it)
		return base64.RawURLEncoding.EncodeToString(text)
	}
	now := time.Now().Unix()
	said := part(map[string]string{"typ": "JWT", "alg": "ES256"}) + "." + part(map[string]any{"iss": w.DID, "aud": "did:web:" + host, "lxm": method, "iat": now, "exp": now + 60, "jti": rand.Text()})
	hash := sha256.Sum256([]byte(said))
	r, s, _ := ecdsa.Sign(rand.Reader, w.key, hash[:])
	// Only the smaller one of both s is taken.
	if order := w.key.Params().N; s.Cmp(new(big.Int).Rsh(order, 1)) > 0 {
		s.Sub(order, s)
	}
	return said + "." + base64.RawURLEncoding.EncodeToString(append(r.FillBytes(make([]byte, 32)), s.FillBytes(make([]byte, 32))...))
}

// Server is the program on one folder.
type Server struct {
	folder  string
	port    int
	process *exec.Cmd
	ended   chan error
	more    []string
	// What somebody wants to have set beside that
	set []string
	// Another program that watches this one (tools/perf/sampler/stops.c), and where it writes what it sees
	watcher, samples string
}

func freePort() (int, error) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	defer listener.Close()
	return listener.Addr().(*net.TCPAddr).Port, nil
}

func hexed(count int) string {
	bytes := make([]byte, count)
	rand.Read(bytes)
	return hex.EncodeToString(bytes)
}

func (s *Server) Start(program string, world *World) error {
	if s.more == nil {
		s.more = []string{"DIAMONDBACK_SESSION_SECRET=" + hexed(32), "DIAMONDBACK_ADMIN_PASSWORD=" + hexed(16), "DIAMONDBACK_ROTATION_KEY=00" + hexed(31)}
	}
	var err error
	if s.port, err = freePort(); err != nil {
		return err
	}
	log, err := os.OpenFile(filepath.Join(s.folder, "server.log"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	defer log.Close()
	s.process = exec.Command(program)
	if s.watcher != "" {
		// It has the server's PID, and all threads have to be on one core.
		s.process = exec.Command("taskset", "-c", "0", s.watcher, s.samples, program)
	}
	s.process.Stdout, s.process.Stderr = log, log
	s.process.SysProcAttr = &syscall.SysProcAttr{Pdeathsig: syscall.SIGKILL}
	s.process.Env = append([]string{
		"DIAMONDBACK_HOSTNAME=" + host, "DIAMONDBACK_DATA=" + filepath.Join(s.folder, "data"), fmt.Sprintf("DIAMONDBACK_LISTEN=127.0.0.1:%d", s.port),
		fmt.Sprintf("DIAMONDBACK_EGRESS=127.0.0.1:%d", world.port), "DIAMONDBACK_PLC_URL=https://" + directory, "DIAMONDBACK_PLC_WRITES=true",
		"DIAMONDBACK_INVITE_REQUIRED=false", "DIAMONDBACK_LOOPS=4", "DIAMONDBACK_CLIENT_HEADER=X-Forwarded-For",
	}, append(s.more, s.set...)...)
	if err := s.process.Start(); err != nil {
		return err
	}
	s.ended = make(chan error, 1)
	go func(process *exec.Cmd, ended chan error) { ended <- process.Wait() }(s.process, s.ended)
	client := s.Client("10.1.0.1")
	for {
		select {
		case err := <-s.ended:
			return fmt.Errorf("the server ended at its start (%v): see %s", err, log.Name())
		case <-time.After(5 * time.Millisecond):
		}
		if answer, err := client.Get("_health", nil); err == nil && answer.Status == 200 {
			return nil
		}
	}
}

// Stop lets it end by itself, or kills it.
func (s *Server) Stop(which syscall.Signal) error {
	s.process.Process.Signal(which)
	select {
	case err := <-s.ended:
		return err
	case <-time.After(60 * time.Second):
		s.process.Process.Kill()
		return <-s.ended
	}
}

// ---- What a process takes

func (s *Server) proc(name string) string {
	text, _ := os.ReadFile(fmt.Sprintf("/proc/%d/%s", s.process.Process.Pid, name))
	return string(text)
}

// CPU is the processor time of all its threads, with the kernel's for it.
func (s *Server) CPU() time.Duration {
	stat := s.proc("stat")
	fields := strings.Fields(stat[strings.LastIndex(stat, ")")+1:])
	user, _ := strconv.Atoi(fields[11])
	system, _ := strconv.Atoi(fields[12])
	return time.Duration(user+system) * 10 * time.Millisecond
}

func line(text, name string) int64 {
	_, rest, _ := strings.Cut(text, name+":")
	number, _, _ := strings.Cut(strings.TrimSpace(rest), "\n")
	number, _, _ = strings.Cut(number, " ")
	value, _ := strconv.ParseInt(number, 10, 64)
	return value
}

// Memory is what it has now, and the most that it ever had since `Forget`, in bytes.
func (s *Server) Memory() (now, most int64) {
	status := s.proc("status")
	return line(status, "VmRSS") * 1024, line(status, "VmHWM") * 1024
}

func (s *Server) Forget() {
	os.WriteFile(fmt.Sprintf("/proc/%d/clear_refs", s.process.Process.Pid), []byte("5"), 0)
}

// Written is how many bytes it has given to the disk.
// Room looks ten times a second how much of the disk the server has, with the files that have no name any more. What it gives ends that, and says how much it was at most.
func (s *Server) Room() func() int64 {
	look := func() int64 {
		seen := map[uint64]int64{}
		note := func(path string) {
			if info, err := os.Stat(path); err == nil && info.Mode().IsRegular() {
				stat := info.Sys().(*syscall.Stat_t)
				seen[stat.Ino] = stat.Blocks * 512
			}
		}
		filepath.WalkDir(filepath.Join(s.folder, "data"), func(path string, _ os.DirEntry, err error) error {
			if err == nil {
				note(path)
			}
			return nil
		})
		open := fmt.Sprintf("/proc/%d/fd", s.process.Process.Pid)
		names, _ := os.ReadDir(open)
		for _, name := range names {
			if target, err := os.Readlink(filepath.Join(open, name.Name())); err == nil && strings.HasPrefix(target, s.folder) {
				note(filepath.Join(open, name.Name()))
			}
		}
		var sum int64
		for _, bytes := range seen {
			sum += bytes
		}
		return sum
	}
	end, most := make(chan bool), make(chan int64)
	go func() {
		all := look()
		for {
			select {
			case <-end:
				most <- max(all, look())
				return
			case <-time.After(100 * time.Millisecond):
				all = max(all, look())
			}
		}
	}()
	return func() int64 { end <- true; return <-most }
}

func (s *Server) Written() int64 { return line(s.proc("io"), "write_bytes") }

// ---- A client

type Client struct {
	base, address, Token string
	http                 *http.Client
}

type Answer struct {
	Status int
	Body   []byte
	Header http.Header
}

func (a Answer) Is(status int) error {
	if a.Status != status {
		return fmt.Errorf("%d and not %d: %.500s", a.Status, status, a.Body)
	}
	return nil
}

func (a Answer) Text(name string) string {
	var all map[string]any
	json.Unmarshal(a.Body, &all)
	text, _ := all[name].(string)
	return text
}

// Into reads an answer that has to be a good one.
func (a Answer) Into(what any) error {
	if err := a.Is(200); err != nil {
		return err
	}
	return json.Unmarshal(a.Body, what)
}

func (s *Server) Client(address string) *Client {
	return &Client{fmt.Sprintf("http://127.0.0.1:%d/xrpc/", s.port), address, "", &http.Client{Transport: &http.Transport{DisableCompression: true, WriteBufferSize: 1 << 18, ReadBufferSize: 1 << 18}}}
}

func (c *Client) Ask(method, name string, body io.Reader, length int64, kind string) (*http.Response, error) {
	request, err := http.NewRequest(method, c.base+name, body)
	if err != nil {
		return nil, err
	}
	if length >= 0 {
		request.ContentLength = length
	}
	request.Header.Set("X-Forwarded-For", c.address)
	if c.Token != "" {
		request.Header.Set("Authorization", "Bearer "+c.Token)
	}
	if kind != "" {
		request.Header.Set("Content-Type", kind)
	}
	return c.http.Do(request)
}

func read(response *http.Response, err error) (Answer, error) {
	if err != nil {
		return Answer{}, err
	}
	defer response.Body.Close()
	bytes, err := io.ReadAll(response.Body)
	return Answer{response.StatusCode, bytes, response.Header}, err
}

func (c *Client) Get(name string, params url.Values) (Answer, error) {
	return read(c.Ask("GET", name+"?"+params.Encode(), nil, 0, ""))
}

func (c *Client) Post(name string, body any) (Answer, error) {
	if body == nil {
		return read(c.Ask("POST", name, nil, 0, ""))
	}
	text, _ := json.Marshal(body)
	return read(c.Ask("POST", name, bytes.NewReader(text), int64(len(text)), "application/json"))
}

// ---- Whoever else is there

// Others are two clients of another account, who read and write as long as this goes on.
type Others struct {
	stop chan struct{}
	all  sync.WaitGroup
	lock sync.Mutex
	took map[string][]time.Duration
	bad  int
	// What the last wrong answer was
	last string
}

func (s *Server) Busy() (*Others, error) {
	// An address may ask 3,000 times in five minutes. So they come from a new one after every 1,000.
	address := func() string { return fmt.Sprintf("2001:db8:%s:%s::1", hexed(2), hexed(2)) }
	bob := s.Client(address())
	name := "bob" + hexed(4)
	made, err := bob.Post("com.atproto.server.createAccount", map[string]string{"handle": name + "." + host, "email": name + "@mail.test", "password": "a password of bob"})
	if err != nil {
		return nil, err
	}
	if err := made.Is(200); err != nil {
		return nil, fmt.Errorf("somebody else can't sign up: %w", err)
	}
	did, token := made.Text("did"), made.Text("accessJwt")
	others := &Others{stop: make(chan struct{}), took: map[string][]time.Duration{}}
	do := func(what string, pause time.Duration, one func(*Client) (Answer, error)) {
		client := s.Client(address())
		client.Token = token
		others.all.Go(func() {
			for count := 1; ; count++ {
				if count%1000 == 0 {
					client.address = address()
				}
				select {
				case <-others.stop:
					return
				case <-time.After(pause):
				}
				began := time.Now()
				answer, err := one(client)
				took := time.Since(began)
				others.lock.Lock()
				others.took[what] = append(others.took[what], took)
				if err != nil || answer.Status != 200 {
					others.bad++
					others.last = fmt.Sprintf("%s: %v %d %s", what, err, answer.Status, answer.Body)
				}
				others.lock.Unlock()
			}
		})
	}
	record := map[string]any{"repo": did, "collection": "app.bsky.graph.follow", "record": map[string]string{"$type": "app.bsky.graph.follow", "subject": did, "createdAt": "2026-01-01T00:00:00Z"}}
	first, err := (&Client{bob.base, bob.address, token, bob.http}).Post("com.atproto.repo.putRecord", map[string]any{
		"repo": did, "collection": "app.bsky.actor.profile", "rkey": "self", "record": map[string]string{"$type": "app.bsky.actor.profile", "displayName": "Bob"},
	})
	if err != nil {
		return nil, err
	}
	if err := first.Is(200); err != nil {
		return nil, err
	}
	params := url.Values{"repo": {did}, "collection": {"app.bsky.actor.profile"}, "rkey": {"self"}}
	do("read", 2*time.Millisecond, func(c *Client) (Answer, error) { return c.Get("com.atproto.repo.getRecord", params) })
	// 5,000 points an hour are 1,666 of these.
	do("write", 250*time.Millisecond, func(c *Client) (Answer, error) { return c.Post("com.atproto.repo.createRecord", record) })
	return others, nil
}

// Stop gives how many answers there were, how many of them were errors, and the longest of each kind.
func (o *Others) Stop() (count, bad int, longest map[string]time.Duration) {
	close(o.stop)
	o.all.Wait()
	longest = map[string]time.Duration{}
	for what, all := range o.took {
		count += len(all)
		for _, one := range all {
			longest[what] = max(longest[what], one)
		}
	}
	return count, o.bad, longest
}
