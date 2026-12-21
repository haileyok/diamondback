package proxy

import (
	"net/http"
	"slices"
	"sync"
	"time"
)

// writes count what goes out by a rule for one DID in a directory (didPath). Nothing of it can be taken back, so whoever has taken over our server, or found a
// way to have it write again and again, should get only so far. It counts what was asked, also if nobody was there to hear it.
type writes struct {
	mu   sync.Mutex
	when []time.Time // within the last hour, the oldest first. There are never more than may go out
}

// one takes one of an hour's writes, and says which it is.
func (w *writes) one(now time.Time, most int) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.when = slices.DeleteFunc(w.when, func(at time.Time) bool { return now.Sub(at) >= time.Hour })
	if len(w.when) >= most {
		// Our server takes this one for a request that nobody got, and that is what it is. By ErrBusy it would try to end a DID that isn't there.
		return 0, fail(ErrTarget, "NO MORE THAN %d WRITES TO A DIRECTORY GO OUT IN AN HOUR, and the next may in %s", most, w.when[0].Add(time.Hour).Sub(now).Round(time.Second))
	}
	w.when = append(w.when, now)
	return len(w.when), nil
}

// wrote says in the log what became of a write that went out. A status of 0 is no answer at all.
func (p *Proxy) wrote(r *http.Request, status int, code string) {
	did := p.written(r.Method, r.URL)
	switch {
	case did == "":
	case status != 0:
		p.say("%s: %s answers %d", did, r.URL.Hostname(), status)
	case code == ErrName, code == ErrDNS, code == ErrAddress, code == ErrConnect:
		p.say("%s: %s hasn't got it: %s", did, r.URL.Hostname(), code)
	default:
		p.say("%s: %s doesn't answer, and may have written it: %s", did, r.URL.Hostname(), code)
	}
}
