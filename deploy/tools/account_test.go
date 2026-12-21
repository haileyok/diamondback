package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Whoever has taken over the server must not lead this program's requests, with a token or a password in them, to another place.
func TestNoRedirect(t *testing.T) {
	reached := 0
	other := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { reached++; w.Write([]byte("{}")) }))
	defer other.Close()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { http.Redirect(w, r, other.URL+"/elsewhere", 307) }))
	defer server.Close()
	m := maker{server: server.URL, host: "pds.example.com", more: headers{"Accept": {"*/*"}}}
	for _, method := range []string{"GET", "POST"} {
		if err := m.ask(method, "com.atproto.server.createSession", "a token", map[string]string{"password": "x"}, nil); err == nil || reached != 0 {
			t.Errorf("%s: %v, and the other place was reached %d times", method, err, reached)
		}
	}
}

// Wherever it is cut off, the same command makes the account after all, once, and with the password that is in the file.
func TestGoesOn(t *testing.T) {
	const did = "did:web:alice.example.com"
	for _, cut := range []string{"nowhere", "show 1", "show 2", "createAccount", "getRecommendedDidCredentials", "show 3", "activateAccount", "describeRepo"} {
		shows, created, active, password, document, reached := 0, 0, false, "", "", false
		// When it gets there for the first time, what was asked for happens, but the answer is only that of a proxy.
		lost := func(what string) bool {
			first := what == cut && !reached
			reached = reached || first
			return first
		}
		server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			var input struct {
				Password string
				Host     string
				Body     []byte
			}
			json.NewDecoder(r.Body).Decode(&input)
			method := r.URL.Path[strings.LastIndexAny(r.URL.Path, "./")+1:]
			output := map[string]any{"accessJwt": "a token", "did": did, "handle": "alice.example.com", "active": active, "handleIsCorrect": true,
				"verificationMethods": map[string]string{"atproto": "did:key:zServer"}}
			switch method {
			case "respond":
				shows++
				method = "show " + string('0'+rune(shows))
				document = string(input.Body)
			case "createAccount":
				if created++; created > 1 {
					w.WriteHeader(400)
				}
				password = input.Password
			case "createSession":
				if created == 0 || input.Password != password {
					w.WriteHeader(401)
				}
			case "activateAccount":
				active = true
			}
			if lost(method) {
				w.WriteHeader(502)
				return
			}
			json.NewEncoder(w).Encode(output)
		}))
		out := filepath.Join(t.TempDir(), "account")
		run := func() error {
			return account([]string{"-server", server.URL, "-host", "pds.example.com", "-identity", "alice.example.com", "-control", server.URL, "-o", out})
		}
		if err := run(); (err == nil) != (cut == "nowhere") {
			t.Errorf("cut at %s: the first run says %v", cut, err)
		}
		if err := run(); err != nil {
			t.Errorf("cut at %s: the second run says %v", cut, err)
		}
		if text, _ := os.ReadFile(out); created != 1 || !active || !strings.Contains(string(text), password) || !strings.Contains(document, "zServer") {
			t.Errorf("cut at %s: made %d times, active: %v, the file: %q, the document: %q", cut, created, active, text, document)
		}
		server.Close()
	}
}

// Whether the account is there, only a 401 can deny. Otherwise a server that is away for a moment would cost a working account its document.
func TestTouchesNothingWhenNobodyKnows(t *testing.T) {
	shown := false
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		shown = shown || r.URL.Path == "/respond"
		w.WriteHeader(502)
	}))
	defer server.Close()
	out := filepath.Join(t.TempDir(), "account")
	os.WriteFile(out, []byte("server x\nhandle alice.example.com\ndid did:web:alice.example.com\npassword p\n"), 0o600)
	args := []string{"-server", server.URL, "-host", "pds.example.com", "-identity", "alice.example.com", "-control", server.URL, "-o", out}
	if err := account(args); err == nil || shown {
		t.Errorf("it says %v, and published: %v", err, shown)
	}
	os.WriteFile(out, []byte("server x\nhandle bob.example.com\ndid did:web:bob.example.com\npassword p\n"), 0o600)
	if err := account(args); err == nil || shown {
		t.Errorf("somebody else's file: it says %v, and published: %v", err, shown)
	}
}
