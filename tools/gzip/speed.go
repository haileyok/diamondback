// CPU time per answer of klauspost/compress as cocoon's server/compress.go uses it: a pooled writer at BestSpeed. Go's
// collector is off, so what it costs there isn't counted. See speed.sh.
//
//	speed FOLDER ROUNDS warm|cold
package main

import (
	"bytes"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"strconv"
	"sync"
	"syscall"
	"unsafe"

	"github.com/klauspost/compress/gzip"
)

// now is this thread's CPU time in ns.
func now() int64 {
	var t syscall.Timespec
	syscall.RawSyscall(syscall.SYS_CLOCK_GETTIME, 3, uintptr(unsafe.Pointer(&t)), 0)
	return t.Nano()
}

var writers = sync.Pool{New: func() any {
	w, _ := gzip.NewWriterLevel(nil, gzip.BestSpeed)
	return w
}}

func main() {
	runtime.LockOSThread()
	debug.SetGCPercent(-1)
	rounds, _ := strconv.Atoi(os.Args[2])
	var other []byte
	if os.Args[3] == "cold" {
		other = make([]byte, 8<<20)
	}
	clock := int64(math.MaxInt64)
	for range 10000 {
		start := now()
		clock = min(clock, now()-start)
	}
	kinds, _ := filepath.Glob(os.Args[1] + "/*")
	for _, kind := range kinds {
		paths, _ := filepath.Glob(kind + "/*")
		total, size, nanos := 0, 0, int64(0)
		files := make([][]byte, len(paths))
		least := make([]int64, len(paths))
		for i, path := range paths {
			files[i], _ = os.ReadFile(path)
			total += len(files[i])
			least[i] = math.MaxInt64
		}
		var out bytes.Buffer
		out.Grow(1 << 20)
		for round := range rounds {
			for i, data := range files {
				// What a server does between two answers puts its own things into the caches.
				for at := 0; at < len(other); at += 64 {
					other[at] ^= 1
				}
				out.Reset()
				start := now()
				w := writers.Get().(*gzip.Writer)
				w.Reset(&out)
				w.Write(data)
				w.Close()
				w.Reset(nil)
				writers.Put(w)
				least[i] = min(least[i], now()-start-clock)
				if round == 0 {
					size += out.Len()
				}
			}
		}
		for _, n := range least {
			nanos += n
		}
		fmt.Println(filepath.Base(kind), "cocoon", total/len(files), nanos/int64(len(files)), size)
	}
}
