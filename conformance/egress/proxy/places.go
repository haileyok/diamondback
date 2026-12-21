package proxy

import (
	"slices"
	"sync"
)

// Places are how many requests may be under way at once, each until its answer has
// been passed on whole, or its caller has gone. Beyond that it is a 503 with ErrBusy,
// and nobody is asked: this program shares the memory that all of them take, and who
// uses it up ends it for all. The numbers are above what our server has under way at
// most (crates/server/src/shares.rt: 640 that it passes on, and 352 questions of its
// own), so whoever meets them has gone past the server's own.
//
// What a stranger may cause can't take the room of the hosts that have a rule of their
// own, nor can one of those take that of the others: Anybody and Host together are
// less than All.
type Places struct {
	All     int // Default 1500
	Anybody int // for what only a rule for any host lets out. Default 400
	Host    int // for each host that a rule names. Default 700
}

func (p Places) orDefault() Places {
	for _, one := range []struct {
		n   *int
		def int
	}{{&p.All, 1500}, {&p.Anybody, 400}, {&p.Host, 700}} {
		if *one.n <= 0 {
			*one.n = one.def
		}
	}
	return p
}

// rooms say how many are under way.
type rooms struct {
	most Places

	mu      sync.Mutex
	all     int
	anybody int
	hosts   map[string]int // only names that a rule has, so there are few
}

// enter takes a place for a request to this host, or for its TXT records. The caller has
// asked checkTarget or mayAskFor before. A redirect goes on in the place that it has.
func (p *Proxy) enter(host string) (leave func(), err error) {
	host = plain(host)
	if len(p.cfg.Only) == 0 {
		return p.rooms.enter("", false)
	}
	if slices.ContainsFunc(p.cfg.Only, func(r Rule) bool { return r.Host == host }) {
		return p.rooms.enter(host, false)
	}
	return p.rooms.enter("", true)
}

func (r *rooms) enter(host string, isAnybody bool) (leave func(), err error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	switch {
	case isAnybody && r.anybody >= r.most.Anybody:
		return nil, fail(ErrBusy, "%d requests to hosts that anybody may name are under way", r.anybody)
	case host != "" && r.hosts[host] >= r.most.Host:
		return nil, fail(ErrBusy, "%d requests to this host are under way", r.hosts[host])
	case r.all >= r.most.All:
		return nil, fail(ErrBusy, "%d requests are under way", r.all)
	}
	r.count(host, isAnybody, 1)
	return func() {
		r.mu.Lock()
		defer r.mu.Unlock()
		r.count(host, isAnybody, -1)
	}, nil
}

func (r *rooms) count(host string, isAnybody bool, one int) {
	r.all += one
	if isAnybody {
		r.anybody += one
	}
	if host != "" {
		if r.hosts == nil {
			r.hosts = map[string]int{}
		}
		r.hosts[host] += one
	}
}
