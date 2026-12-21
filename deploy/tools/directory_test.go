package main

import (
	"crypto/ecdsa"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// standins are a directory that keeps the rules, and a server that reads it and gives an account its keys.
type standins struct {
	t                        *testing.T
	log                      []entry
	cut                      string // here what is asked for happens, and the answer is lost
	reached, created, active bool
	password, kem            string
	sent                     []string
	before                   int // whoever stands before the directory answers the next operation with this, once
	folder, socket           string
	server, directory        *httptest.Server
}

const theirKeys = 1000 // the secrets of the server's keys are the numbers from here on

func keyOf(n int64) string { key, _ := publicOf(big.NewInt(theirKeys + n)); return key }

func newPlace(t *testing.T, cut string) *standins {
	p := &standins{t: t, cut: cut, kem: keyOf(2), folder: filepath.Join(t.TempDir(), "keys"), socket: filepath.Join(t.TempDir(), "s")}
	p.directory = httptest.NewUnstartedServer(http.HandlerFunc(p.asDirectory))
	p.directory.Listener.Close()
	p.directory.Listener, _ = net.Listen("unix", p.socket)
	p.directory.StartTLS()
	p.server = httptest.NewServer(http.HandlerFunc(p.asServer))
	t.Cleanup(func() { p.directory.Close(); p.server.Close() })
	roots := filepath.Join(t.TempDir(), "roots")
	os.WriteFile(roots, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: p.directory.Certificate().Raw}), 0o600)
	os.Setenv("SSL_CERT_FILE", roots) // read once by the whole program, and the certificate is always the same
	return p
}

func (p *standins) lost(what string, w http.ResponseWriter) bool {
	if what == p.cut && !p.reached {
		p.reached = true
		w.WriteHeader(502)
		return true
	}
	return false
}

func (p *standins) last() operation {
	for i := len(p.log) - 1; i >= 0; i-- {
		if !p.log[i].Nullified {
			return p.log[i].Operation
		}
	}
	return nil
}

func (p *standins) asDirectory(w http.ResponseWriter, r *http.Request) {
	did, what, _ := strings.Cut(r.URL.Path[1:], "/")
	last := p.last()
	switch {
	case r.Method == "POST" && p.before != 0:
		w.WriteHeader(p.before)
		p.before = 0
	case r.Method == "POST":
		var op operation
		json.NewDecoder(r.Body).Decode(&op)
		log, err := follow(did, p.log, op, time.Now().Add(time.Duration(len(p.log))*time.Millisecond))
		if err != nil {
			http.Error(w, err.Error(), 400)
			return
		}
		p.log = log
		p.sent = append(p.sent, op["type"].(string))
		p.lost("operation "+string('0'+rune(len(p.sent))), w)
	case last == nil || p.log[0].DID != did || what == "" && last["type"] == "plc_tombstone":
		w.WriteHeader(404)
	case what == "log/last":
		json.NewEncoder(w).Encode(last)
	default:
		w.Write([]byte("{}"))
	}
}

func (p *standins) asServer(w http.ResponseWriter, r *http.Request) {
	var input struct{ Did, Handle, Password string }
	body, _ := io.ReadAll(r.Body)
	json.Unmarshal(body, &input)
	method := r.URL.Path[strings.LastIndex(r.URL.Path, ".")+1:]
	last := p.last()
	methods, _ := last["verificationMethods"].(map[string]any)
	output := map[string]any{"accessJwt": "a token", "did": input.Did, "handle": "name.example.com", "active": p.active, "handleIsCorrect": true}
	if len(p.log) > 0 {
		output["did"] = p.log[0].DID
	}
	switch method {
	case "reserveSigningKey":
		output = map[string]any{"signingKey": keyOf(1)}
	case "reserveKemKey":
		output = map[string]any{"kemKey": p.kem}
	case "createAccount":
		token := strings.Split(strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer "), ".")
		signature, err := base64.RawURLEncoding.DecodeString(token[len(token)-1])
		key, _ := methods["atproto"].(string)
		verify, _, wrong := verifier(key)
		digest := sha256.Sum256([]byte(strings.Join(token[:len(token)-1], ".")))
		if err != nil || wrong != nil || p.created || !verify(digest[:], new(big.Int).SetBytes(signature[:32]), new(big.Int).SetBytes(signature[32:])) {
			p.t.Errorf("createAccount: %v %v, there already: %t", err, wrong, p.created)
			w.WriteHeader(400)
			return
		}
		p.created, p.password = true, input.Password
	case "createSession":
		if !p.created || input.Password != p.password {
			w.WriteHeader(401)
			return
		}
	case "getRecommendedDidCredentials":
		output = map[string]any{"rotationKeys": []string{keyOf(0)}, "alsoKnownAs": []string{"at://name.example.com"}, "services": services("pds.example.com"),
			"verificationMethods": map[string]string{"atproto": keyOf(1), "atproto_kem": p.kem}}
	case "activateAccount":
		if methods["atproto"] != keyOf(1) {
			w.WriteHeader(400)
			return
		}
		p.active = true
	}
	if !p.lost(method, w) {
		json.NewEncoder(w).Encode(output)
	}
}

const directoryURL = "https://plc.example.com"

func (p *standins) account(more ...string) error {
	nothing := filepath.Join(filepath.Dir(p.folder), "publish")
	os.WriteFile(nothing, []byte("#!/bin/sh\nexec cat >/dev/null\n"), 0o700)
	return account(append([]string{"-server", p.server.URL, "-host", "pds.example.com", "-identity", "name.example.com", "-publish", nothing, "-o", filepath.Join(filepath.Dir(p.folder), "password"),
		"-plc", p.folder, "-rotation", keyOf(0), "-directory", directoryURL, "-standin", p.socket}, more...))
}

func (p *standins) end(more ...string) error {
	return endDID(append([]string{"-plc", p.folder, "-directory", directoryURL, "-standin", p.socket}, more...))
}

// Nothing is sent without the switch. With it there are two entries and one account, wherever it was cut off, and then the DID ends.
func TestDirectoryAccount(t *testing.T) {
	for _, cut := range []string{"nowhere", "reserveSigningKey", "operation 1", "createAccount", "getRecommendedDidCredentials", "operation 2", "activateAccount", "describeRepo", "operation 3"} {
		p := newPlace(t, cut)
		err := p.account()
		if cut == "reserveSigningKey" {
			if err == nil || p.account() == nil {
				t.Error("a folder that isn't whole is taken")
			}
			p.folder += "2"
			err = p.account()
		}
		if err != nil || len(p.sent) != 0 || p.created {
			t.Fatalf("%s: without the switch: %v, sent %v", cut, err, p.sent)
		}
		for _, wrong := range []string{"https://plc.example.org", "yes", directoryURL + "/"} {
			if err := p.account("-send-for-good", wrong); err == nil || len(p.sent) != 0 {
				t.Errorf("%s: -send-for-good %s: %v, sent %v", cut, wrong, err, p.sent)
			}
		}
		first, _ := os.ReadFile(filepath.Join(p.folder, steps[0]))
		runs := 1
		for ; runs < 4; runs++ {
			if err = p.account("-send-for-good", directoryURL); err == nil {
				break
			}
		}
		again, _ := os.ReadFile(filepath.Join(p.folder, steps[0]))
		if err != nil || strings.Join(p.sent, " ") != "plc_operation plc_operation" || !p.active || string(first) != string(again) || runs > 2 {
			t.Errorf("cut off at %s: %v after %d runs, sent %v, active %t", cut, err, runs, p.sent, p.active)
		}
		if err := p.end(); err != nil || len(p.sent) != 2 {
			t.Errorf("%s: the end without the switch: %v, sent %v", cut, err, p.sent)
		}
		for range 2 {
			if err := p.end("-send-for-good", directoryURL); err != nil || strings.Join(p.sent, " ") != "plc_operation plc_operation plc_tombstone" {
				t.Errorf("%s: the end: %v, sent %v", cut, err, p.sent)
			}
		}
		if err := p.account("-send-for-good", directoryURL); err != nil && len(p.sent) != 3 {
			t.Errorf("%s: after the end: %v, sent %v", cut, err, p.sent)
		}
	}
}

// If the server gives the account other keys than it had said, the second operation isn't sent before somebody has seen the new one.
func TestOtherKeys(t *testing.T) {
	p := newPlace(t, "")
	if err := p.account(); err != nil {
		t.Fatal(err)
	}
	p.kem = keyOf(3)
	if err := p.account("-send-for-good", directoryURL); err == nil || len(p.sent) != 1 {
		t.Errorf("%v, sent %v", err, p.sent)
	}
	if err := p.account("-send-for-good", directoryURL); err != nil || len(p.sent) != 2 || p.last()["verificationMethods"].(map[string]any)["atproto_kem"] != p.kem {
		t.Errorf("%v, sent %v", err, p.sent)
	}
	if err := p.end("-send-for-good", directoryURL); err != nil {
		t.Error(err)
	}
}

// The DID can be ended after the first operation alone, after one that somebody else has added, and after one that has taken our key away. Not when that is too long ago.
func TestEnds(t *testing.T) {
	theirs, _ := newKey(filepath.Join(t.TempDir(), "theirs"))
	for what, c := range map[string]struct {
		operations int
		keys       string // of the one more: whose there are, in that order. "" for an end
		ago        time.Duration
		ends       bool
		undone     bool // whether they can take the end back
	}{
		"the first alone":                {1, "", 0, true, false},
		"their key first":                {3, "theirs ours", time.Hour, true, false},
		"their key first, long ago":      {3, "theirs ours", 73 * time.Hour, true, true},
		"our key first, long ago":        {3, "ours theirs", 73 * time.Hour, true, false},
		"their key alone":                {3, "theirs", time.Hour, true, false},
		"their key alone, long ago":      {3, "theirs", 73 * time.Hour, false, false},
		"they have ended it":             {3, "", time.Hour, true, false},
		"they have ended it, long ago":   {3, "", 73 * time.Hour, true, false},
		"nobody has changed it, usually": {2, "", time.Hour, true, false},
	} {
		p := newPlace(t, "")
		p.account()
		d, err := openDirectoryAccount(p.folder)
		if err != nil {
			t.Fatal(err)
		}
		for i := range min(c.operations, 2) {
			op, _ := d.read(i)
			if i == 1 {
				// Somebody has the server's key. Here that is one that we have.
				first, _ := d.read(0)
				prev, _ := cidOf(first)
				op, _ = d.operation(op["verificationMethods"].(map[string]any), []string{didKeyOf(&theirs.PublicKey)}, prev)
				last, _ := cidOf(op)
				end, _ := signed(operation{"type": "plc_tombstone", "prev": last}, d.key)
				for j, one := range []operation{op, end} {
					os.Remove(d.file(steps[j+1]))
					d.write(j+1, one)
				}
			}
			if p.log, err = follow(d.did, p.log, op, time.Now().Add(-c.ago-time.Duration(3-i)*time.Hour)); err != nil {
				t.Fatal(what, err)
			}
		}
		if c.operations == 3 {
			prev, _ := cidOf(p.last())
			op := operation{"type": "plc_tombstone", "prev": prev}
			if c.keys != "" {
				keys := []any{}
				for _, whose := range strings.Fields(c.keys) {
					keys = append(keys, didKeyOf(&map[string]*ecdsa.PrivateKey{"ours": d.key, "theirs": theirs}[whose].PublicKey))
				}
				op = operation{"type": "plc_operation", "rotationKeys": keys, "verificationMethods": map[string]any{}, "alsoKnownAs": []any{}, "services": map[string]any{}, "prev": prev}
			}
			op, _ = signed(op, theirs)
			if p.log, err = follow(d.did, p.log, op, time.Now().Add(-c.ago)); err != nil {
				t.Fatal(what, err)
			}
		}
		said := printed(func() { err = p.end("-send-for-good", directoryURL) })
		if (err == nil) != c.ends || c.ends != (p.last()["type"] == "plc_tombstone") {
			t.Errorf("%s: %v, and the last is %v", what, err, p.last())
		}
		// They try to take it back, after each entry that there is.
		undone := false
		for _, one := range p.log {
			op, _ := signed(operation{"type": "plc_operation", "rotationKeys": []any{didKeyOf(&theirs.PublicKey)}, "verificationMethods": map[string]any{}, "alsoKnownAs": []any{}, "services": map[string]any{}, "prev": one.CID}, theirs)
			_, err := follow(d.did, p.log, op, time.Now().Add(time.Hour))
			undone = undone || c.ends && err == nil
		}
		if undone != c.undone || strings.Contains(said, "CAN BE UNDONE") != c.undone {
			t.Errorf("%s: undone %t, and it says %q", what, undone, said)
		}
		if err := p.end("-send-for-good", directoryURL); (err == nil) != c.ends {
			t.Errorf("%s, once more: %v", what, err)
		}
	}
}

// Only the directory's own no lets the tool make another end, one that others could take back. After any other answer the same command goes on.
func TestEndRefusedByOthers(t *testing.T) {
	for _, status := range []int{403, 404, 409, 413, 429, 502} {
		p := newPlace(t, "")
		if err := errors.Join(p.account(), p.account("-send-for-good", directoryURL)); err != nil {
			t.Fatal(err)
		}
		d, _ := openDirectoryAccount(p.folder)
		theirs, _ := newKey(filepath.Join(t.TempDir(), "theirs"))
		// It is enough that the last one isn't ours. Here our own key has made it.
		prev, _ := cidOf(p.last())
		op, _ := signed(operation{"type": "plc_operation", "rotationKeys": []any{didKeyOf(&theirs.PublicKey), didKeyOf(&d.key.PublicKey)}, "verificationMethods": map[string]any{}, "alsoKnownAs": []any{}, "services": map[string]any{}, "prev": prev}, d.key)
		log, err := follow(d.did, p.log, op, time.Now().Add(time.Second))
		if err != nil {
			t.Fatal(err)
		}
		p.log, p.before = log, status
		if err := p.end("-send-for-good", directoryURL); err == nil || errors.Is(err, errRefused) || len(p.sent) != 2 {
			t.Errorf("%d: %v, sent %v", status, err, p.sent)
		}
	}
}

func printed(what func()) string {
	out := os.Stdout
	defer func() { os.Stdout = out }()
	read, write, _ := os.Pipe()
	os.Stdout = write
	what()
	write.Close()
	text, _ := io.ReadAll(read)
	return string(text)
}

// The keys go into no checkout, and into no folder that others can read.
func TestFolder(t *testing.T) {
	base := t.TempDir()
	os.MkdirAll(filepath.Join(base, "checkout/.git"), 0o700)
	os.MkdirAll(filepath.Join(base, "checkout/below"), 0o700)
	os.WriteFile(filepath.Join(base, "file"), nil, 0o600)
	os.Mkdir(filepath.Join(base, "open"), 0o755)
	os.Symlink(filepath.Join(base, "checkout/below"), filepath.Join(base, "link"))
	for path, good := range map[string]bool{
		"new": true, "checkout/new": false, "checkout/below/new": false, "checkout": false, "link/new": false, "link": false, "open": false, "file": false, "open/new": true, "none/new": false,
	} {
		if err := openFolder(filepath.Join(base, path), true); (err == nil) != good {
			t.Errorf("%s: %v", path, err)
		}
	}
	if err := openFolder("keys", true); err == nil {
		t.Error("a path that isn't whole")
	}
	// Below a git worktree, .git is a file.
	os.Mkdir(filepath.Join(base, "worktree"), 0o700)
	os.WriteFile(filepath.Join(base, "worktree/.git"), nil, 0o600)
	if err := openFolder(filepath.Join(base, "worktree/new"), true); err == nil {
		t.Error("in a worktree")
	}
	for _, url := range []string{"", "plc.directory", "http://plc.example.com", "https://plc.example.com/", "https://a@plc.example.com", "https://plc.example.com:443", "https://localhost", "https://PLC.example.com"} {
		if _, err := directoryAt(url, ""); err == nil {
			t.Errorf("%q is taken for a directory", url)
		}
	}
}
