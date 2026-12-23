// Command confine is the first process of a container. It takes away from a
// program what Docker leaves it, starts it, and watches what it writes.
//
//	confine [switches] -- PROGRAM ARGUMENTS
//
//	-cpus 0-3,8          run on these CPUs only (a rootless Docker has no cpuset)
//	-filter server|go    the system calls that remain, see filter.go
//	-rw DIR, -ro DIR     folders that it may write, or only read (Landlock); no others
//	-sockets DIR         a folder where it may make unix sockets
//	-listen P -connect P TCP ports that it may bind, or connect to (Landlock)
//	-landlock whole|any  whole, the default: nothing starts unless the kernel can hold all of that. any: it takes what the
//	                     kernel has, and says what is missing
//	-watch DIR -most N   stop it when DIR holds more than N bytes, files counted that
//	                     have no name any more. Exit status 3
//	-files N             or more than N files and folders: an empty one has no bytes
//	-floor N             or when less than N bytes are free on DIR's disk. Exit status 3
//	-floor-files N       or when the disk has room for less than N more files
//	-wait                don't start it before SIGUSR1 comes
//
// The program can undo none of it: it isn't a child that may signal, trace or read
// this process (Landlock's scopes, and yama), and a filter can't be removed.
package main

import (
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"log"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"time"
)

type list []string

func (l *list) String() string     { return strings.Join(*l, " ") }
func (l *list) Set(s string) error { *l = append(*l, s); return nil }

type settings struct {
	cpus, filter, watch string
	walls               string
	rw, ro, sockets     list
	listen, connect     list
	most, floor         int64
	files, floorFiles   int64
	wait                bool
	program             []string
}

// The process runs this file three times: to set the CPUs for all threads of the
// second, which watches; and as a child of that, to become the program.
const (
	stage    = "CONFINE_STAGE"
	watching = "watch"
	becoming = "become"
)

func main() {
	log.SetFlags(0)
	log.SetPrefix("confine: ")
	var s settings
	flag.StringVar(&s.cpus, "cpus", "", "")
	flag.StringVar(&s.filter, "filter", "", "")
	flag.StringVar(&s.watch, "watch", "", "")
	flag.StringVar(&s.walls, "landlock", "whole", "")
	flag.Var(&s.rw, "rw", "")
	flag.Var(&s.ro, "ro", "")
	flag.Var(&s.sockets, "sockets", "")
	flag.Var(&s.listen, "listen", "")
	flag.Var(&s.connect, "connect", "")
	flag.Int64Var(&s.most, "most", 0, "")
	flag.Int64Var(&s.files, "files", 0, "")
	flag.Int64Var(&s.floor, "floor", 0, "")
	flag.Int64Var(&s.floorFiles, "floor-files", 0, "")
	flag.BoolVar(&s.wait, "wait", false, "")
	flag.Parse()
	if s.program = flag.Args(); len(s.program) == 0 {
		log.Fatal("no program")
	}
	if s.walls != "whole" && s.walls != "any" {
		log.Fatal("-landlock is whole or any")
	}

	runtime.LockOSThread()
	at := os.Getenv(stage)
	os.Unsetenv(stage)
	switch at {
	case "":
		if s.cpus != "" {
			check("the CPUs", setCPUs(s.cpus))
		}
		again(watching)
	case watching:
		runtime.UnlockOSThread()
		os.Exit(s.supervise())
	case becoming:
		s.become()
	default:
		log.Fatal("unknown stage")
	}
}

func check(what string, err error) {
	if err != nil {
		log.Fatalf("%s: %v", what, err)
	}
}

func again(next string) {
	check("exec", syscall.Exec("/proc/self/exe", os.Args, append(os.Environ(), stage+"="+next)))
}

// become applies everything to this one thread and then executes the program from
// it. execve ends all other threads, and what was set for this one stays.
func (s *settings) become() {
	path := s.program[0]
	check("no core dumps", syscall.Setrlimit(syscall.RLIMIT_CORE, &syscall.Rlimit{}))
	check("no new privileges", prctl(38, 1)) // PR_SET_NO_NEW_PRIVS
	// Docker's limit for one file (--ulimit fsize) sends a signal that would end the program. Ignored, which execve doesn't change, the write past the limit
	// fails and nothing else. And the theorem about the memory of a program from Rattle's compiler says nothing about one that gets such a signal.
	signal.Ignore(syscall.SIGXFSZ)
	check("Landlock", s.landlock(path))
	if s.filter != "" {
		check("the filter", install(s.filter))
	}
	check(path, syscall.Exec(path, s.program, os.Environ()))
}

func (s *settings) supervise() int {
	signals := make(chan os.Signal, 8)
	signal.Notify(signals, syscall.SIGTERM, syscall.SIGINT, syscall.SIGUSR1)
	for s.wait {
		if got := <-signals; got != syscall.SIGUSR1 {
			return 143
		}
		s.wait = false
	}
	why, err := s.over(0)
	if err != nil {
		why = err.Error()
	}
	if why != "" {
		log.Print("not started: ", why)
		return 3
	}
	child := exec.Command("/proc/self/exe", os.Args[1:]...)
	child.Args[0] = os.Args[0]
	child.Env = append(os.Environ(), stage+"="+becoming)
	child.Stdout, child.Stderr = os.Stdout, os.Stderr
	check("start", child.Start())

	ended := make(chan error, 1)
	go func() { ended <- child.Wait() }()
	full := make(chan string, 1)
	if s.watch != "" {
		go func() {
			for {
				began := time.Now()
				why, err := s.over(child.Process.Pid)
				for i := 0; err != nil && i < 5; i++ {
					// A process that is just ending can't be looked at. One that stays so is stopped.
					time.Sleep(100 * time.Millisecond)
					why, err = s.over(child.Process.Pid)
				}
				if err != nil {
					why = err.Error()
				}
				if why != "" {
					full <- why
					return
				}
				// A walk through many files may take a tenth of the time.
				time.Sleep(max(50*time.Millisecond, 9*time.Since(began)))
			}
		}()
	}
	for {
		select {
		case got := <-signals:
			if got != syscall.SIGUSR1 {
				child.Process.Signal(got)
			}
		case why := <-full:
			child.Process.Kill()
			<-ended
			log.Print("stopped: ", why)
			return 3
		case <-ended:
			status := child.ProcessState.Sys().(syscall.WaitStatus)
			if status.Signaled() {
				log.Printf("the program was ended by a signal: %v", status.Signal())
				return 128 + int(status.Signal())
			}
			return status.ExitStatus()
		}
	}
}

// over says why the program may not go on, or "".
func (s *settings) over(pid int) (string, error) {
	if s.watch == "" {
		return "", nil
	}
	var disk syscall.Statfs_t
	if err := syscall.Statfs(s.watch, &disk); err != nil {
		return "", fmt.Errorf("statfs: %w", err)
	}
	if free := int64(disk.Bavail) * disk.Bsize; free < s.floor {
		return fmt.Sprintf("%d bytes are free on the disk, and at least %d have to be", free, s.floor), nil
	}
	if disk.Files > 0 && int64(disk.Ffree) < s.floorFiles { // some file systems have no such number
		return fmt.Sprintf("the disk has room for %d files, and at least %d have to be", disk.Ffree, s.floorFiles), nil
	}
	if s.files == 0 && s.most == 0 {
		return "", nil // only the disk counts, and nobody has to look at each file for that
	}
	used, files, err := usage(s.watch, pid)
	if err != nil {
		return "", err
	}
	if s.files > 0 && files > s.files {
		return fmt.Sprintf("%s holds %d files, and at most %d are allowed", s.watch, files, s.files), nil
	}
	if s.most > 0 && used > s.most {
		return fmt.Sprintf("%s holds %d bytes, and at most %d are allowed", s.watch, used, s.most), nil
	}
	return "", nil
}

// usage counts all files below a folder and their blocks, and those that the
// process has open and that no folder names any more. The filter leaves the
// program no other way to hold one: no mapping, no sending of descriptors, no
// second process.
func usage(folder string, pid int) (sum, files int64, err error) {
	err = filepath.WalkDir(folder, func(path string, entry fs.DirEntry, err error) error {
		if err == nil {
			files++
			var info fs.FileInfo
			if info, err = entry.Info(); err == nil {
				sum += info.Sys().(*syscall.Stat_t).Blocks * 512
			}
		}
		if errors.Is(err, fs.ErrNotExist) {
			return nil // it went away meanwhile
		}
		return err
	})
	if err != nil || pid == 0 {
		return sum, files, err
	}
	fds := fmt.Sprintf("/proc/%d/fd", pid)
	open, err := os.ReadDir(fds)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) || errors.Is(err, syscall.ESRCH) {
			return sum, files, nil // it has ended
		}
		return sum, files, err
	}
	for _, entry := range open {
		var stat syscall.Stat_t
		if syscall.Stat(fds+"/"+entry.Name(), &stat) == nil && stat.Mode&syscall.S_IFMT == syscall.S_IFREG && stat.Nlink == 0 {
			sum += stat.Blocks * 512
			files++
		}
	}
	return sum, files, nil
}

// parseCPUs reads 0-3,8.
func parseCPUs(text string) (mask [16]uint64, err error) {
	for _, part := range strings.Split(text, ",") {
		from, to, isRange := strings.Cut(part, "-")
		if !isRange {
			to = from
		}
		a, err1 := strconv.Atoi(from)
		b, err2 := strconv.Atoi(to)
		if err := errors.Join(err1, err2); err != nil || a > b || b >= 1024 {
			return mask, fmt.Errorf("%q isn't a list of CPUs", text)
		}
		for ; a <= b; a++ {
			mask[a/64] |= 1 << (a % 64)
		}
	}
	return mask, nil
}
