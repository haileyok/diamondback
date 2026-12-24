package proxy

import (
	"io"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"strings"
	"testing"
)

func rules(t *testing.T, texts ...string) (all []Rule) {
	t.Helper()
	for _, text := range texts {
		r, err := ParseRule(text)
		if err != nil {
			t.Fatal(err)
		}
		all = append(all, r)
	}
	return all
}

// With rules, what none of them names doesn't go out, however it is written, and nobody is asked for its address.
func TestOnlyRules(t *testing.T) {
	where := ""
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/read/start" {
			http.Redirect(w, r, where, http.StatusFound)
			return
		}
		io.WriteString(w, "reached")
	})
	f.names["other.zz"], f.names["sub.example.com"] = f.names["example.com"], f.names["example.com"]
	old := f.proxy.Config.Handler.(*Proxy).cfg
	open := f.proxy
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect,
		Only: rules(t, "GET,HEAD https://example.com/read/", "POST https://example.com/xrpc/one", "GET https://two.zz/", "TXT _atproto.alice.zz")}))
	defer f.proxy.Close()

	refused := [][2]string{
		{"POST", "https://example.com/read/x"}, {"PUT", "https://example.com/read/x"}, {"get", "https://example.com/read/x"}, {"GET", "https://example.com/"},
		{"GET", "https://example.com"}, {"GET", "https://example.com/read"}, {"GET", "https://example.com/READ/x"}, {"GET", "https://example.com/xrpc/one"},
		{"POST", "https://example.com/xrpc/one/"}, {"POST", "https://example.com/xrpc/one/more"}, {"POST", "https://example.com/xrpc/one2"}, {"POST", "https://example.com/xrpc/%6Fne"},
		{"POST", "https://example.com/xrpc/one?a=b"}, {"POST", "https://example.com/xrpc/one?"},
		{"GET", "https://example.com/read/../xrpc"}, {"GET", "https://example.com/read/%2e%2e/xrpc"}, {"GET", "https://example.com/read/..%2Fxrpc"},
		{"GET", "https://example.com:8443/read/x"}, {"GET", "https://example.com:0443/read/x"}, {"GET", "https://sub.example.com/read/x"}, {"GET", "https://other.zz/read/x"},
		{"GET", "https://1.2.3.4/read/x"}, {"GET", "https://example.com../read/x"}, {"GET", "http://example.com/read/x"}, {"GET", "https://a@example.com/read/x"},
	}
	for _, c := range refused {
		resp, body, err := f.do(t, c[0], c[1], nil, "")
		if err != nil || resp.StatusCode != 502 || resp.Header.Get("Egress-Error") != ErrTarget {
			t.Errorf("%s %s: %d %q %v", c[0], c[1], resp.StatusCode, body, err)
		}
	}
	if len(f.seen) != 0 || len(f.dialed()) != 0 {
		t.Errorf("%d requests reached the target, dialed %v", len(f.seen), f.dialed())
	}
	for _, c := range [][2]string{
		{"GET", "https://example.com/read/"}, {"GET", "https://example.com/read/x?y=../z"}, {"HEAD", "https://example.com/read/x"}, {"GET", "https://EXAMPLE.com.:443/read/x"},
		{"POST", "https://example.com/xrpc/one"}, {"GET", "https://two.zz"}, {"GET", "https://two.zz/?a=b"},
	} {
		// (The answer to HEAD has a length and no body, which `do` doesn't know.)
		if resp, body, err := f.do(t, c[0], c[1], nil, ""); err != nil && c[0] != "HEAD" || resp.Header.Get("Egress-Error") == ErrTarget {
			t.Errorf("%s %s: %d %q %v", c[0], c[1], resp.StatusCode, body, err)
		}
	}
	// A redirect goes no further than a request.
	three := map[string]string{"Egress-Redirects": "3"}
	for to, want := range map[string]string{"/read/end": "", "/elsewhere": ErrRedirect, "https://other.zz/read/end": ErrRedirect, "https://example.com:8443/read/end": ErrRedirect} {
		where = to
		before := len(f.dialed())
		resp, body, _ := f.do(t, "GET", "https://example.com/read/start", three, "")
		if resp.Header.Get("Egress-Error") != want || want == "" && body != "reached" {
			t.Errorf("redirect to %s: %d %q %q", to, resp.StatusCode, resp.Header.Get("Egress-Error"), body)
		}
		if to == "https://other.zz/read/end" && len(f.dialed())-before > 1 {
			t.Errorf("redirect to %s: dialed %v", to, f.dialed()[before:])
		}
	}
	for name, want := range map[string]string{
		"_atproto.alice.zz": `{"records":["did=did:plc:abc","other"]}`, "_ATPROTO.alice.zz": "", "_atproto.nobody.zz": ErrTarget, "alice.zz": ErrTarget, "example.com": ErrTarget,
	} {
		resp, body, _ := f.do(t, "GET", "http://egress/dns/txt?name="+name, nil, "")
		if got := resp.Header.Get("Egress-Error"); want == ErrTarget && got != want || want != ErrTarget && (got == ErrTarget || want != "" && strings.TrimSpace(body) != want) {
			t.Errorf("TXT of %s: %d %q %s", name, resp.StatusCode, got, body)
		}
	}
	// Without rules, all of that but the last three goes out.
	f.proxy = open
	for _, c := range refused[:len(refused)-3] {
		if resp, _, _ := f.do(t, c[0], c[1], nil, ""); resp.Header.Get("Egress-Error") == ErrTarget {
			t.Errorf("control: %s %s: %d %q", c[0], c[1], resp.StatusCode, resp.Header.Get("Egress-Error"))
		}
	}
}

// Nobody is asked to crawl, unless a rule says whom.
func TestNoCrawl(t *testing.T) {
	where := ""
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/start" {
			http.Redirect(w, r, where, http.StatusFound)
			return
		}
		io.WriteString(w, "reached")
	})
	old, open := f.proxy.Config.Handler.(*Proxy).cfg, f.proxy
	closed := httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, NoCrawl: true}))
	defer closed.Close()
	named := httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, NoCrawl: true, Only: rules(t, "POST https://example.com/xrpc/com.atproto.sync.requestCrawl")}))
	defer named.Close()
	// A rule for all below a path names no such request.
	below := httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, NoCrawl: true, Only: rules(t, "GET,POST https://example.com/", "POST https://relay.zz/xrpc/com.atproto.sync.requestCrawl")}))
	defer below.Close()
	const right = "https://example.com/xrpc/com.atproto.sync.requestCrawl"
	for _, c := range []struct {
		method, url         string
		open, closed, named string
	}{
		{"POST", right, "", ErrTarget, ""}, {"POST", right + "?a=b", "", ErrTarget, ErrTarget}, {"GET", right, "", ErrTarget, ErrTarget},
		{"POST", "https://example.com/xrpc/com.atproto.sync.request%43rawl", "", ErrTarget, ErrTarget}, {"POST", "https://example.com/xrpc/com.atproto.sync.requestcrawl/", "", ErrTarget, ErrTarget},
		{"POST", "https://example.com/a/../xrpc//com.atproto.sync.requestCrawl", "", ErrTarget, ErrTarget},
		{"POST", "https://example.com/xrpc/com.atproto.repo.createRecord", "", "", ErrTarget}, {"GET", "https://example.com/?requestCrawl", "", "", ErrTarget},
	} {
		for i, want := range []string{c.open, c.closed, c.named, c.closed} {
			f.proxy = []*httptest.Server{open, closed, named, below}[i]
			before := len(f.dialed())
			resp, _, _ := f.do(t, c.method, c.url, nil, "")
			if got := resp.Header.Get("Egress-Error"); got != want || want != "" && len(f.dialed()) != before {
				t.Errorf("%s %s, proxy %d: %d %q, and not %q", c.method, c.url, i, resp.StatusCode, got, want)
			}
		}
	}
	f.proxy, where = closed, "/xrpc/com.atproto.sync.requestCrawl"
	if resp, body, _ := f.do(t, "GET", "https://example.com/start", map[string]string{"Egress-Redirects": "3"}, ""); resp.Header.Get("Egress-Error") != ErrRedirect {
		t.Errorf("by a redirect: %d %q", resp.StatusCode, body)
	}
}

func TestParseRule(t *testing.T) {
	for _, text := range []string{
		"", "GET", "https://example.com/", "GET https://example.com", "GET http://example.com/", "GET example.com/", "PUT https://example.com/", "* https://example.com/",
		"GET, HEAD https://example.com/", "GET https://EXAMPLE.com/", "GET https://example.com./", "GET https://example.com:443/", "GET https://a@example.com/", "GET https://*.example.com/",
		"GET https://localhost/", "GET https://example/", "GET https://a.test/", "GET https://example.com/?a", "GET https://example.com/../a", "GET https://example.com/%61", "GET  https://example.com/",
		"GET https://b\u00fccher.com/", "TXT", "TXT ", "TXT https://example.com/", "TXT,GET https://example.com/", "TXT example.com/", "GET https:///x",
	} {
		if r, err := ParseRule(text); err == nil {
			t.Errorf("%q is taken as %v", text, r)
		}
	}
	if r := rules(t, "GET,HEAD https://plc.directory/")[0]; r.Host != "plc.directory" || r.Path != "/" || len(r.Methods) != 2 {
		t.Error(r)
	}
}

// For what a stranger may have us ask: any public host, but none of those that have a rule, none that is only read, and not this home.
func TestAnybody(t *testing.T) {
	where := ""
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/start" {
			http.Redirect(w, r, where, http.StatusFound)
			return
		}
		io.WriteString(w, "reached")
	})
	for name, addresses := range map[string][]string{"sub.example.com": f.names["example.com"], "ours.zz": {"198.17.0.7"}, "both.zz": {f.names["example.com"][0], "198.17.0.7"}, "inside.zz": {"10.0.0.1"}, "plc.directory": f.names["example.com"], "a.plc.directory": f.names["example.com"]} {
		f.names[name] = addresses
	}
	old, home := f.proxy.Config.Handler.(*Proxy).cfg, netip.Addr{}
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, NoCrawl: true, ReadOnly: []string{"plc.directory"}, Home: func() netip.Addr { return home },
		Only: rules(t, "POST https://two.zz/xrpc/one", "POST https://relay.zz/xrpc/com.atproto.sync.requestCrawl", "TXT _atproto.alice.zz", "GET https://*/", "TXT _lexicon.*")}))
	defer f.proxy.Close()
	says := func(method, url, want string) {
		t.Helper()
		resp, body, err := f.do(t, method, url, map[string]string{"Egress-Redirects": "3"}, "")
		if err != nil || resp.Header.Get("Egress-Error") != want || want == "" && body != "reached" {
			t.Errorf("%s %s: %d %q %v", method, url, resp.StatusCode, body, err)
		}
	}
	// Nobody has said yet which address is this home's.
	says("GET", "https://example.com/client.json", ErrAddress)
	says("GET", "https://two.zz/client.json", ErrTarget)
	if n := len(f.dialed()); n != 0 {
		t.Errorf("%d connections", n)
	}
	home = netip.MustParseAddr("198.17.0.7")
	for _, url := range []string{"https://example.com/", "https://example.com/client.json?a=b", "https://example.com/a/../b", "https://example.com:443/x"} {
		says("GET", url, "")
	}
	before := len(f.dialed())
	for _, c := range [][3]string{
		{"POST", "https://example.com/client.json", ErrTarget}, {"DELETE", "https://example.com/x", ErrTarget}, {"GET", "http://example.com/", ErrTarget},
		{"GET", "https://two.zz/xrpc/one", ErrTarget}, {"GET", "https://TWO.zz./", ErrTarget}, {"GET", "https://plc.directory/did:plc:a", ErrTarget}, {"GET", "https://a.plc.directory/", ErrTarget},
		{"GET", "https://api.yubico.com/wsapi/2.0/verify?otp=x", ErrTarget}, {"GET", "https://API.yubico.com./", ErrTarget},
		{"GET", "https://1.2.3.4/", ErrTarget}, {"GET", "https://[2606:4700::1111]/", ErrTarget}, {"GET", "https://0x7f.1/", ErrTarget}, {"GET", "https://localhost/", ErrTarget}, {"GET", "https://a.test/", ErrTarget},
		{"GET", "https://example.com:8443/", ErrTarget}, {"GET", "https://a@example.com/", ErrTarget}, {"GET", "https://example.com../", ErrTarget},
		{"GET", "https://example.com/xrpc/com.atproto.sync.requestCrawl", ErrTarget}, {"GET", "https://example.com/xrpc/com.atproto.sync.requestCrawl?hostname=a.zz", ErrTarget}, {"GET", "https://example.com/a//com.atproto.sync.request%43rawl/", ErrTarget},
		{"GET", "https://ours.zz/", ErrAddress}, {"GET", "https://both.zz/", ErrAddress}, {"GET", "https://inside.zz/", ErrAddress},
	} {
		says(c[0], c[1], c[2])
	}
	if resp, _, _ := f.do(t, "HEAD", "https://example.com/client.json", nil, ""); resp.Header.Get("Egress-Error") != ErrTarget {
		t.Errorf("HEAD: %d", resp.StatusCode)
	}
	if n := len(f.dialed()); n != before {
		t.Errorf("dialed %v", f.dialed()[before:])
	}
	for to, want := range map[string]string{"https://sub.example.com/end": "", "https://two.zz/xrpc/one": ErrRedirect, "https://plc.directory/x": ErrRedirect, "https://example.com/xrpc/com.atproto.sync.requestCrawl": ErrRedirect, "https://ours.zz/": ErrAddress, "https://inside.zz/": ErrAddress, "http://example.com/": ErrRedirect, "https://example.com:8443/": ErrRedirect} {
		where = to
		says("GET", "https://example.com/start", want)
	}
	f.txt["_lexicon.app.zz."], f.txt["_lexicon.zz."] = []string{"did=did:plc:abc"}, []string{"x"}
	for name, want := range map[string]string{"_lexicon.app.zz": "", "_LEXICON.app.zz": "", "_lexicon.zz": ErrTarget, "_lexicon.": ErrTarget, "_lexicon": ErrTarget, "app.zz": ErrTarget, "_atproto.app.zz": ErrTarget, "a._lexicon.app.zz": ErrTarget, "_lexiconapp.zz": ErrTarget, "_lexicon.1.2.3.4": ErrTarget} {
		if resp, body, _ := f.do(t, "GET", "http://egress/dns/txt?name="+name, nil, ""); resp.Header.Get("Egress-Error") != want {
			t.Errorf("TXT of %s: %d %q", name, resp.StatusCode, body)
		}
	}
	for _, text := range []string{"POST https://*/", "GET,HEAD https://*/", "GET https://*/a", "GET https://*", "GET https://*.zz/", "GET,POST https://*/", "POST https://*/xrpc/", "GET https://*/xrpc/", "GET,POST https://*/xrpc", "GET,POST https://*/xrpc/a", "GET,HEAD,POST https://*/xrpc/", "GET https://a.*/", "GET *", "TXT *", "TXT *.zz", "TXT _.*", "TXT lexicon.*", "TXT _a._b.*", "TXT _lexicon.*.zz"} {
		if r, err := ParseRule(text); err == nil {
			t.Errorf("%q is taken as %v", text, r)
		}
	}
	// Without rules it's refused too, but all others can be asked before anybody knows it.
	f.proxy.Close()
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, Home: func() netip.Addr { return home }}))
	home = netip.Addr{}
	says("GET", "https://example.com/", "")
	home = netip.MustParseAddr("198.17.0.7")
	before = len(f.dialed())
	for _, name := range []string{"ours.zz", "both.zz", "inside.zz"} {
		says("GET", "https://"+name+"/", ErrAddress)
		says("POST", "https://"+name+"/", ErrAddress)
	}
	if n := len(f.dialed()); n != before {
		t.Errorf("without rules: dialed %v", f.dialed()[before:])
	}
	says("GET", "https://example.com/", "")
}

// One path that takes a query, as that is where the question is, and any host besides. Nobody gets from there to this host by a redirect.
func TestOnePathWithItsQuery(t *testing.T) {
	where := ""
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Host == "example.com" {
			http.Redirect(w, r, where, http.StatusFound)
			return
		}
		io.WriteString(w, "reached")
	})
	f.names["api.yubico.com"] = f.names["example.com"]
	old := f.proxy.Config.Handler.(*Proxy).cfg
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect,
		Only: rules(t, "GET https://api.yubico.com/wsapi/2.0/verify?", "GET https://*/", "GET,POST https://*/xrpc/")}))
	defer f.proxy.Close()
	const right = "https://api.yubico.com/wsapi/2.0/verify"
	says := func(method, url, want string) {
		t.Helper()
		if resp, _, err := f.do(t, method, url, map[string]string{"Egress-Redirects": "3"}, ""); err != nil || resp.Header.Get("Egress-Error") != want {
			t.Errorf("%s %s: %q %v", method, url, resp.Header.Get("Egress-Error"), err)
		}
	}
	for _, c := range [][2]string{{"GET", right}, {"GET", right + "?"}, {"POST", right + "?a=b"}, {"GET", right + "/?a=b"}, {"GET", right + "2?a=b"}, {"GET", right + "/x?a=b"}, {"GET", right + "%3Fa=b"}, {"GET", "https://api.yubico.com/wsapi/2.0/?a=b"},
		{"GET", "https://api.yubico.com/wsapi/2.0/x/../verify?a=b"}, {"GET", "https://api.yubico.com/"}, {"GET", "https://api.yubico.com/.well-known/did.json"}, {"GET", "https://api.yubico.com/xrpc/a"}, {"POST", "https://api.yubico.com/xrpc/a"}, {"GET", "https://a.api.yubico.com/"}} {
		says(c[0], c[1], ErrTarget)
	}
	if n := len(f.dialed()); n != 0 {
		t.Errorf("%d connections", n)
	}
	for _, where = range []string{right + "?a=b", "https://api.yubico.com/"} {
		says("GET", "https://example.com/", ErrRedirect)
	}
	// The stand-in has no certificate for this name, so it goes as far as that.
	before := len(f.dialed())
	says("GET", right+"?a=b&c=%2B", ErrTLS)
	if n := len(f.dialed()); n != before+1 {
		t.Errorf("%d connections", n-before)
	}
	for _, text := range []string{"GET https://a.zz/b??", "GET https://a.zz/b?c", "GET https://*/?", "GET,POST https://*/xrpc/?", "TXT a.zz?"} {
		if r, err := ParseRule(text); err == nil {
			t.Errorf("%q is taken as %v", text, r)
		}
	}
}

// What somebody who is signed in may have passed on to a service of their own choice: the methods of any public host, and nothing else there.
func TestAnyService(t *testing.T) {
	where := ""
	f := setup(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/xrpc/start" {
			http.Redirect(w, r, where, http.StatusTemporaryRedirect)
			return
		}
		io.WriteString(w, "reached")
	})
	for name, addresses := range map[string][]string{"chat.example.com": f.names["example.com"], "ours.zz": {"198.17.0.7"}, "inside.zz": {"10.0.0.1"}, "plc.directory": f.names["example.com"]} {
		f.names[name] = addresses
	}
	old := f.proxy.Config.Handler.(*Proxy).cfg
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, NoCrawl: true, Home: func() netip.Addr { return netip.MustParseAddr("198.17.0.7") },
		Only: rules(t, "GET,HEAD https://plc.directory/", "POST https://plc.directory/did:plc:*", "GET,POST https://two.zz/xrpc/", "GET,POST https://*/xrpc/")}))
	defer f.proxy.Close()
	says := func(method, url, want string) {
		t.Helper()
		resp, body, err := f.do(t, method, url, map[string]string{"Egress-Redirects": "3"}, "")
		if err != nil || resp.Header.Get("Egress-Error") != want || want == "" && body != "reached" {
			t.Errorf("%s %s: %d %q %v", method, url, resp.StatusCode, body, err)
		}
	}
	for _, c := range [][2]string{{"POST", "https://chat.example.com/xrpc/chat.bsky.convo.updateRead"}, {"GET", "https://chat.example.com/xrpc/chat.bsky.convo.listConvos?limit=1"}} {
		says(c[0], c[1], "")
	}
	before := len(f.dialed())
	for _, c := range [][3]string{
		{"GET", "https://chat.example.com/.well-known/did.json", ErrTarget}, {"GET", "https://chat.example.com/", ErrTarget}, {"POST", "https://chat.example.com/", ErrTarget}, {"POST", "https://chat.example.com/XRPC/a", ErrTarget}, {"POST", "https://chat.example.com/xrpc", ErrTarget},
		{"POST", "https://chat.example.com/xrpc/../admin", ErrTarget}, {"POST", "https://chat.example.com/xrpc/%2e%2e/admin", ErrTarget}, {"PUT", "https://chat.example.com/xrpc/a", ErrTarget}, {"DELETE", "https://chat.example.com/xrpc/a", ErrTarget},
		{"POST", "https://chat.example.com/xrpc/com.atproto.sync.requestCrawl", ErrTarget}, {"POST", "https://plc.directory/xrpc/a", ErrTarget}, {"POST", "https://chat.example.com:8443/xrpc/a", ErrTarget}, {"POST", "https://1.2.3.4/xrpc/a", ErrTarget},
		{"POST", "https://chat.example.com/did:plc:ewvi7nxzyoun6zhxrhs64oiz", ErrTarget}, {"POST", "https://ours.zz/xrpc/a", ErrAddress}, {"POST", "https://inside.zz/xrpc/a", ErrAddress},
	} {
		says(c[0], c[1], c[2])
	}
	if n := len(f.dialed()); n != before {
		t.Errorf("dialed %v", f.dialed()[before:])
	}
	for to, want := range map[string]string{"https://example.com/xrpc/end": "", "https://example.com/end": ErrRedirect, "https://two.zz/xrpc/end": ErrRedirect} {
		where = to
		says("GET", "https://chat.example.com/xrpc/start", want)
	}
}

// What the proxy says of itself.
func TestState(t *testing.T) {
	f := setup(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "{}") })
	f.names["plc.directory"] = f.names["example.com"]
	old, home := f.proxy.Config.Handler.(*Proxy).cfg, netip.Addr{}
	says := func(want string) {
		t.Helper()
		if resp, body, err := f.do(t, "GET", "http://egress/state", nil, ""); err != nil || resp.StatusCode != 200 || strings.TrimSpace(body) != want {
			t.Errorf("%d %s %v, and not %s", resp.StatusCode, body, err, want)
		}
	}
	says(`{"home":"not asked","mail":false,"mailsHour":0,"mailsDay":0,"mostHour":0,"mostDay":0,"writes":0,"mostWrites":0,"ledger":"none","underWay":0}`)
	f.proxy = httptest.NewServer(New(Config{Resolver: f.internet, Roots: old.Roots, Connect: f.connect, Home: func() netip.Addr { return home }, Mail: &MailServer{}, Mails: Mails{5, 9}, Writes: 7, Only: rules(t, "POST https://plc.directory/did:plc:*")}))
	defer f.proxy.Close()
	says(`{"home":"unknown","mail":true,"mailsHour":0,"mailsDay":0,"mostHour":5,"mostDay":9,"writes":0,"mostWrites":7,"ledger":"none","underWay":0}`)
	home = netip.MustParseAddr("198.17.0.7")
	f.do(t, "POST", "https://plc.directory/did:plc:ewvi7nxzyoun6zhxrhs64oiz", nil, "{}")
	says(`{"home":"known","mail":true,"mailsHour":0,"mailsDay":0,"mostHour":5,"mostDay":9,"writes":1,"mostWrites":7,"ledger":"none","underWay":0}`)
}
