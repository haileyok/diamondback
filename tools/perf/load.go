package main

import (
	"fmt"
	"log"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// What does it cost that an answer waits until everything submitted before it is on disk?
//
// Eight clients write as fast as they can, each to an account of its own, a record and then the deletion of an older one, so that nothing grows. Beside them others
// ask for something that needs no write. Windows with the writers alone, the askers alone and both take turns. The askers' part of the CPU time in a
// window with both is what is left after the writes, each at the price that it had with the writers alone. One asker is few beside eight writers, so
// that part is only certain with many of them; one asker shows how long an answer takes.

const (
	writers = 8
	window  = 2 * time.Second
	behind  = 50 // how many records a writer leaves
)

type Window struct {
	Server  string  `json:"server"`
	Ask     string  `json:"ask"`
	Beside  int     `json:"beside"` // how many askers the other windows of its turn have
	Askers  int     `json:"askers"`
	Writers int     `json:"writers"`
	Round   int     `json:"round"`
	Seconds float64 `json:"seconds"`
	CPU     float64 `json:"cpu_us"` // of all
	Asked   int64   `json:"asked"`
	Written int64   `json:"written"`
	Half    float64 `json:"ask_p50_us"`
	Most    float64 `json:"ask_p99_us"`
	Write   float64 `json:"write_p50_us"`
}

type clients struct {
	stop  atomic.Bool
	count atomic.Int64
	wait  sync.WaitGroup
	lock  sync.Mutex
	times []time.Duration
	err   error
}

// start lets so many clients send one after the other. One call of `send` is `each` requests.
func (c *clients) start(count int, each int64, send func(client, i int) error) {
	for client := range count {
		c.wait.Go(func() {
			var times []time.Duration
			var err error
			for i := 0; !c.stop.Load() && err == nil; i++ {
				start := time.Now()
				err = send(client, i)
				times = append(times, time.Since(start)/time.Duration(each))
				c.count.Add(each)
			}
			c.lock.Lock()
			defer c.lock.Unlock()
			c.times = append(c.times, times...)
			if err != nil {
				c.err = err
			}
		})
	}
}

func (c *clients) part(percent int) float64 {
	if len(c.times) == 0 {
		return 0
	}
	slices.Sort(c.times)
	return float64(c.times[len(c.times)*percent/100].Nanoseconds()) / 1000
}

func (w *World) load(servers []*Server, rounds int, report *Report) error {
	type ask struct {
		name string
		send func(s *Server) error
	}
	asks := []ask{
		{"getLatestCommit", func(s *Server) error {
			var out struct{ CID, Rev string }
			_, err := s.get("/xrpc/com.atproto.sync.getLatestCommit?did="+s.accounts["big"].DID, &out)
			if err == nil && out.CID == "" {
				err = fmt.Errorf("getLatestCommit answered %+v", out)
			}
			return err
		}},
		{"refused putRecord", func(s *Server) error {
			a := s.accounts["writer"]
			body := fmt.Sprintf(`{"repo":%q,"collection":%q,"rkey":%q,"swapRecord":%q,"record":{"$type":%q,"text":"no","createdAt":"2026-01-01T00:00:00Z"}}`,
				a.DID, posts, key(3), w.cids["4 0"], posts)
			status, answer, err := s.send("POST", "/xrpc/com.atproto.repo.putRecord", a.Access, "application/json", []byte(body))
			if err == nil && (status != 400 || !strings.Contains(string(answer), "InvalidSwap")) {
				err = fmt.Errorf("putRecord with another record's CID: %d %.200s", status, answer)
			}
			return err
		}},
		// Needs no wait, so whatever it costs more under load isn't the waiting.
		{"getRecord", func(s *Server) error {
			_, err := w.read(s, s.accounts["big"], 5)
			return err
		}},
	}
	for round := 0; round <= rounds; round++ {
		for _, s := range servers {
			for _, ask := range asks {
				for _, askers := range []int{1, 64} {
					for _, busy := range [][2]int{{askers, 0}, {0, writers}, {askers, writers}} {
						one := Window{Server: s.Name, Ask: ask.name, Beside: askers, Askers: busy[0], Writers: busy[1], Round: round}
						if err := w.window(s, &one, ask.send); err != nil {
							return fmt.Errorf("%s, %s, %d askers and %d writers: %w", s.Name, ask.name, busy[0], busy[1], err)
						}
						if round > 0 {
							report.Load = append(report.Load, one)
						}
					}
				}
			}
		}
		log.Printf("round %d of %d", round, rounds)
	}
	return nil
}

func (w *World) window(s *Server, one *Window, send func(*Server) error) error {
	s.settle()
	s.pin()
	var writing, asking clients
	// Each writer creates a record that there never was and deletes the one from a while ago. It mustn't be the same record each time: see toggle.go.
	writing.start(one.Writers, 2, func(client, i int) error {
		a := s.accounts[fmt.Sprintf("crowd%d", client)]
		for _, method := range []string{"com.atproto.repo.createRecord", "com.atproto.repo.deleteRecord"} {
			n := fresh(0, a.made)
			body := object{"repo": a.DID, "collection": posts}
			if method == "com.atproto.repo.createRecord" {
				body["record"] = post(n, 0)
				a.made++
			} else {
				n -= behind
				if n < fresh(0, 0) {
					return nil
				}
			}
			body["rkey"] = key(n)
			var out written
			if _, err := s.post(method, a.Access, body, &out); err != nil {
				return err
			}
			if out.Commit.Rev == "" {
				return fmt.Errorf("%s answered %+v", method, out)
			}
		}
		return nil
	})
	asking.start(one.Askers, 1, func(client, i int) error { return send(s) })
	time.Sleep(200 * time.Millisecond)
	cpu, asked, wrote, start := s.cpu(), asking.count.Load(), writing.count.Load(), time.Now()
	time.Sleep(window)
	one.CPU = float64((s.cpu() - cpu).Nanoseconds()) / 1000
	one.Asked, one.Written, one.Seconds = asking.count.Load()-asked, writing.count.Load()-wrote, time.Since(start).Seconds()
	asking.stop.Store(true)
	asking.wait.Wait()
	writing.stop.Store(true)
	writing.wait.Wait()
	one.Half, one.Most, one.Write = asking.part(50), asking.part(99), writing.part(50)
	if asking.err != nil {
		return asking.err
	}
	return writing.err
}
