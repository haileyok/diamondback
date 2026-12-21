package proxy

import (
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

const (
	aDID = "did:plc:abcdefghijklmnopqrstuvwx"
	bDID = "did:plc:234567abcdefghijklmnopqr"
)

func escaped(did string) string { return strings.ReplaceAll(did, ":", "%3A") }

// A rule for one DID lets out what writes that, and nothing that is only like it.
func TestWritesOneDID(t *testing.T) {
	var said strings.Builder
	var status atomic.Int64
	status.Store(200)
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/hangs" || status.Load() == 0 {
			panic(http.ErrAbortHandler)
		}
		w.WriteHeader(int(status.Load()))
	})
	old := f.proxy.Config.Handler.(*Proxy).cfg
	with := func(config Config) {
		t.Helper()
		config.Resolver, config.Roots, config.Connect, config.Log = f.internet, old.Roots, f.connect, log.New(&said, "egress: ", 0)
		config.Home = func() netip.Addr { return netip.MustParseAddr("9.9.9.9") }
		f.proxy = httptest.NewServer(New(config))
		t.Cleanup(f.proxy.Close)
	}
	asks := func(method, target, wanted string) {
		t.Helper()
		resp, body, err := f.do(t, method, target, nil, "{}")
		if err != nil {
			t.Fatalf("%s %s: %v", method, target, err)
		}
		if got := resp.Header.Get("Egress-Error"); got != wanted {
			t.Errorf("%s %s: %d %q %q, and not %q", method, target, resp.StatusCode, got, body, wanted)
		}
	}
	const at = "https://example.com/"
	f.names["down.zz"] = []string{"5.6.7.8"}
	texts := []string{"GET,HEAD https://example.com/", "POST https://example.com/did:plc:*", "GET https://*/", "POST https://down.zz/did:plc:*", "POST https://none.zz/did:plc:*"}
	with(Config{Only: rules(t, texts...)})
	for _, path := range []string{
		"", "did:plc:", "did:plc:*", aDID + "/", aDID + "/log", aDID + "?a=b", aDID + "?", aDID[:31], aDID + "a", strings.ToUpper(aDID), "did:plc:abcdefghijklmnopqrstuvw1", "did:plc:abcdefghijklmnopqrstuvw8",
		"did:plc:%61bcdefghijklmnopqrstuvwx", "/" + aDID, "x/" + aDID, "x/../" + aDID, "did:web:abcdefghijklmnopqrstuvwx", "did%253Aplc%253Aabcdefghijklmnopqrstuvwx", aDID + "%2Flog", aDID + "%00", aDID + "%0a",
	} {
		asks("POST", at+path, ErrTarget)
	}
	for _, method := range []string{"PUT", "PATCH", "DELETE", "post", "OPTIONS"} {
		asks(method, at+aDID, ErrTarget)
	}
	// Nor any other host, though GET may go to all of them, and nor this one at another port.
	asks("POST", "https://two.zz/"+aDID, ErrTarget)
	asks("POST", "https://example.com:8443/"+aDID, ErrTarget)
	if len(f.seen) != 0 || strings.Contains(said.String(), "is asked to write") {
		t.Fatalf("%d requests arrived: %s", len(f.seen), &said)
	}

	said.Reset()
	asks("POST", at+aDID, "")
	asks("POST", at+escaped(aDID), "")
	asks("POST", at+strings.ToLower(escaped(aDID)), "")
	asks("GET", at+aDID, "")
	asks("GET", at+aDID+"/log/last", "")
	status.Store(400)
	asks("POST", at+bDID, "")
	status.Store(0)
	asks("POST", at+bDID, ErrUpstream)
	asks("POST", "https://down.zz/"+bDID, ErrConnect)
	asks("POST", "https://none.zz/"+bDID, ErrName)
	var lines []string
	for _, line := range strings.Split(strings.TrimSpace(said.String()), "\n") {
		if strings.HasPrefix(line, "egress: did:plc:") {
			lines = append(lines, line)
		}
	}
	number := func(did, host, n string) string {
		return "egress: " + did + ": " + host + " is asked to write it, number " + n + " of 20 within an hour"
	}
	wanted := []string{
		number(aDID, "example.com", "1"), "egress: " + aDID + ": example.com answers 200",
		number(aDID, "example.com", "2"), "egress: " + aDID + ": example.com answers 200",
		number(aDID, "example.com", "3"), "egress: " + aDID + ": example.com answers 200",
		number(bDID, "example.com", "4"), "egress: " + bDID + ": example.com answers 400",
		number(bDID, "example.com", "5"), "egress: " + bDID + ": example.com doesn't answer, and may have written it: " + ErrUpstream,
		number(bDID, "down.zz", "6"), "egress: " + bDID + ": down.zz hasn't got it: " + ErrConnect,
		number(bDID, "none.zz", "7"), "egress: " + bDID + ": none.zz hasn't got it: " + ErrName,
	}
	if strings.Join(lines, "\n") != strings.Join(wanted, "\n") {
		t.Errorf("the log:\n%s\nand not:\n%s", strings.Join(lines, "\n"), strings.Join(wanted, "\n"))
	}

	// A host that only gets GET stays so, whatever a rule says: -plc-writes has to be there as well.
	status.Store(200)
	with(Config{Only: rules(t, texts...), ReadOnly: []string{"example.com"}})
	asks("POST", at+aDID, ErrTarget)
	asks("GET", at+aDID, "")
}

// The ceiling is for all DIDs and all hosts together, counts what failed too, and says so. Reading goes on.
func TestWritesCeiling(t *testing.T) {
	var said strings.Builder
	arrived := 0
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			arrived++
		}
		io.WriteString(w, "{}")
	})
	old := f.proxy.Config.Handler.(*Proxy).cfg
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, Log: log.New(&said, "egress: ", 0), Writes: 3,
		Only: rules(t, "GET https://example.com/", "POST https://example.com/did:plc:*", "POST https://down.zz/did:plc:*")}))
	defer f.proxy.Close()
	for i, target := range []string{"https://example.com/" + aDID, "https://down.zz/" + aDID, "https://example.com/" + bDID, "https://example.com/" + aDID, "https://down.zz/" + bDID} {
		resp, body, err := f.do(t, "POST", target, nil, "{}")
		if err != nil {
			t.Fatal(err)
		}
		if isLate := i >= 3; isLate != strings.Contains(body, "NO MORE THAN 3 WRITES") || isLate && resp.Header.Get("Egress-Error") != ErrTarget {
			t.Errorf("the %dth: %d %q", i+1, resp.StatusCode, body)
		}
	}
	if resp, _, err := f.do(t, "GET", "https://example.com/"+aDID, nil, ""); err != nil || resp.StatusCode != 200 {
		t.Errorf("GET: %v %v", resp, err)
	}
	if arrived != 2 || strings.Count(said.String(), "NO MORE THAN 3 WRITES") != 2 {
		t.Errorf("%d arrived. The log: %s", arrived, &said)
	}

	// An hour is an hour from each of them.
	var w writes
	start := time.Now()
	for _, c := range []struct {
		after time.Duration
		nth   int
	}{{0, 1}, {time.Minute, 2}, {2 * time.Minute, 0}, {time.Hour - 1, 0}, {time.Hour, 2}, {time.Hour + 1, 0}, {time.Hour + time.Minute, 2}, {3 * time.Hour, 1}} {
		if nth, err := w.one(start.Add(c.after), 2); nth != c.nth || (err != nil) != (c.nth == 0) {
			t.Errorf("after %v: %d, %v", c.after, nth, err)
		}
	}
}

func TestParseWriteRule(t *testing.T) {
	for _, text := range []string{"GET https://plc.directory/did:plc:*", "GET,POST https://plc.directory/did:plc:*", "POST https://plc.directory/did:plc:*/log", "POST https://plc.directory/did:web:*",
		"POST https://plc.directory/did:plc:a*", "POST https://*/did:plc:*", "POST https://plc.directory/x/did:plc:*", "POST http://plc.directory/did:plc:*", "POST https://plc.invalid/did:plc:*"} {
		if rule, err := ParseRule(text); err == nil {
			t.Errorf("%s is taken: %v", text, rule)
		}
	}
	if rule, err := ParseRule("POST https://plc.directory/did:plc:*"); err != nil || rule.Path != didPath {
		t.Errorf("%v %v", rule, err)
	}
}
