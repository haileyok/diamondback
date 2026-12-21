package main

import (
	"bufio"
	"bytes"
	"encoding/hex"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestTranslate(t *testing.T) {
	env, unknown, err := translate([]string{"COCOON_ADDR=:3001", "COCOON_HOSTNAME=b.zz", "COCOON_DB_NAME=/state/b/data/cocoon.db",
		"COCOON_SMTP_HOST=127.0.0.1", "COCOON_SMTP_PORT=1025", "COCOON_NEW_THING=1", "SSL_CERT_FILE=/ca", "PATH=/bin",
		"COCOON_BLOB_UPLOAD_LIMIT=5", "DIAMONDBACK_BLOB_LIMIT=6"}, "127.0.0.1:1", "127.0.0.1:2")
	if err != nil {
		t.Fatal(err)
	}
	slices.Sort(env)
	want := []string{"DIAMONDBACK_BLOB_LIMIT=6", "DIAMONDBACK_CLIENT_HEADER=X-Forwarded-For", "DIAMONDBACK_DATA=/state/b/data/diamondback",
		"DIAMONDBACK_EGRESS=127.0.0.1:2", "DIAMONDBACK_HOSTNAME=b.zz", "DIAMONDBACK_LISTEN=127.0.0.1:1"}
	if !slices.Equal(env, want) {
		t.Errorf("got  %v\nwant %v", env, want)
	}
	if !slices.Equal(unknown, []string{"COCOON_NEW_THING"}) {
		t.Errorf("unknown: %v", unknown)
	}
}

func TestOnlyInTheHarness(t *testing.T) {
	for _, c := range []struct {
		host, plc string
		may       bool
	}{
		{"b.zz", "https://plc.zz", true},
		{"b.conf.zz", "https://plc.conf.zz", true},
		{"b.zz", "https://plc.directory", false},
		{"b.zz", "https://plc.zz.example.com", false},
		{"b.zz", "http://plc.zz", false},
		{"b.zz", "", false},
		{"directory", "https://plc.directory", false},
		{"b.", "https://plc.", false},
	} {
		env, _, err := translate([]string{"COCOON_DB_NAME=/x/y", "COCOON_HOSTNAME=" + c.host, "COCOON_PLC_URL=" + c.plc}, "", "")
		if err != nil {
			t.Fatal(err)
		}
		for _, name := range []string{"PLC_WRITES", "ANY_SERVICE"} {
			if slices.Contains(env, "DIAMONDBACK_"+name+"=true") != c.may {
				t.Errorf("%+v: %v", c, env)
			}
		}
	}
	env, _, err := translate([]string{"COCOON_DB_NAME=/x/y", "COCOON_HOSTNAME=b.zz", "COCOON_PLC_URL=https://plc.zz", "DIAMONDBACK_PLC_WRITES=false"}, "", "")
	if err != nil || slices.Contains(env, "DIAMONDBACK_PLC_WRITES=true") || !slices.Contains(env, "DIAMONDBACK_PLC_WRITES=false") {
		t.Error(env, err)
	}
}

func TestUnpack(t *testing.T) {
	for _, bad := range []string{"", "short", strings.Repeat("x", 100), strings.Repeat("\xff", 8) + mark} {
		if _, err := unpack([]byte(bad)); err == nil {
			t.Errorf("%q was accepted", bad)
		}
	}
}

// The whole thing, as the harness does it: pack, make keys, run, talk to it
// through the published port, stop.
func TestSlot(t *testing.T) {
	dir := t.TempDir()
	build := func(out, pkg string) {
		if msg, err := exec.Command("go", "build", "-o", filepath.Join(dir, out), pkg).CombinedOutput(); err != nil {
			t.Fatalf("%v\n%s", err, msg)
		}
	}
	build("slot", ".")
	build("standin", "./standin")
	packed := filepath.Join(dir, "packed")
	if msg, err := exec.Command(filepath.Join(dir, "slot"), "-pack", filepath.Join(dir, "standin"), "-o", packed).CombinedOutput(); err != nil {
		t.Fatalf("%v\n%s", err, msg)
	}
	key := filepath.Join(dir, "rotation.key")
	if msg, err := exec.Command(packed, "create-rotation-key", "--out", key).CombinedOutput(); err != nil {
		t.Fatalf("%v\n%s", err, msg)
	}
	text, _ := os.ReadFile(key)
	if b, err := hex.DecodeString(strings.TrimSpace(string(text))); err != nil || len(b) != 32 {
		t.Fatalf("key %q", text)
	}

	port, err := freePort()
	if err != nil {
		t.Fatal(err)
	}
	start := func() (*exec.Cmd, *bytes.Buffer) {
		c := exec.Command(packed, "run")
		c.Dir = dir
		c.Env = []string{"COCOON_ADDR=" + port, "COCOON_DB_NAME=" + dir + "/data/cocoon.db", "COCOON_HOSTNAME=b.zz"}
		var log bytes.Buffer
		c.Stdout, c.Stderr = &log, &log
		if err := c.Start(); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Process.Kill() })
		for range 200 {
			if resp, err := http.Get("http://" + port + "/xrpc/_health"); err == nil {
				resp.Body.Close()
				return c, &log
			}
			time.Sleep(20 * time.Millisecond)
		}
		t.Fatal("it didn't start: ", log.String())
		return nil, nil
	}
	c, log := start()
	get := func(path string) string {
		resp, err := http.Get("http://" + port + path)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		b, _ := io.ReadAll(resp.Body)
		return strings.TrimSpace(string(b))
	}
	if env := get("/env"); !strings.Contains(env, "DIAMONDBACK_HOSTNAME=b.zz") || strings.Contains(env, "COCOON_") {
		t.Errorf("env: %s", env)
	}
	if got := get("/fetch?url=https://127.0.0.1/"); !strings.HasPrefix(got, "502 forbidden-address") {
		t.Errorf("fetch: %s", got)
	}

	// A client that has sent all it will send still gets its answer.
	conn, err := net.Dial("tcp", port)
	if err != nil {
		t.Fatal(err)
	}
	io.WriteString(conn, "GET /xrpc/_health HTTP/1.1\r\nHost: b.zz\r\n\r\n")
	conn.(*net.TCPConn).CloseWrite()
	if resp, err := http.ReadResponse(bufio.NewReader(conn), nil); err != nil || resp.StatusCode != 200 {
		t.Errorf("half-closed: %v", err)
	}
	conn.Close()

	c.Process.Signal(syscall.SIGTERM)
	if err := c.Wait(); err != nil || !strings.Contains(log.String(), "standin: stopping") {
		t.Errorf("SIGTERM: %v\n%s", err, log)
	}

	c, _ = start()
	http.Get("http://" + port + "/exit?code=3")
	if c.Wait(); c.ProcessState.ExitCode() != 3 {
		t.Errorf("the server's status is lost: %v", c.ProcessState)
	}
}
