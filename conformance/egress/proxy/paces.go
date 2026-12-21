package proxy

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"net/http"
	"regexp"
	"slices"
	"strings"
	"sync"
	"time"
)

// Pace is how often a host is asked by whom our server asks on behalf of others.
//
// An AppView answers whoever is signed in at our server, and all that it sees is one address: that of the home where this runs. If it finds that too much
// and blocks the address, everybody there is without it, and not only our server. It publishes no number. So a host whose rule is for all of /xrpc/ gets only
// so many questions in five minutes, from all accounts together and from each. Our server has limits for each visitor's address, but one account can come
// from many.
//
// The last of them are kept for those who have asked little, so that a few who ask for a lot don't shut out whoever just opens the app.
//
// And a relay is asked to come only so often in an hour. Our server asks far less, but whoever has taken it over may not.
type Pace struct {
	All      int // default 1500
	Each     int // default 600, so that one account isn't what all others wait for
	Nameless int // default 200, for all questions without a token together: whoever is signed in can cause them, and nobody sees here who it was
	Kept     int // default 300: that many of All are for accounts that have asked less than Few times
	Few      int // default 60
	Crawl    int // default 10
}

const (
	paceWindow  = 5 * time.Minute
	crawlWindow = time.Hour
	allMethods  = "/xrpc/"
	askToCome   = "/xrpc/com.atproto.sync.requestCrawl"
	// In the place of an account, when a question has no token, as when a handle is looked up for somebody.
	noName = "no name"
)

func (p Pace) orDefault() Pace {
	or := func(n, usual int) int {
		if n <= 0 {
			return usual
		}
		return n
	}
	return Pace{or(p.All, 1500), or(p.Each, 600), or(p.Nameless, 200), or(p.Kept, 300), or(p.Few, 60), or(p.Crawl, 10)}
}

type question struct {
	at time.Time
	by string
}

// paced is one host. There are only those that a rule names.
type paced struct {
	when []question // the oldest first, and never more than may go out
	// When the log had a refusal last, for all together and for each account. There are few of those: each has had its whole share.
	told map[string]time.Time
	// What the log hasn't said yet.
	sent, refused, many int
}

type paces struct {
	mu    sync.Mutex
	hosts map[string]*paced
}

// bounds are those of one host, for whoever asks.
type bounds struct {
	all, each, kept, few int
	window               time.Duration
}

// pacedBy: how often this request's host is asked for that account, and whether it is bounded at all. It has passed checkRules.
func (p *Proxy) pacedBy(host, path, by string) (bounds, bool) {
	has := func(path string) bool {
		return slices.ContainsFunc(p.cfg.Only, func(r Rule) bool { return r.Host == host && r.Path == path })
	}
	pace := p.cfg.Pace
	switch {
	case has(allMethods):
		return bounds{pace.All, pace.share(by), pace.Kept, pace.Few, paceWindow}, true
	case path == askToCome && has(askToCome):
		return bounds{pace.Crawl, pace.Crawl, 0, 0, crawlWindow}, true
	}
	return bounds{}, false
}

func (p Pace) share(by string) int {
	if by == noName {
		return p.Nameless
	}
	return p.Each
}

// What the log can show as one word.
var someDID = regexp.MustCompile(`^did:[A-Za-z0-9._:%-]{1,300}$`)

// accountOf is whom our server's token for an AppView is for. Nobody has checked it here: a server that lies about it still gets no more than for all together.
func accountOf(h http.Header) string {
	token, _ := strings.CutPrefix(h.Get("Authorization"), "Bearer ")
	parts := strings.Split(token, ".")
	if len(parts) != 3 {
		return noName
	}
	var claims struct {
		Issuer string `json:"iss"`
	}
	text, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil || json.Unmarshal(text, &claims) != nil || !someDID.MatchString(claims.Issuer) {
		return noName
	}
	return claims.Issuer
}

// tooOften counts this request, or says that it can't go out, and in how long the next can.
func (p *Proxy) tooOften(r *http.Request, now time.Time) (wait time.Duration, is bool) {
	host, by := plain(r.URL.Hostname()), accountOf(r.Header)
	most, has := p.pacedBy(host, r.URL.EscapedPath(), by)
	if !has {
		return 0, false
	}
	p.paces.mu.Lock()
	defer p.paces.mu.Unlock()
	if p.paces.hosts == nil {
		p.paces.hosts = map[string]*paced{}
	}
	one := p.paces.hosts[host]
	if one == nil {
		one = &paced{told: map[string]time.Time{}}
		p.paces.hosts[host] = one
	}
	one.when = slices.DeleteFunc(one.when, func(q question) bool { return now.Sub(q.at) >= most.window })
	theirs, first := 0, 0
	for i, q := range one.when {
		if q.by == by {
			if theirs == 0 {
				first = i
			}
			theirs++
		}
	}
	number, whose := most.each, by
	switch open := most.all - most.kept; {
	case len(one.when) >= most.all:
		number, whose, first = most.all, "all together", 0
	case theirs >= most.each:
	case len(one.when) >= open && theirs >= most.few:
		number, whose, first = open, fmt.Sprintf("those who have asked %d times or more", most.few), len(one.when)-open
	default:
		one.when = append(one.when, question{now, by})
		one.sent++
		return 0, false
	}
	one.refused++
	wait = one.when[first].at.Add(most.window).Sub(now)
	// Whoever goes on asking doesn't fill the log.
	if last, ok := one.told[whose]; !ok || now.Sub(last) >= time.Minute {
		one.told[whose] = now
		p.say("%s: NO MORE THAN %d QUESTIONS GO THERE IN %d MINUTES FOR %s, and the next may in %s at the earliest", host, number, int(most.window.Minutes()), whose, wait.Round(time.Second))
	}
	return wait, true
}

// tooMany answers like the AppView itself would, as our server passes that on, and an app can show it. An Egress-Error would be a host that can't be reached.
func tooMany(w http.ResponseWriter, wait time.Duration) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Retry-After", fmt.Sprint(int(wait/time.Second)+1))
	w.WriteHeader(http.StatusTooManyRequests)
	io.WriteString(w, `{"error":"RateLimitExceeded","message":"This server asks for no more just now. Try again in some minutes"}`)
}

// answered counts what such a host says that it is too much.
func (p *Proxy) answered(host string, status int) {
	if status != http.StatusTooManyRequests && status != http.StatusForbidden {
		return
	}
	p.paces.mu.Lock()
	defer p.paces.mu.Unlock()
	if one := p.paces.hosts[plain(host)]; one != nil {
		one.many++
	}
}

// TellPaces has the log say what was asked since the last time, if anything was. Whoever runs this asks for it now and then. It names an account only if that has
// had half of its share: when somebody uses the app is nobody's business.
func (p *Proxy) TellPaces(now time.Time) {
	p.paces.mu.Lock()
	defer p.paces.mu.Unlock()
	for _, host := range slices.Sorted(maps.Keys(p.paces.hosts)) {
		one := p.paces.hosts[host]
		if one.sent+one.refused == 0 {
			continue
		}
		accounts, most := map[string]int{}, noName
		for _, q := range one.when {
			if now.Sub(q.at) < paceWindow {
				accounts[q.by]++
			}
		}
		for by, n := range accounts {
			if n > accounts[most] {
				most = by
			}
		}
		whose := fmt.Sprintf("nobody had more than %d", accounts[most])
		if accounts[most]*2 >= p.cfg.Pace.share(most) {
			whose = fmt.Sprintf("most were for %s: %d", most, accounts[most])
		}
		p.say("%s: %d questions since the last such line, %d refused here, %d answered with 429 or 403. In the last five minutes %s", host, one.sent, one.refused, one.many, whose)
		one.sent, one.refused, one.many = 0, 0, 0
	}
}
