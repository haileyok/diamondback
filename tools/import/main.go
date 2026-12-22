// Command import measures how the server takes in a repository, however large: the real program, with the real store, on this machine alone.
//
//	go run -C tools/import . measure -program PROGRAM [-records 1000000] [-shape usual|words|large] [-order commits|tree] [-folder FOLDER] [-again] [-way plain|pieces|pull]
//	go run -C tools/import . measure -program PROGRAM -file REPO.car -did DID
//	go run -C tools/import . make -records 1000000 -file REPO.car
//	go run -C tools/import . sum -file REPO.car
//
// measure makes the file if it isn't there, starts the server in an empty folder, brings an account with the DID, sends the file while two others read and write, and
// fetches the export. It prints a line for each: how long it took, the processor time of the server's process, the most memory that it had, what it wrote to the
// disk, the most that its files took there at any time, and the longest answer that the others got. It ends with 1 if the export doesn't have exactly the blocks of the file, its commit aside.
//
// PROGRAM is the server, as tools/rattle/compile.py or tools/rig/build.py makes it. The folder needs some six times the file's room, and has to be on a disk that counts:
// /tmp is often memory. Processor time says more than the clock on a machine that has other work.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

const mover = "did:plc:movermovermovermovermove"

func main() {
	if len(os.Args) < 2 {
		fail(fmt.Errorf("say what: measure, make, sum or search"))
	}
	flags := flag.NewFlagSet(os.Args[1], flag.ExitOnError)
	program := flags.String("program", "", "the server")
	file := flags.String("file", "", "the repository. Without it one is made")
	did := flags.String("did", mover, "whose it is")
	records := flags.Int("records", 1_000_000, "how many records to make")
	shape := flags.String("shape", string(Usual), "usual, words or large, or, for a server that is to be tried hard, blobs, links or tiny")
	order := flags.String("order", string(Commits), "how the blocks follow on each other: commits or tree")
	seed := flags.Uint64("seed", 1, "another number is another repository")
	folder := flags.String("folder", "", "where all of it goes. Default: a new one in TMPDIR, which goes at the end")
	again := flags.Bool("again", false, "send the same file once more")
	way := flags.String("way", "plain", "how the file gets there: plain, as one request; pieces, as several of 90 MB; or pull, where the server fetches it itself from the account's old PDS")
	quiet := flags.Bool("quiet", false, "nobody else is there")
	exports := flags.Int("exports", 1, "how many times to fetch the export")
	watcher := flags.String("watch", "", "tools/perf/sampler/stops.c as a program: tools/perf/stops.py FOLDER/samples PROGRAM FOLDER/raw.json says then where the time went")
	set := flags.String("set", "", "settings of the server's, such as DIAMONDBACK_ACCOUNT_DATA=20000000000, with spaces between them")
	one := flags.String("one", "", "search: only this file, such as 1,4096,60000,1,48,820 (see kindsOf in search.go)")
	rounds := flags.Int("rounds", 100, "search: how many files to try, or 0 for no end")
	accounts := flags.Int("accounts", 1, "search: so many accounts send the file at once")
	most := flags.Int("most", 200, "search: how many MB an import may have in memory beside its index")
	note := flags.String("note", "", "a file to which the numbers are added, as a line of JSON for each run")
	flags.Parse(os.Args[2:])
	spec := Spec{*did, *records, *seed, Shape(*shape), Order(*order)}
	var err error
	switch os.Args[1] {
	case "make":
		err = write(spec, *file)
	case "sum":
		var sum Sum
		if sum, err = sumOf(*file); err == nil {
			fmt.Printf("%s: %d blocks and the commit %s, %d bytes, %x\n", *file, sum.Blocks, sum.Root, sum.Bytes, sum.sum)
		}
	case "measure":
		err = measure(*program, *folder, *file, spec, *way, *again, *quiet, *exports, *note, *watcher, strings.Fields(*set))
	case "search":
		err = search(*program, *folder, *one, *seed, *rounds, *most, *accounts, strings.Fields(*set))
	default:
		err = fmt.Errorf("say what: measure, make, sum or search")
	}
	if err != nil {
		fail(err)
	}
}

func fail(err error) {
	fmt.Fprintln(os.Stderr, "import:", err)
	os.Exit(1)
}

func write(spec Spec, path string) error {
	if path == "" {
		return fmt.Errorf("-file is missing")
	}
	file, err := os.Create(path + ".part")
	if err != nil {
		return err
	}
	if err := spec.Write(file); err != nil {
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	return os.Rename(path+".part", path)
}

func sumOf(path string) (Sum, error) {
	file, err := os.Open(path)
	if err != nil {
		return Sum{}, err
	}
	defer file.Close()
	return Read(file)
}

// Result is one line.
type Result struct {
	What          string
	Records       int
	Bytes         int64
	Wall, CPU     float64
	Before, Peak  float64
	Written       float64
	Disk          float64
	Read, Write   float64
	Answers, Bad  int
	Program, When string
}

func (r Result) String() string {
	return fmt.Sprintf("%-22s %8.2f s  CPU %8.2f s  memory %6.0f MB, %5.0f before  written %7.0f MB, at most %6.0f MB on the disk  others: %5d answers, %d wrong, the longest read %4.0f ms and write %4.0f ms",
		r.What, r.Wall, r.CPU, r.Peak, r.Before, r.Written, r.Disk, r.Answers, r.Bad, r.Read, r.Write)
}

func measure(program, folder, path string, spec Spec, way string, again, quiet bool, exports int, note, watcher string, set []string) error {
	if program == "" {
		return fmt.Errorf("-program is missing")
	}
	if ways[way] == nil {
		return fmt.Errorf("there is no way %q", way)
	}
	if way == "pull" {
		set = append(set, "DIAMONDBACK_PULL=true")
	}
	program, err := filepath.Abs(program)
	if err != nil {
		return err
	}
	if folder == "" {
		if folder, err = os.MkdirTemp("", "import-"); err != nil {
			return err
		}
		defer os.RemoveAll(folder)
	} else if err := os.MkdirAll(folder, 0o700); err != nil {
		return err
	}
	if path == "" {
		path = filepath.Join(folder, "repo.car")
		if err := write(spec, path); err != nil {
			return err
		}
	}
	theirs, err := sumOf(path)
	if err != nil {
		return fmt.Errorf("%s: %w", path, err)
	}
	info, err := os.Stat(path)
	if err != nil {
		return err
	}
	fmt.Printf("%s: %.1f MB, %d blocks\n", path, float64(info.Size())/1e6, theirs.Blocks+1)

	world, err := NewWorld(spec.DID)
	if err != nil {
		return err
	}
	server := &Server{folder: folder, watcher: watcher, samples: filepath.Join(folder, "samples"), set: set}
	var kinds []map[string]any
	if err := os.RemoveAll(filepath.Join(folder, "data")); err != nil {
		return err
	}
	if err := server.Start(program, world); err != nil {
		return err
	}
	defer server.Stop(syscall.SIGTERM)
	client := server.Client("10.1.0.1")
	client.Token = world.token("com.atproto.server.createAccount")
	made, err := client.Post("com.atproto.server.createAccount", map[string]string{"handle": "mover." + host, "email": "mover@mail.test", "password": "the mover's password", "did": spec.DID})
	if err == nil {
		err = made.Is(200)
	}
	if err != nil {
		return fmt.Errorf("the account can't come: %w", err)
	}
	client.Token = made.Text("accessJwt")

	timed := func(what string, isAlone bool, do func() error) error {
		var others *Others
		if !isAlone {
			var err error
			if others, err = server.Busy(); err != nil {
				return err
			}
		}
		server.Forget()
		before, _ := server.Memory()
		room := server.Room()
		cpu, written, began, from := server.CPU(), server.Written(), time.Now(), monotonic()
		err := do()
		result := Result{What: what, Records: spec.Records, Bytes: info.Size(), Wall: time.Since(began).Seconds(), Program: program, When: began.UTC().Format(time.DateTime)}
		if err != nil {
			room()
			return fmt.Errorf("%s: %w, after %.1f s", what, err, result.Wall)
		}
		result.CPU = (server.CPU() - cpu).Seconds()
		_, peak := server.Memory()
		result.Disk = float64(room()) / 1e6
		result.Before, result.Peak, result.Written = float64(before)/1e6, float64(peak)/1e6, float64(server.Written()-written)/1e6
		if others != nil {
			count, bad, longest := others.Stop()
			result.Answers, result.Bad = count, bad
			if bad > 0 {
				fmt.Println("a wrong answer to somebody else:", others.last)
			}
			result.Read, result.Write = float64(longest["read"].Microseconds())/1e3, float64(longest["write"].Microseconds())/1e3
		}
		fmt.Println(result)
		if watcher != "" {
			kinds = append(kinds, map[string]any{"kind": what, "server": "rattle", "round": 1, "from_ns": from, "until_ns": monotonic(), "requests": 1, "cpu_us": result.CPU * 1e6})
			text, _ := json.Marshal(map[string]any{"samples": kinds})
			if err := os.WriteFile(filepath.Join(folder, "raw.json"), text, 0o644); err != nil {
				return err
			}
		}
		if note != "" {
			file, err := os.OpenFile(note, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
			if err != nil {
				return err
			}
			defer file.Close()
			return json.NewEncoder(file).Encode(result)
		}
		return nil
	}

	send := func() error { return ways[way](world, client, path, info.Size()) }
	if err := timed("import, "+way, quiet, send); err != nil {
		return err
	}
	// The store writes on after the answer.
	settle := func() error { return settled(server) }
	if err := timed("what follows", true, settle); err != nil {
		return err
	}
	if again {
		// It may cost more than an hour has left.
		if err := timed("the same file again", quiet, send); err != nil {
			fmt.Println(err)
		}
	}
	look := func() error {
		status, err := client.Get("com.atproto.server.checkAccountStatus", nil)
		if err == nil {
			err = status.Is(200)
			fmt.Printf("%s\n", status.Body)
		}
		return err
	}
	if err := timed("checkAccountStatus", quiet, look); err != nil {
		return err
	}
	missing := func() error {
		cursor, pages, count := "", 0, 0
		for {
			answer, err := client.Get("com.atproto.repo.listMissingBlobs", url.Values{"limit": {"1000"}, "cursor": {cursor}})
			if err == nil {
				err = answer.Is(200)
			}
			var page struct {
				Cursor string
				Blobs  []struct{ Cid string }
			}
			if err == nil {
				err = json.Unmarshal(answer.Body, &page)
			}
			if err != nil {
				return err
			}
			pages, count, cursor = pages+1, count+len(page.Blobs), page.Cursor
			if cursor == "" || pages == 1000 {
				fmt.Printf("listMissingBlobs: %d blobs on %d pages\n", count, pages)
				return nil
			}
		}
	}
	if err := timed("listMissingBlobs", quiet, missing); err != nil {
		fmt.Println(err)
	}
	for range exports {
		var ours Sum
		fetch := func() error {
			response, err := client.Ask("GET", "com.atproto.sync.getRepo?"+url.Values{"did": {spec.DID}}.Encode(), nil, 0, "")
			if err != nil {
				return err
			}
			defer response.Body.Close()
			if response.StatusCode != http.StatusOK {
				text, _ := io.ReadAll(response.Body)
				return fmt.Errorf("the export: %d %s", response.StatusCode, text)
			}
			ours, err = Read(response.Body)
			return err
		}
		if err := timed("export", quiet, fetch); err != nil {
			return err
		}
		if !ours.Same(theirs) {
			return fmt.Errorf("the export has other blocks than the file: %d with %d bytes, and not %d with %d", ours.Blocks, ours.Bytes, theirs.Blocks, theirs.Bytes)
		}
	}
	fmt.Println("the export has the blocks of the file, and no other but its commit")
	fmt.Printf("the server's folder has %.1f MB\n", float64(server.Room()())/1e6)
	return nil
}

// settled waits until the server has nothing more to do by itself: its processor time stands still for two seconds.
func settled(server *Server) error {
	last, since := server.CPU(), time.Now()
	for time.Since(since) < 2*time.Second {
		time.Sleep(100 * time.Millisecond)
		if now := server.CPU(); now > last+20*time.Millisecond {
			last, since = now, time.Now()
		}
	}
	return nil
}
