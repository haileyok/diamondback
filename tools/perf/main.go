// Command perf measures the CPU time that PDSes take for each request.
//
//	perf -core 5 -rounds 7 -out raw.json NAME=URL=HOSTNAME=PID...
//
// It sends the same requests to each server and checks the answers: a record has the same key and the same bytes everywhere, so its CID has to
// be the same too. All servers are put on one core, and only one of them is asked at a time. What a request costs is how far the clock of the
// server's process went (user and system time of all its threads), divided by the requests that were answered.
//
// run.sh starts the servers and this. table.py makes the table from its output.
package main

import (
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"log"
	"math/rand/v2"
	"net/http"
	"os"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// A Sample is one round of one kind of request at one server.
type Sample struct {
	Server   string  `json:"server"`
	Kind     string  `json:"kind"`
	Round    int     `json:"round"` // from 1; those before only warm up
	Requests int     `json:"requests"`
	CPU      float64 `json:"cpu_us"`    // for each request
	Side     float64 `json:"side_us"`   // the same of the processes beside the server
	User     int64   `json:"user_ms"`   // in all, in steps of 10 ms
	System   int64   `json:"system_ms"` // likewise
	Wall     float64 `json:"wall_us"`   // for each request, and mostly the machine's load
	Bytes    int64   `json:"bytes"`     // of the answers' bodies, for each request
	From     int64   `json:"from_ns"`   // CLOCK_MONOTONIC, for profile.py
	Until    int64   `json:"until_ns"`
}

type Report struct {
	Date    string             `json:"date"`
	Rounds  int                `json:"rounds"`
	Samples []Sample           `json:"samples"`
	Load    []Window           `json:"load"`
	Idle    map[string]float64 `json:"idle_us_per_s"`
	Memory  map[string]int64   `json:"resident_kb"`
	Whole   map[string]float64 `json:"whole_cpu_s"`
	Machine []float64          `json:"machine_load"` // how many threads of the whole machine want to run, at the end of each round
}

func main() {
	log.SetFlags(log.Ltime)
	core := flag.Int("core", 5, "the core that all servers run on")
	rounds := flag.Int("rounds", 7, "how often everything is measured")
	warm := flag.Int("warm", 3, "how many rounds come before that and don't count: node compiles what it runs often")
	load := flag.Bool("load", false, "measure instead what waiting for the disk costs, see load.go")
	out := flag.String("out", "raw.json", "file for the samples")
	only := flag.String("only", "", "kinds to measure, separated by semicolons")
	skip := flag.String("skip", "", "servers to leave alone, separated by commas")
	seed := flag.Uint64("seed", 1, "for the order")
	small := flag.Bool("small", false, "a tenth of the records and requests, to try it out")
	get := flag.String("get", "", "only ask for this address, for run.sh to see that a server is up")
	divide := flag.Int("divide", 0, "like -small, with so many times fewer requests")
	flag.StringVar(&steps, "steps", "", "count instructions instead, with sampler/steps.c, whose OUT this is")
	hold := flag.String("connections", "", "only say how much memory so many open connections take, such as 1000,10000, see hold.go")
	fill := flag.Int("fill", 0, "only give an account so many records, see hold.go")
	toggle := flag.Int("toggle", 0, "do only so many writes to one account, see toggle.go")
	spread := flag.String("spread", "", "ask with so many clients at once, such as 1,8,64, on a server that has all of -cores, see spread.go")
	cores := flag.String("cores", "0-3", "for -spread")
	seconds := flag.Int("seconds", 3, "for -spread: how long each lasts")
	flag.Parse()
	if *get != "" {
		res, err := http.Get(*get)
		if err != nil || res.StatusCode != 200 {
			os.Exit(1)
		}
		return
	}

	var servers []*Server
	for _, words := range flag.Args() {
		s, err := newServer(words, *core)
		if err != nil {
			log.Fatal(err)
		}
		if !slices.Contains(strings.Split(*skip, ","), s.Name) {
			servers = append(servers, s)
		}
	}
	if len(servers) == 0 {
		log.Fatal("no servers: NAME=URL=HOSTNAME=PID[,PID...]")
	}
	w := newWorld(*small || *divide > 0)
	if *divide > 0 {
		w.divide = *divide
	}
	// "big" is there for other kinds too. The reference takes some minutes for each of the others, so they are only made if someone asks for them.
	for i, repo := range repos {
		isAsked := *only == "" || slices.Contains(strings.Split(*only, ";"), repo.export()) || slices.Contains(strings.Split(*only, ";"), repo.afterWrite())
		if i == 0 || isAsked && !*load && *toggle == 0 {
			w.repos = append(w.repos, repo)
		}
	}
	for _, s := range servers {
		start := time.Now()
		if err := w.prepare(s); err != nil {
			log.Fatalf("%s: %v", s.Name, err)
		}
		log.Printf("%s has its accounts and records, in %.1f s", s.Name, time.Since(start).Seconds())
	}

	if *hold != "" || *fill > 0 {
		for _, s := range servers {
			if *hold != "" {
				if err := s.connections(*hold); err != nil {
					log.Fatalf("%s: %v", s.Name, err)
				}
			}
			if *fill > 0 {
				if err := w.fill(s, *fill); err != nil {
					log.Fatalf("%s: %v", s.Name, err)
				}
			}
		}
		return
	}

	if *spread != "" {
		counts, err1 := numbers(*spread)
		all, err2 := numbers(*cores)
		if err := errors.Join(err1, err2); err != nil {
			log.Fatal(err)
		}
		for _, s := range servers {
			if err := w.spread(s, counts, all, *only, *seconds, *rounds); err != nil {
				log.Fatalf("%s: %v", s.Name, err)
			}
		}
		return
	}

	if *toggle > 0 {
		for _, s := range servers {
			if err := w.toggle(s, *toggle); err != nil {
				log.Fatalf("%s: %v", s.Name, err)
			}
		}
		return
	}

	random := rand.New(rand.NewPCG(*seed, 0))
	report := Report{Date: time.Now().UTC().Format(time.RFC3339), Rounds: *rounds, Idle: map[string]float64{}, Memory: map[string]int64{}, Whole: map[string]float64{}}
	groups := w.groups()
	if *load {
		groups = nil
		if err := w.load(servers, *rounds, &report); err != nil {
			log.Fatal(err)
		}
	}
	if *only != "" {
		for _, name := range strings.Split(*only, ";") {
			if !slices.ContainsFunc(groups, func(group []Kind) bool {
				return slices.ContainsFunc(group, func(k Kind) bool { return k.name == name })
			}) {
				log.Fatalf("there is no kind %q", name)
			}
		}
	}
	isAsked := func(k Kind) bool { return *only == "" || slices.Contains(strings.Split(*only, ";"), k.name) }
	for round := 1 - *warm; round <= *rounds; round++ {
		random.Shuffle(len(groups), func(i, j int) { groups[i], groups[j] = groups[j], groups[i] })
		for _, group := range groups {
			random.Shuffle(len(servers), func(i, j int) { servers[i], servers[j] = servers[j], servers[i] })
			for _, s := range servers {
				for _, k := range group {
					if !isAsked(k) && !(k.isNeeded && slices.ContainsFunc(group, isAsked)) {
						continue
					}
					if s.lacks[k.name] {
						continue
					}
					sample, err := measure(s, k, round)
					if err != nil && strings.Contains(err.Error(), "MethodNotImplemented") {
						log.Printf("%s has no %s", s.Name, k.name)
						s.lacks[k.name] = true
						continue
					}
					if err != nil {
						log.Fatalf("%s, %s, round %d: %v", s.Name, k.name, round, err)
					}
					report.Samples = append(report.Samples, sample)
				}
			}
		}
		if !*load {
			report.Machine = append(report.Machine, machineLoad())
			log.Printf("round %d of %d, load %.0f", round, *rounds, report.Machine[len(report.Machine)-1])
		}
	}
	for _, s := range servers {
		s.settle()
		before := s.cpu()
		time.Sleep(10 * time.Second)
		report.Idle[s.Name] = float64((s.cpu() - before).Microseconds()) / 10
		report.Memory[s.Name] = s.resident()
		report.Whole[s.Name] = s.cpu().Seconds()
	}
	text, err := json.MarshalIndent(report, "", " ")
	if err == nil {
		err = os.WriteFile(*out, text, 0o644)
	}
	if err != nil {
		log.Fatal(err)
	}
}

var steps string

// count tells sampler/steps.c to begin, or to end, and then gives what it wrote a name of its own.
func count(signal syscall.Signal, name string) error {
	if steps == "" {
		return nil
	}
	text, err := os.ReadFile(steps + ".pid")
	if err != nil {
		return err
	}
	pid, err := strconv.Atoi(strings.TrimSpace(string(text)))
	if err != nil {
		return err
	}
	if err := syscall.Kill(pid, signal); err != nil || name == "" {
		time.Sleep(50 * time.Millisecond)
		return err
	}
	for range 1000 {
		if os.Rename(steps, steps+"."+name) == nil {
			return nil
		}
		time.Sleep(10 * time.Millisecond)
	}
	return errors.New("steps wrote nothing")
}

// A Kind of request. `before` and `after` aren't measured.
type Kind struct {
	name     string
	requests int
	isNeeded bool // others in its group need what it leaves
	before   func(s *Server, round int) error
	run      func(s *Server, round int) (bytes int64, err error)
	after    func(s *Server, round int) error
}

func measure(s *Server, k Kind, round int) (Sample, error) {
	if k.before != nil {
		if err := k.before(s, round); err != nil {
			return Sample{}, fmt.Errorf("before: %w", err)
		}
	}
	s.settle()
	s.pin() // Threads that are new since.
	user, system := s.ticks()
	from, side, cpu, start := monotonic(), s.side(), s.cpu(), time.Now()
	if err := count(syscall.SIGUSR1, ""); err != nil {
		return Sample{}, err
	}
	bytes, err := k.run(s, round)
	wall := time.Since(start)
	if err != nil {
		return Sample{}, err
	}
	s.settle() // What the server still does for these requests counts.
	if err := count(syscall.SIGUSR2, fmt.Sprintf("%s.%d", strings.ReplaceAll(k.name, " ", "_"), k.requests)); err != nil {
		return Sample{}, err
	}
	cpu, side = s.cpu()-cpu, s.side()-side
	user2, system2 := s.ticks()
	until := monotonic()
	if k.after != nil {
		if err := k.after(s, round); err != nil {
			return Sample{}, fmt.Errorf("after: %w", err)
		}
	}
	each := func(d time.Duration) float64 { return float64(d.Nanoseconds()) / 1000 / float64(k.requests) }
	return Sample{
		Server: s.Name, Kind: k.name, Round: round, Requests: k.requests, CPU: each(cpu), Side: each(side),
		User: user2 - user, System: system2 - system, Wall: each(wall), Bytes: bytes / int64(k.requests),
		From: from, Until: until,
	}, nil
}
