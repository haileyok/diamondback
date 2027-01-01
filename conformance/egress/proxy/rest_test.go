package proxy

import (
	"math"
	"net/http"
	"net/http/httptest"
	"runtime/debug"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
)

// Once nobody has asked for a minute the collector stops, and whoever asks then starts it again.
func TestRest(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		var rests, ends atomic.Int32
		r := &resting{after: time.Minute, collect: func() func() { rests.Add(1); return func() { ends.Add(1) } }}
		r.next = http.HandlerFunc(func(_ http.ResponseWriter, request *http.Request) {
			if rests.Load() != ends.Load() {
				t.Error("a request is handled during a rest")
			}
			if request.URL.Path == "/long" {
				time.Sleep(time.Hour)
			}
		})
		ask := func(path string) { r.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest("GET", path, nil)) }
		expect := func(want int32) {
			t.Helper()
			synctest.Wait()
			if rests := rests.Load(); rests != want {
				t.Errorf("%d rests, and not %d", rests, want)
			}
		}
		// Each one puts it off.
		for range 10 {
			ask("/")
			time.Sleep(59 * time.Second)
			expect(0)
		}
		time.Sleep(2 * time.Second)
		expect(1)
		// Once, however long it is
		time.Sleep(24 * time.Hour)
		expect(1)
		// Not while anybody waits for an answer, though others have theirs
		var all sync.WaitGroup
		all.Go(func() { ask("/long") })
		time.Sleep(time.Second)
		ask("/")
		time.Sleep(30 * time.Minute)
		expect(1)
		all.Wait()
		time.Sleep(time.Minute + time.Second)
		expect(2)
		if ends := ends.Load(); ends != 1 {
			t.Errorf("%d ends", ends)
		}
	})
}

// What was set before counts again afterwards.
func TestCollect(t *testing.T) {
	percent := debug.SetGCPercent(70)
	limit := debug.SetMemoryLimit(1 << 30)
	defer func() { debug.SetGCPercent(percent); debug.SetMemoryLimit(limit) }()
	again := collect()
	if now := debug.SetMemoryLimit(-1); now != restMemory {
		t.Errorf("at rest the limit is %d", now)
	}
	if now := debug.SetGCPercent(-1); now != -1 {
		t.Errorf("at rest it collects at %d%%", now)
	}
	again()
	if now := debug.SetMemoryLimit(-1); now != 1<<30 {
		t.Errorf("afterwards the limit is %d", now)
	}
	if now := debug.SetGCPercent(70); now != 70 {
		t.Errorf("afterwards it collects at %d%%", now)
	}
	// A limit that is lower than ours stays.
	debug.SetMemoryLimit(1 << 20)
	again = collect()
	if now := debug.SetMemoryLimit(-1); now != 1<<20 {
		t.Errorf("a lower limit became %d", now)
	}
	again()
	debug.SetMemoryLimit(math.MaxInt64)
}
