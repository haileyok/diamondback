package proxy

import (
	"encoding/base64"
	"fmt"
	"log"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"strings"
	"testing"
	"time"
)

func tokenOf(did string) map[string]string {
	claims := base64.RawURLEncoding.EncodeToString(fmt.Appendf(nil, `{"iss":%q,"aud":"did:web:example.com"}`, did))
	return map[string]string{"Authorization": "Bearer e30." + claims + ".c2ln"}
}

// How often an AppView is asked, by one account, by all of them, and by whoever has no name.
func TestPaces(t *testing.T) {
	const cDID, dDID = "did:web:c.example.com", "did:web:d.example.com%3A8443"
	var said strings.Builder
	p := New(Config{Only: rules(t, "GET,POST https://view.zz/xrpc/", "POST https://relay.zz"+askToCome, "GET https://*/"), Pace: Pace{All: 10, Each: 4, Nameless: 2, Kept: 3, Few: 2, Crawl: 2}, Log: log.New(&said, "", 0)})
	begin := time.Unix(1000, 0)
	now := begin
	asks := func(method, target, did string, wanted time.Duration) {
		t.Helper()
		r := httptest.NewRequest(method, target, nil)
		for name, value := range tokenOf(did) {
			if did != "" {
				r.Header.Set(name, value)
			}
		}
		wait, is := p.tooOften(r, now)
		if is != (wanted > 0) || wait != wanted {
			t.Errorf("%s %s for %q: %v %v, and not %v", method, target, did, is, wait, wanted)
		}
	}
	says := func(lines ...string) {
		t.Helper()
		if want := strings.Join(append(lines, ""), "\n"); said.String() != want {
			t.Errorf("%s\nand not\n%s", &said, want)
		}
		said.Reset()
	}
	const view = "https://view.zz/xrpc/app.bsky.feed.getTimeline"
	for range 4 {
		asks("GET", view, aDID, 0)
		now = now.Add(time.Minute)
	}
	asks("GET", view, aDID, time.Minute)
	asks("POST", "https://VIEW.zz./xrpc/x?a=b", aDID, time.Minute)
	says("view.zz: NO MORE THAN 4 QUESTIONS GO THERE IN 5 MINUTES FOR " + aDID + ", and the next may in 1m0s at the earliest")
	// Others go on, and all without a name together have less.
	asks("GET", view, "", 0)
	asks("GET", view, "", 0)
	asks("GET", view, "", 5*time.Minute)
	says("view.zz: NO MORE THAN 2 QUESTIONS GO THERE IN 5 MINUTES FOR no name, and the next may in 5m0s at the earliest")
	// The last three are for those who have asked less than twice.
	asks("GET", view, bDID, 0)
	asks("GET", view, bDID, 0)
	asks("GET", view, bDID, 2*time.Minute)
	says("view.zz: NO MORE THAN 7 QUESTIONS GO THERE IN 5 MINUTES FOR those who have asked 2 times or more, and the next may in 2m0s at the earliest")
	asks("GET", view, cDID, 0)
	asks("GET", view, cDID, 0)
	asks("GET", view, dDID, time.Minute)
	says("view.zz: NO MORE THAN 10 QUESTIONS GO THERE IN 5 MINUTES FOR all together, and the next may in 1m0s at the earliest")
	// Other hosts have none of that.
	for range 20 {
		asks("GET", "https://example.com/", "", 0)
	}
	p.answered("VIEW.zz", 429)
	p.answered("view.zz", 200)
	p.TellPaces(now)
	p.TellPaces(now)
	says("view.zz: 10 questions since the last such line, 5 refused here, 1 answered with 429 or 403. In the last five minutes most were for " + aDID + ": 4")
	// The first one is five minutes old, and its place is free, but not for somebody who has asked a lot.
	now = begin.Add(5 * time.Minute)
	asks("GET", view, aDID, 3*time.Minute)
	asks("GET", view, dDID, 0)
	said.Reset()

	now = begin.Add(20 * time.Minute)
	asks("GET", view, dDID, 0)
	for range 2 {
		asks("POST", "https://relay.zz"+askToCome, "", 0)
	}
	p.TellPaces(now)
	says("relay.zz: 2 questions since the last such line, 0 refused here, 0 answered with 429 or 403. In the last five minutes most were for no name: 2",
		"view.zz: 2 questions since the last such line, 1 refused here, 0 answered with 429 or 403. In the last five minutes nobody had more than 1")
	now = now.Add(59 * time.Minute)
	asks("POST", "https://relay.zz"+askToCome, "", time.Minute)
	now = now.Add(time.Minute)
	asks("POST", "https://relay.zz"+askToCome, "", 0)
}

// Without other numbers: two accounts that ask for all that they can get, and for names besides, don't shut out others.
func TestTwoGreedyOnes(t *testing.T) {
	p := New(Config{Only: rules(t, "GET,POST https://view.zz/xrpc/")})
	now := time.Unix(1000, 0)
	got := func(did string, times int) (n int) {
		for range times {
			r := httptest.NewRequest("GET", "https://view.zz/xrpc/x", nil)
			if did != "" {
				r.Header.Set("Authorization", tokenOf(did)["Authorization"])
			}
			if _, is := p.tooOften(r, now); !is {
				n++
			}
		}
		return n
	}
	for _, one := range []struct {
		did  string
		want int
	}{{"", 200}, {aDID, 600}, {bDID, 400}, {"did:web:c", 60}, {"did:web:d", 60}, {"did:web:e", 60}, {"did:web:f", 60}, {"did:web:g", 60}, {"did:web:h", 0}} {
		if n := got(one.did, 1000); n != one.want {
			t.Errorf("%q got %d, and not %d", one.did, n, one.want)
		}
	}
}

// Whatever stands there in place of a token is nobody's. All of those are counted together.
func TestAccountOf(t *testing.T) {
	part := func(text string) string { return base64.RawURLEncoding.EncodeToString([]byte(text)) }
	for text, want := range map[string]string{
		"": noName, "Bearer": noName, "Bearer a.b": noName, "Bearer a.!.c": noName, "Bearer a." + part("[]") + ".c": noName, "Bearer a." + part(`{"iss":7}`) + ".c": noName, "Bearer a." + part(`{"iss":"x"}`) + ".c": noName, "Bearer a." + part(`{"iss":"did:plc:a: b"}`) + ".c": noName,
		"Bearer a." + part(`{"iss":"did:`+strings.Repeat("x", 301)+`"}`) + ".c": noName, "Bearer a." + part(`{"iss":"`+aDID+`"}`) + ".c": aDID,
	} {
		if got := accountOf(http.Header{"Authorization": {text}}); got != want {
			t.Errorf("%q: %q", text, got)
		}
	}
}

// Whoever is refused hears it like an answer of the AppView's, and that one hears nothing.
func TestTooManyIsAnAnswer(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/xrpc/x" {
			http.Redirect(w, r, "https://"+r.URL.Query().Get("to"), http.StatusFound)
		}
	})
	old := f.proxy.Config.Handler.(*Proxy).cfg
	for _, name := range []string{"view", "third", "else", "leads"} {
		f.names[name+".example.com"] = []string{"1.2.3.4"}
	}
	f.proxy = httptest.NewServer(New(Config{Only: rules(t, "GET,POST https://view.example.com/xrpc/", "GET https://third.example.com/one", "GET https://*/"), Pace: Pace{Each: 2}, Resolver: f.internet, Roots: old.Roots, Connect: f.connect,
		Home: func() netip.Addr { return netip.MustParseAddr("9.9.9.9") }}))
	t.Cleanup(f.proxy.Close)
	for i, want := range []int{200, 200, 429, 429} {
		resp, body, err := f.do(t, "GET", "https://view.example.com/xrpc/x", tokenOf(aDID), "")
		if err != nil || resp.StatusCode != want || resp.Header.Get("Egress-Error") != "" {
			t.Fatalf("%d: %v %v %q", i, err, resp, body)
		}
		if want == 429 && (resp.Header.Get("Content-Type") != "application/json" || !strings.HasPrefix(body, `{"error":"RateLimitExceeded",`) || resp.Header.Get("Retry-After") == "") {
			t.Errorf("%v %q", resp.Header, body)
		}
	}
	if len(f.seen) != 2 {
		t.Errorf("%d arrived", len(f.seen))
	}
	// No other host can have us go there: that would be counted for nobody. Not to any host with a rule of its own, and to all others it can.
	for to, want := range map[string]string{"view.example.com/xrpc/x": ErrRedirect, "VIEW.example.com./xrpc/x": ErrRedirect, "third.example.com/one": ErrRedirect, "else.example.com/xrpc/x": ""} {
		resp, body, err := f.do(t, "GET", "https://leads.example.com/?to="+to, map[string]string{"Egress-Redirects": "3"}, "")
		if err != nil || resp.Header.Get("Egress-Error") != want {
			t.Errorf("to %s: %v %v %q", to, err, resp, body)
		}
	}
}
