package main

import (
	"container/heap"
	"io"
	"sync"
	"time"
)

// share lets all connections together send so many bytes a second, and shares them out evenly.
//
// Whatever goes to cloudflared faster than the uplink takes it waits in buffers behind it, where nobody can change the order any more:
// several megabytes in the host's socket and the router. So behind eight downloads a small answer waited for almost two seconds. If the door sends
// a little slower than the uplink those stay empty, and what waits, waits here, where the one who has had the least comes first.
type share struct {
	rate  float64 // bytes a second
	mu    sync.Mutex
	clock float64 // how far the flows are, each counted in its own bytes: where the piece ends that was let go last
	turns turns
	busy  bool
	free  time.Time // when what was let go has left, at this rate
}

// flow is what goes one way in one connection.
type flow struct{ end float64 }

type turn struct {
	end   float64
	order int
	size  int
	now   chan struct{}
}

// chunk is how much goes at a time. A small answer waits for one of them at most.
const chunk = 16 << 10

const late = 20 * time.Millisecond

// wait returns when these bytes may go.
func (s *share) wait(f *flow, size int) {
	s.mu.Lock()
	// The piece that would end first goes first. Who was quiet gets a start of one piece and no more, so a small answer comes before all
	// downloads, however many they are, and whoever goes on sending soon has no more than the others.
	f.end = max(f.end, s.clock-chunk) + float64(size)
	mine := turn{f.end, 0, size, make(chan struct{})}
	heap.Push(&s.turns, &mine)
	if !s.busy {
		s.busy = true
		go s.run()
	}
	s.mu.Unlock()
	<-mine.now
}

func (s *share) run() {
	for {
		s.mu.Lock()
		now := time.Now()
		// On a busy machine a sleep lasts longer than it should. What wasn't sent then may follow at once, but no more than late's worth.
		if ahead := s.free.Sub(now); ahead > 2*time.Millisecond {
			s.mu.Unlock()
			time.Sleep(ahead)
			continue
		}
		if s.turns.Len() == 0 {
			s.busy = false
			s.mu.Unlock()
			return
		}
		next := heap.Pop(&s.turns).(*turn)
		s.clock = max(s.clock, next.end)
		if s.free.Before(now.Add(-late)) {
			s.free = now.Add(-late)
		}
		s.free = s.free.Add(time.Duration(float64(next.size) / s.rate * float64(time.Second)))
		s.mu.Unlock()
		close(next.now)
	}
}

// writer is a connection that waits for its turn before it sends.
type writer struct {
	io.Writer
	share *share
	flow  flow
}

func (w *writer) Write(p []byte) (sent int, err error) {
	for sent < len(p) && err == nil {
		part := p[sent:min(len(p), sent+chunk)]
		w.share.wait(&w.flow, len(part))
		var n int
		n, err = w.Writer.Write(part)
		sent += n
	}
	return sent, err
}

type turns struct {
	list  []*turn
	count int
}

func (t turns) Len() int { return len(t.list) }
func (t turns) Less(i, j int) bool {
	if t.list[i].end != t.list[j].end {
		return t.list[i].end < t.list[j].end
	}
	return t.list[i].order < t.list[j].order
}
func (t turns) Swap(i, j int) { t.list[i], t.list[j] = t.list[j], t.list[i] }
func (t *turns) Push(one any) {
	t.count++
	one.(*turn).order = t.count
	t.list = append(t.list, one.(*turn))
}
func (t *turns) Pop() any {
	last := t.list[len(t.list)-1]
	t.list = t.list[:len(t.list)-1]
	return last
}
