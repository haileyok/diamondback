package proxy

import (
	"net/http"
	"runtime/debug"
	"sync"
	"time"
)

// Go collects garbage every two minutes, also if there is none. On a server that nobody uses at night that was most of what this program did, and more than its
// neighbour did in all. So once nobody has asked for anything for a minute it collects once more, gives the memory back, and then not again until somebody asks.
const (
	restAfter = time.Minute
	// What little is made meanwhile, such as by a connection that ends, can't grow beyond this: then Go collects all the same.
	restMemory = 64 << 20
)

// Resting is a handler for a program that does nothing else, as the garbage is that of the whole process.
func Resting(h http.Handler) http.Handler {
	return &resting{next: h, after: restAfter, collect: collect}
}

// collect does it once more and then turns it off, and gives what puts it back as it was.
func collect() (again func()) {
	debug.FreeOSMemory()
	limit := debug.SetMemoryLimit(-1)
	debug.SetMemoryLimit(min(limit, restMemory))
	percent := debug.SetGCPercent(-1)
	return func() {
		debug.SetGCPercent(percent)
		debug.SetMemoryLimit(limit)
	}
}

type resting struct {
	next    http.Handler
	after   time.Duration
	collect func() func()

	mu    sync.Mutex
	under int         // requests under way
	timer *time.Timer // runs if there are none, until the rest begins
	again func()      // ends the rest, if there is one
}

func (r *resting) ServeHTTP(w http.ResponseWriter, request *http.Request) {
	r.begin()
	defer r.end()
	r.next.ServeHTTP(w, request)
}

func (r *resting) begin() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.under++
	if r.timer != nil {
		r.timer.Stop()
	}
	if r.again != nil {
		r.again()
		r.again = nil
	}
}

func (r *resting) end() {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.under--; r.under > 0 {
		return
	}
	if r.timer == nil {
		r.timer = time.AfterFunc(r.after, r.rest)
	} else {
		r.timer.Reset(r.after)
	}
}

func (r *resting) rest() {
	r.mu.Lock()
	defer r.mu.Unlock()
	// Somebody may have come just when the time was up.
	if r.under == 0 && r.again == nil {
		r.again = r.collect()
	}
}
