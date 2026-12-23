package proxy

import (
	"net/http"
	"time"
)

// How much may go out of what nobody can take back. Whoever has taken over our server, or found a way to have it write again and again, should get only so far. So what was
// asked counts, also if nobody was there to hear it, and it counts for whoever starts after us (ledger.go).
const (
	ofWrites = "write"
	ofMails  = "mail"
)

// oneWrite takes one of an hour's writes to a directory, by a rule for one DID there (didPath), and says which it is.
func (p *Proxy) oneWrite(now time.Time) (int, error) {
	nth, wait, err := p.ledger.take(ofWrites, "", now, []bound{{p.cfg.Writes, time.Hour}})
	if err != nil {
		// Our server takes this one for a request that nobody got, and that is what it is. By ErrBusy it would try to end a DID that isn't there.
		return 0, fail(ErrTarget, "nothing is written to a directory: %w", err)
	}
	if nth == 0 {
		return 0, fail(ErrTarget, "NO MORE THAN %d WRITES TO A DIRECTORY GO OUT IN AN HOUR, and the next may in %s", p.cfg.Writes, wait)
	}
	return nth, nil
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
