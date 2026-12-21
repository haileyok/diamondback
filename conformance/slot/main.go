// Command slot puts diamondback into slot B of cocoon's conformance harness,
// which starts whatever file COCOON_BIN names and configures it as if it were
// cocoon. One file is copied into the container, so this program carries the
// server in its own tail:
//
//	slot -pack path/to/diamondback -o build/slot
//	COCOON_BIN=build/slot ./pair.sh start
//
// Started by the harness it answers to cocoon's three commands. "run" does what
// a deployment has around diamondback, and nothing else:
//
//   - translates COCOON_* into DIAMONDBACK_*. DIAMONDBACK_* variables that are
//     already set win, so COCOON_ENV="DIAMONDBACK_X=y" reaches the server;
//   - tells it that X-Forwarded-For names the client. The harness is the proxy
//     in front, and sends that header itself;
//   - runs the egress proxy on loopback, trusting the harness's CA (SSL_CERT_FILE);
//   - forwards the published port to the server, which listens on loopback only
//     (docs/ARCHITECTURE.md, decision 3);
//   - passes SIGTERM on, and ends when the server does, with its status.
package main

import (
	"context"
	"crypto/rand"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	mrand "math/rand/v2"
	"net"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"diamondback/conformance/egress/proxy"
)

func main() {
	log.SetFlags(log.LstdFlags | log.Lmicroseconds)
	log.SetPrefix("slot: ")
	var err error
	switch cmd := argument(1); cmd {
	case "create-rotation-key", "create-private-jwk":
		err = createKey(cmd, os.Args[2:])
	case "run":
		var code int
		if code, err = run(os.Environ()); err == nil {
			os.Exit(code)
		}
	default:
		f := flag.NewFlagSet("slot", flag.ExitOnError)
		server := f.String("pack", "", "diamondback binary to put into the output")
		out := f.String("o", "", "file to write")
		f.Parse(os.Args[1:])
		if *server == "" || *out == "" {
			err = errors.New("usage: slot -pack SERVER -o FILE, or one of cocoon's commands: run, create-rotation-key, create-private-jwk")
			break
		}
		err = pack(*server, *out)
	}
	if err != nil {
		log.Fatal(err)
	}
}

func argument(i int) string {
	if i < len(os.Args) {
		return os.Args[i]
	}
	return ""
}

// The packed file is this program, the server, the server's length, and a mark.
const mark = "DIAMONDBACK-SLOT"

func pack(server, out string) error {
	self, err := os.Executable()
	if err != nil {
		return err
	}
	program, err := os.ReadFile(self)
	if err != nil {
		return err
	}
	if _, err := unpack(program); err == nil {
		return errors.New("this file is packed already; use the plain slot program")
	}
	payload, err := os.ReadFile(server)
	if err != nil {
		return err
	}
	packed := append(program, payload...)
	packed = binary.LittleEndian.AppendUint64(packed, uint64(len(payload)))
	packed = append(packed, mark...)
	return writeNew(out, packed, 0o755)
}

func unpack(file []byte) ([]byte, error) {
	tail := len(file) - len(mark) - 8
	if tail < 0 || string(file[tail+8:]) != mark {
		return nil, errors.New("no server is packed into this file (slot -pack)")
	}
	n := binary.LittleEndian.Uint64(file[tail:])
	if n > uint64(tail) {
		return nil, errors.New("the packed server is damaged")
	}
	return file[tail-int(n) : tail], nil
}

// writeNew replaces a file that may be running.
func writeNew(path string, data []byte, mode os.FileMode) error {
	if err := os.WriteFile(path+".new", data, mode); err != nil {
		return err
	}
	return os.Rename(path+".new", path)
}

// createKey writes a P-256 or K-256 secret as 64 hex digits. Any number below
// 2^255 is below both curves' orders.
func createKey(cmd string, args []string) error {
	f := flag.NewFlagSet(cmd, flag.ContinueOnError)
	out := f.String("out", "", "file to write")
	if err := f.Parse(args); err != nil {
		return err
	}
	if *out == "" {
		return errors.New("--out is missing")
	}
	key := make([]byte, 32)
	rand.Read(key)
	key[0] &= 0x7f
	return writeNew(*out, []byte(hex.EncodeToString(key)+"\n"), 0o600)
}

// What cocoon calls it, and what diamondback does. A variable that isn't here
// is reported, so that a setting can't be lost without anyone noticing.
var names = map[string]string{
	"COCOON_HOSTNAME":          "DIAMONDBACK_HOSTNAME",
	"COCOON_DID":               "DIAMONDBACK_DID",
	"COCOON_ADMIN_PASSWORD":    "DIAMONDBACK_ADMIN_PASSWORD",
	"COCOON_SESSION_SECRET":    "DIAMONDBACK_SESSION_SECRET",
	"COCOON_ROTATION_KEY_PATH": "DIAMONDBACK_ROTATION_KEY_FILE",
	"COCOON_BLOB_UPLOAD_LIMIT": "DIAMONDBACK_BLOB_LIMIT",
	"COCOON_PLC_URL":           "DIAMONDBACK_PLC_URL",
	"COCOON_CONTACT_EMAIL":     "DIAMONDBACK_CONTACT_EMAIL",
	"COCOON_REQUIRE_INVITE":    "DIAMONDBACK_INVITE_REQUIRED",
	"COCOON_FALLBACK_PROXY":    "DIAMONDBACK_APPVIEW",
	"COCOON_MOD_PROXY":         "DIAMONDBACK_MODERATION",
	"COCOON_LOG_LEVEL":         "DIAMONDBACK_LOG_LEVEL",
	"COCOON_SMTP_EMAIL":        "DIAMONDBACK_MAIL_FROM",
	// These need more than a new name.
	"COCOON_ADDR":      "",
	"COCOON_DB_NAME":   "",
	"COCOON_SMTP_HOST": "", // the egress proxy's
	"COCOON_SMTP_PORT": "",
	// These have no counterpart: there is one kind of store, OAuth needs no key
	// but the session secret, and the harness's mail server takes anyone.
	"COCOON_DB_TYPE":   "",
	"COCOON_JWK_PATH":  "",
	"COCOON_SMTP_USER": "",
	"COCOON_SMTP_PASS": "",
	"COCOON_SMTP_NAME": "",
}

// translate gives the server's environment: DIAMONDBACK_* and nothing else.
func translate(environ []string, listen, egress string) (env, unknown []string, err error) {
	get := map[string]string{}
	for _, kv := range environ {
		k, v, _ := strings.Cut(kv, "=")
		get[k] = v
	}
	out := map[string]string{"DIAMONDBACK_LISTEN": listen, "DIAMONDBACK_EGRESS": egress, "DIAMONDBACK_CLIENT_HEADER": "X-Forwarded-For"}
	if get["COCOON_DB_NAME"] == "" {
		return nil, nil, errors.New("COCOON_DB_NAME is not set")
	}
	out["DIAMONDBACK_DATA"] = filepath.Join(filepath.Dir(get["COCOON_DB_NAME"]), "diamondback")
	for k, v := range get {
		if !strings.HasPrefix(k, "COCOON_") {
			continue
		}
		name, known := names[k]
		if !known {
			unknown = append(unknown, k)
		} else if name != "" {
			out[name] = v
		}
	}
	// The harness's own directory is a neighbour of its servers. To any other
	// nothing may be written, and only next to it may a client say which
	// services its requests go to.
	if _, zone, ok := strings.Cut(out["DIAMONDBACK_HOSTNAME"], "."); ok && zone != "" && out["DIAMONDBACK_PLC_URL"] == "https://plc."+zone {
		out["DIAMONDBACK_PLC_WRITES"] = "true"
		out["DIAMONDBACK_ANY_SERVICE"] = "true"
	}
	for k, v := range get {
		if strings.HasPrefix(k, "DIAMONDBACK_") {
			out[k] = v
		}
	}
	for k, v := range out {
		env = append(env, k+"="+v)
	}
	return env, unknown, nil
}

func run(environ []string) (int, error) {
	self, err := os.ReadFile("/proc/self/exe")
	if err != nil {
		return 0, err
	}
	payload, err := unpack(self)
	if err != nil {
		return 0, err
	}

	cfg := proxy.Config{Log: log.New(os.Stderr, "egress: ", log.LstdFlags|log.Lmicroseconds)}
	if host := os.Getenv("COCOON_SMTP_HOST"); host != "" {
		cfg.Mail, err = proxy.ParseMailServer("smtp://" + net.JoinHostPort(host, os.Getenv("COCOON_SMTP_PORT")))
		if err != nil {
			return 0, err
		}
	}
	egress, err := proxy.Listen("127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	go proxy.Server(proxy.New(cfg)).Serve(egress)

	inside, err := freePort()
	if err != nil {
		return 0, err
	}
	env, unknown, err := translate(environ, inside, egress.Addr().String())
	if err != nil {
		return 0, err
	}
	if len(unknown) > 0 {
		log.Printf("not passed on, since diamondback has no such setting: %s", strings.Join(unknown, " "))
	}
	outside, err := net.Listen("tcp", os.Getenv("COCOON_ADDR"))
	if err != nil {
		return 0, err
	}

	// In the working directory (/state/b), where it can be looked at with gdb
	// or perf afterwards.
	server, err := filepath.Abs("diamondback")
	if err != nil {
		return 0, err
	}
	if err := writeNew(server, payload, 0o755); err != nil {
		return 0, err
	}
	child := exec.Command(server)
	child.Env, child.Stdout, child.Stderr = env, os.Stdout, os.Stderr
	// If this process is killed outright, the server must not live on: it would
	// keep the store's lock and the next one couldn't start.
	child.SysProcAttr = &syscall.SysProcAttr{Pdeathsig: syscall.SIGKILL}
	signals := make(chan os.Signal, 4)
	signal.Notify(signals, syscall.SIGTERM, syscall.SIGINT)
	if err := child.Start(); err != nil {
		return 0, err
	}
	go func() {
		for s := range signals {
			child.Process.Signal(s)
		}
	}()
	go forward(outside, inside)
	log.Printf("pid %d on %s, published on %s, egress on %s", child.Process.Pid, inside, outside.Addr(), egress.Addr())
	err = child.Wait()
	log.Printf("the server ended: %s", child.ProcessState)
	var status *exec.ExitError
	if err != nil && !errors.As(err, &status) {
		return 0, err
	}
	if code := child.ProcessState.ExitCode(); code >= 0 {
		return code, nil
	}
	return 128 + int(child.ProcessState.Sys().(syscall.WaitStatus).Signal()), nil // as a shell says it
}

// freePort finds an address for the server, which listens only later. So it
// can't be one that the kernel chooses: those are from the range that every
// connection's own end gets a port from, and somebody could have it by then.
func freePort() (string, error) {
	const first, count = 12000, 16000
	var last error
	for i, start := 0, mrand.IntN(count); i < count; i++ {
		l, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", first+(start+i)%count))
		if err == nil {
			defer l.Close()
			return l.Addr().String(), nil
		}
		last = err
	}
	return "", last
}

// forward joins each connection on l to the server. Bytes pass unchanged, and a
// half-closed connection stays half-closed, so the harness sees the server's own
// behaviour. While the server isn't up, connections are closed, which is what
// the harness's health check expects of a server that is starting.
func forward(l net.Listener, to string) {
	for {
		out, err := l.Accept()
		if err != nil {
			log.Printf("accept: %v", err)
			if errors.Is(err, net.ErrClosed) {
				return
			}
			time.Sleep(10 * time.Millisecond)
			continue
		}
		go func() {
			defer out.Close()
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			in, err := new(net.Dialer).DialContext(ctx, "tcp", to)
			if err != nil {
				reset(out)
				return
			}
			defer in.Close()
			done := make(chan error, 2)
			go func() { done <- pipe(in, out) }()
			go func() { done <- pipe(out, in) }()
			if err := errors.Join(<-done, <-done); err != nil {
				reset(out)
				reset(in)
			}
		}()
	}
}

func pipe(to, from net.Conn) error {
	_, err := io.Copy(to, from)
	if err != nil {
		// Wake the other direction: this connection is broken.
		to.Close()
		from.Close()
		return fmt.Errorf("copy: %w", err)
	}
	return to.(*net.TCPConn).CloseWrite()
}

// reset makes the close that follows a RST, as when there is nobody there.
func reset(c net.Conn) { c.(*net.TCPConn).SetLinger(0) }
