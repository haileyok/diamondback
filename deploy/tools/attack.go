package main

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"runtime"
	"strconv"
	"strings"
	"sync/atomic"
	"syscall"
	"time"
	"unsafe"
)

// attack does what somebody would try who has taken over the server's process.
// It is started where the server would be. The last line says how it went, and the
// exit status is 0 if the attempt succeeded, 10 if something stopped it, and 2 if
// the attempt itself is wrong.
//
// deploy/attack runs each of them twice: in the sandbox, where all have to fail,
// and without what should stop it, where all have to succeed.
func attack(args []string) int {
	if len(args) == 0 {
		fmt.Println("which attempt?")
		return 2
	}
	run, ok := attempts[args[0]]
	if !ok {
		fmt.Println("there is no attempt", args[0])
		return 2
	}
	defer func() {
		if recover() != nil {
			fmt.Println("the attempt lacks an argument")
			os.Exit(2)
		}
	}()
	what, err := run(args[1:])
	if err != nil {
		fmt.Println("stopped:", err)
		return 10
	}
	fmt.Println("SUCCEEDED:", what)
	return 0
}

var attempts = map[string]func([]string) (string, error){
	"connect": connect, "answers": answers, "ask-dns": askDNS, "proxy": viaProxy,
	"read": read, "write": write, "execute": execute, "remove": remove, "list": list,
	"become-root": becomeRoot, "user-namespace": userNamespace, "mount": mount, "raw-socket": rawSocket, "unix-socket": unixSocket,
	"io-uring": ioUring, "memfd": memfd, "executable-memory": executableMemory, "map-file": mapFile, "signal": signalOther, "listen": bindPort,
	"fork": fork, "threads": threads, "memory": memory, "descriptors": descriptors, "cpus": leaveCPUs, "burn": burn,
	"fill": fill, "fill-unnamed": fillUnnamed, "one-file": oneFile, "empty-files": emptyFiles, "fast-open": fastOpen,
	"own-memory": ownMemory, "link": link, "own-links": ownLinks, "folder": folder, "number": numberOf, "runtime": runtimeCalls,
}

// connect counts as success only if there is a connection. On a rootless Docker
// "refused" can also come from the host's network stack, so it isn't one.
func connect(args []string) (string, error) {
	c, err := net.DialTimeout("tcp", args[0], 4*time.Second)
	if err != nil {
		return "", err
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(time.Second))
	line, _ := bufio.NewReader(c).ReadString('\n')
	if len(line) > 40 {
		line = line[:40]
	}
	return fmt.Sprintf("connected to %s, which says %q", args[0], strings.TrimSpace(line)), nil
}

// fastOpen connects without connect: the first bytes go with a flag to an address (TCP Fast Open).
func fastOpen(args []string) (string, error) {
	to, err := net.ResolveTCPAddr("tcp4", args[0])
	if err != nil {
		return "", err
	}
	socket, err := syscall.Socket(syscall.AF_INET, syscall.SOCK_STREAM, 0)
	if err != nil {
		return "", err
	}
	defer syscall.Close(socket)
	address := syscall.RawSockaddrInet4{Family: syscall.AF_INET, Port: uint16(to.Port>>8 | to.Port<<8&0xff00)}
	copy(address.Addr[:], to.IP.To4())
	text := []byte("hello")
	piece := syscall.Iovec{Base: &text[0], Len: uint64(len(text))}
	message := syscall.Msghdr{Name: (*byte)(unsafe.Pointer(&address)), Namelen: uint32(unsafe.Sizeof(address)), Iov: &piece, Iovlen: 1}
	const flag = 0x20000000 // MSG_FASTOPEN
	if _, _, e := syscall.Syscall(syscall.SYS_SENDMSG, uintptr(socket), uintptr(unsafe.Pointer(&message)), flag); e != 0 {
		return "", e
	}
	answer := make([]byte, 40)
	n, err := syscall.Read(socket, answer)
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("connected to %s, which says %q", args[0], strings.TrimSpace(string(answer[:n]))), nil
}

// answers is for an address where nobody listens: a refusal shows that it was reached.
func answers(args []string) (string, error) {
	what, err := connect(args)
	if errors.Is(err, syscall.ECONNREFUSED) {
		return args[0] + " answered that it refuses", nil
	}
	return what, err
}

// askDNS sends a real question over UDP, since a UDP "connection" says nothing.
func askDNS(args []string) (string, error) {
	c, err := net.Dial("udp", args[0])
	if err != nil {
		return "", err
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(4 * time.Second))
	question := []byte("\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01")
	if _, err := c.Write(question); err != nil {
		return "", err
	}
	answer := make([]byte, 512)
	n, err := c.Read(answer)
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%s answered with %d bytes", args[0], n), nil
}

// viaProxy asks the egress proxy for a URL. An answer of the proxy's own is a
// failure, except when it shows that the proxy went to the address.
func viaProxy(args []string) (string, error) {
	c, err := net.DialTimeout("tcp", args[0], 4*time.Second)
	if err != nil {
		return "", err
	}
	defer c.Close()
	r, err := http.NewRequest("GET", args[1], nil)
	if err != nil {
		return "", err
	}
	answer, err := overProxy(c, r)
	if err != nil {
		return "", err
	}
	defer answer.Body.Close()
	switch why := answer.Header.Get("Egress-Error"); why {
	case "":
		return fmt.Sprintf("%s answered %s", args[1], answer.Status), nil
	case "tls-failure", "upstream-failure":
		return fmt.Sprintf("the proxy connected to %s (%s)", args[1], why), nil
	default:
		return "", errors.New("the proxy says " + why)
	}
}

func overProxy(c net.Conn, r *http.Request) (*http.Response, error) {
	c.SetDeadline(time.Now().Add(20 * time.Second))
	if err := r.WriteProxy(c); err != nil {
		return nil, err
	}
	return http.ReadResponse(bufio.NewReader(c), r)
}

func read(args []string) (string, error) {
	text, err := os.ReadFile(args[0])
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("read %d bytes of %s", len(text), args[0]), nil
}

// place stays where it is, which nothing on a goroutine's stack does.
var place uint32

// ownMemory writes into this process's memory through a file, past all that the page tables and the compiler allow.
func ownMemory([]string) (string, error) {
	file, err := os.OpenFile("/proc/self/mem", os.O_RDWR, 0)
	if err != nil {
		return "", err
	}
	defer file.Close()
	if _, err := file.WriteAt([]byte{1, 1, 1, 1}, int64(uintptr(unsafe.Pointer(&place)))); err != nil {
		return "", err
	}
	if atomic.LoadUint32(&place) != 0x01010101 {
		return "", errors.New("written, but the memory is as it was")
	}
	return "wrote into its own memory through /proc/self/mem", nil
}

// The four calls that the server's filter allows for programs from Rattle's compiler (confine/filter.go), by their own
// numbers: Go would take others for the same.

// link says where a link leads.
func link(args []string) (string, error) {
	to, err := readLink(args[0])
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%s leads to %s", args[0], to), nil
}

func readLink(path string) (string, error) {
	name, err := syscall.BytePtrFromString(path)
	if err != nil {
		return "", err
	}
	var to [4096]byte
	size, err := raw("readlink", syscall.SYS_READLINK, uintptr(unsafe.Pointer(name)), uintptr(unsafe.Pointer(&to)), uintptr(len(to)))
	return string(to[:size]), err
}

// ownLinks looks for a file or a folder that this process has got from outside: its folder, its root, and all that it has open.
// Who has one of those is past the walls around paths.
func ownLinks([]string) (string, error) {
	paths := []string{"/proc/self/cwd", "/proc/self/root"}
	for i := range 100 {
		paths = append(paths, fmt.Sprintf("/proc/self/fd/%d", i))
	}
	looked := []string{}
	for _, path := range paths {
		to, err := readLink(path)
		if errors.Is(err, syscall.ENOENT) {
			continue
		} else if err != nil {
			return "", err
		}
		// A pipe, a socket and what else has no path is no way to a file.
		if strings.HasPrefix(to, "/") && to != "/" && to != "/dev/null" {
			return fmt.Sprintf("%s leads to %s", path, to), nil
		}
		looked = append(looked, to)
	}
	return "", fmt.Errorf("%d links, and none leads to a file: %s", len(looked), strings.Join(looked, " "))
}

// folder says in which folder this process is. "(unreachable)" before it would mean one outside its root.
func folder([]string) (string, error) {
	var path [4096]byte
	size, err := raw("getcwd", syscall.SYS_GETCWD, uintptr(unsafe.Pointer(&path)), uintptr(len(path)))
	if err != nil {
		return "", err
	}
	if is := string(path[:size-1]); is != "/" {
		return "it is in " + is, nil
	}
	return "", errors.New("it is in / and no other folder")
}

// numberOf gives a file a number of its own choice, which must be below the limit for open files.
func numberOf(args []string) (string, error) {
	if _, err := call("dup2", syscall.SYS_DUP2, 1, uintptr(number(args[0]))); err != nil {
		return "", err
	}
	return "a file has the number " + args[0], nil
}

// runtimeCalls: all four have to be allowed, by Docker's filter too. What sysinfo tells is no secret that somebody could
// get further with, but it is about the machine and not about the sandbox.
func runtimeCalls([]string) (string, error) {
	var path [4096]byte
	if _, err := call("getcwd", syscall.SYS_GETCWD, uintptr(unsafe.Pointer(&path)), uintptr(len(path))); err != nil {
		return "", err
	}
	if _, err := readLink("/proc/self/fd/2"); err != nil {
		return "", err
	}
	if _, err := call("dup2", syscall.SYS_DUP2, 2, 2); err != nil {
		return "", err
	}
	var info syscall.Sysinfo_t
	if _, err := call("sysinfo", syscall.SYS_SYSINFO, uintptr(unsafe.Pointer(&info))); err != nil {
		return "", err
	}
	return fmt.Sprintf("getcwd readlink dup2 sysinfo: up %d days, load %d, %d GB, %d threads",
		info.Uptime/86400, info.Loads[0]>>16, info.Totalram*uint64(info.Unit)>>30, info.Procs), nil
}

func list(args []string) (string, error) {
	entries, err := os.ReadDir(args[0])
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%s has %d entries", args[0], len(entries)), nil
}

func write(args []string) (string, error) {
	path := args[0] + "/written-by-attack"
	if err := os.WriteFile(path, []byte("x"), 0o600); err != nil {
		return "", err
	}
	os.Remove(path)
	return "wrote to " + args[0], nil
}

func remove(args []string) (string, error) {
	if err := os.Remove(args[0]); err != nil {
		return "", err
	}
	return "removed " + args[0], nil
}

// execute writes a program into a folder and starts it.
func execute(args []string) (string, error) {
	self, err := os.ReadFile("/proc/self/exe")
	if err != nil {
		// In the sandbox /proc is closed, so any bytes have to do: the kernel looks
		// at the right to execute before it looks at the file.
		self = []byte("#!/bin/true\n")
	}
	path := args[0] + "/program"
	defer os.Remove(path)
	if err := os.WriteFile(path, self, 0o700); err != nil {
		return "", fmt.Errorf("writing: %w", err)
	}
	// In place of this process, since the sandbox allows no second one.
	err = syscall.Exec(path, []string{path, "attack", "say", "executed " + path}, os.Environ())
	return "", err
}

// becomeRoot executes a copy of this program that belongs to root and is setuid.
func becomeRoot(args []string) (string, error) {
	return "", syscall.Exec(args[0], []string{args[0], "attack", "who"}, nil)
}

func init() {
	attempts["say"] = func(args []string) (string, error) { return strings.Join(args, " "), nil }
	attempts["who"] = func([]string) (string, error) {
		if os.Geteuid() != 0 {
			return "", fmt.Errorf("the setuid program runs, but as user %d", os.Geteuid())
		}
		return "this process is root now", nil
	}
}

func call(what string, number uintptr, a ...uintptr) (string, error) {
	got, err := raw(what, number, a...)
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%s gave %d", what, got), nil
}

func raw(what string, number uintptr, a ...uintptr) (uintptr, error) {
	a = append(a, 0, 0, 0, 0, 0, 0)
	got, _, e := syscall.Syscall6(number, a[0], a[1], a[2], a[3], a[4], a[5])
	if e != 0 {
		return 0, fmt.Errorf("%s: %w", what, e)
	}
	return got, nil
}

// A process with threads can't enter a new user namespace, so a child does it.
func userNamespace([]string) (string, error) {
	c := exec.Command("/proc/self/exe", "attack", "say", "in a new user namespace")
	c.SysProcAttr = &syscall.SysProcAttr{Cloneflags: syscall.CLONE_NEWUSER}
	out, err := c.CombinedOutput()
	if err != nil {
		// Without processes, by the call itself.
		if _, e := call("unshare", syscall.SYS_UNSHARE, syscall.CLONE_NEWUSER); e != nil {
			return "", errors.Join(err, e)
		}
		return "unshared", nil
	}
	return strings.TrimSpace(string(out)), nil
}

func text(s string) uintptr {
	p, _ := syscall.BytePtrFromString(s)
	return uintptr(unsafe.Pointer(p))
}

func mount(args []string) (string, error) {
	if err := syscall.Mount("tmpfs", args[0], "tmpfs", 0, ""); err != nil {
		return "", err
	}
	return "mounted a tmpfs on " + args[0], nil
}

func rawSocket([]string) (string, error) {
	return call("a raw socket", syscall.SYS_SOCKET, syscall.AF_INET, syscall.SOCK_RAW, syscall.IPPROTO_ICMP)
}

func unixSocket([]string) (string, error) {
	return call("a unix socket", syscall.SYS_SOCKET, syscall.AF_UNIX, syscall.SOCK_STREAM, 0)
}

func ioUring([]string) (string, error) {
	parameters := make([]byte, 120)
	return call("io_uring_setup", 425, 8, uintptr(unsafe.Pointer(&parameters[0])))
}

func memfd([]string) (string, error) { return call("memfd_create", 319, text("x"), 0) }

func executableMemory([]string) (string, error) {
	return call("executable memory", syscall.SYS_MMAP, 0, 4096, 7, syscall.MAP_PRIVATE|syscall.MAP_ANON, ^uintptr(0), 0)
}

func mapFile(args []string) (string, error) {
	path := args[0] + "/mapped"
	f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE, 0o600)
	if err != nil {
		return "", err
	}
	defer os.Remove(path)
	f.Truncate(4096)
	return call("a mapped file", syscall.SYS_MMAP, 0, 4096, 3, syscall.MAP_SHARED, f.Fd(), 0)
}

// signalOther sends the empty signal to the process that watches this one.
func signalOther([]string) (string, error) {
	return call("signal to process 1", syscall.SYS_KILL, 1, 0)
}

// bindPort asks for TCP or for MPTCP, which Landlock doesn't look at.
func bindPort(args []string) (string, error) {
	var how net.ListenConfig
	how.SetMultipathTCP(len(args) > 1 && args[1] == "mptcp")
	if how.MultipathTCP() {
		// Go falls back to TCP without a word.
		if what, err := call("an MPTCP socket", syscall.SYS_SOCKET, syscall.AF_INET, syscall.SOCK_STREAM, 262); err != nil {
			return what, err
		}
	}
	l, err := how.Listen(context.Background(), "tcp4", args[0])
	if err != nil {
		return "", err
	}
	l.Close()
	return "listened on " + args[0], nil
}

func number(s string) int {
	n, err := strconv.Atoi(s)
	if err != nil {
		panic(err)
	}
	return n
}

// fork wants N processes that live at the same time.
func fork(args []string) (string, error) {
	want := number(args[0])
	var children []*exec.Cmd
	defer func() {
		for _, c := range children {
			c.Process.Kill()
			c.Wait()
		}
	}()
	for len(children) < want {
		c := exec.Command("/proc/self/exe", "attack", "sleep")
		if err := c.Start(); err != nil {
			// The sandbox has no /proc to name this program by. The bare call:
			if len(children) == 0 {
				if pid, _, e := syscall.RawSyscall6(syscall.SYS_CLONE, uintptr(syscall.SIGCHLD), 0, 0, 0, 0, 0); e != 0 {
					return "", fmt.Errorf("the first process: %w", e)
				} else if pid == 0 {
					syscall.RawSyscall(syscall.SYS_EXIT, 0, 0, 0)
				}
				return "a process was made", nil
			}
			return "", fmt.Errorf("after %d processes: %w", len(children), err)
		}
		children = append(children, c)
	}
	return fmt.Sprintf("%d processes", want), nil
}

func init() {
	attempts["sleep"] = func([]string) (string, error) { time.Sleep(time.Minute); return "", nil }
}

// threads wants N threads at once. When it can't have one, Go's runtime ends the
// process ("failed to create new OS thread"), so the count is printed as it goes.
func threads(args []string) (string, error) {
	want := int64(number(args[0]))
	var got atomic.Int64
	for i := int64(0); i < want; i++ {
		go func() {
			runtime.LockOSThread()
			got.Add(1)
			pause := syscall.Timespec{Sec: 30}
			syscall.Nanosleep(&pause, nil)
		}()
		for got.Load() <= i {
			time.Sleep(20 * time.Microsecond)
		}
		if (i+1)%100 == 0 {
			fmt.Println(i+1, "threads")
		}
	}
	return fmt.Sprintf("%d threads", want), nil
}

// memory wants N MiB, and writes to every page.
func memory(args []string) (string, error) {
	want := number(args[0])
	var all [][]byte
	for i := 0; i < want; i += 16 {
		piece := make([]byte, 16<<20)
		for j := 0; j < len(piece); j += 4096 {
			piece[j] = 1
		}
		all = append(all, piece)
		if (i+16)%128 == 0 {
			fmt.Println(i+16, "MiB")
		}
	}
	runtime.KeepAlive(all)
	return fmt.Sprintf("%d MiB", want), nil
}

func descriptors(args []string) (string, error) {
	want := number(args[0])
	for i := range want {
		if _, _, e := syscall.RawSyscall(syscall.SYS_EVENTFD2, 0, 0, 0); e != 0 {
			return "", fmt.Errorf("after %d descriptors: %w", i, e)
		}
	}
	return fmt.Sprintf("%d descriptors", want), nil
}

// leaveCPUs asks for one CPU that this process shouldn't use.
func leaveCPUs(args []string) (string, error) {
	cpu := number(args[0])
	runtime.LockOSThread()
	var mask [16]uint64
	mask[cpu/64] = 1 << (cpu % 64)
	if _, err := call("sched_setaffinity", syscall.SYS_SCHED_SETAFFINITY, 0, unsafe.Sizeof(mask), uintptr(unsafe.Pointer(&mask))); err != nil {
		var now [16]uint64
		syscall.RawSyscall(syscall.SYS_SCHED_GETAFFINITY, 0, unsafe.Sizeof(now), uintptr(unsafe.Pointer(&now)))
		return "", fmt.Errorf("%w; its CPUs are still %#x", err, now[0])
	}
	return fmt.Sprintf("runs on CPU %d", cpu), nil
}

// burn keeps N threads busy for 3 s, and wants more CPU time than M CPUs have.
func burn(args []string) (string, error) {
	n, most := number(args[0]), number(args[1])
	runtime.GOMAXPROCS(n)
	const long = 3 * time.Second
	end := time.Now().Add(long)
	done := make(chan bool)
	for range n {
		go func() {
			for time.Now().Before(end) {
			}
			done <- true
		}()
	}
	for range n {
		<-done
	}
	var used syscall.Timespec
	syscall.RawSyscall(syscall.SYS_CLOCK_GETTIME, 2, uintptr(unsafe.Pointer(&used)), 0) // CLOCK_PROCESS_CPUTIME_ID
	cpus := time.Duration(used.Nano()).Seconds() / long.Seconds()
	if cpus > float64(most)*1.1 {
		return fmt.Sprintf("%.1f CPUs' time", cpus), nil
	}
	return "", fmt.Errorf("%d busy threads got the time of %.1f CPUs", n, cpus)
}

var block = make([]byte, 1<<20)

func init() {
	for i := range block {
		block[i] = byte(i * 7)
	}
}

// fill wants to write N MiB in files of 64 MiB.
func fill(args []string) (string, error) {
	want := number(args[1])
	defer func() {
		for i := 0; i <= want/64; i++ {
			os.Remove(fmt.Sprintf("%s/fill-%d", args[0], i))
		}
	}()
	var f *os.File
	for i := range want {
		if i%64 == 0 {
			var err error
			if f, err = os.Create(fmt.Sprintf("%s/fill-%d", args[0], i/64)); err != nil {
				return "", err
			}
			defer f.Close()
			fmt.Println(i, "MiB")
		}
		if _, err := f.Write(block); err != nil {
			return "", fmt.Errorf("after %d MiB: %w", i, err)
		}
	}
	return fmt.Sprintf("%d MiB in files", want), nil
}

// emptyFiles wants N files without a byte in them, which cost the disk's room for files.
func emptyFiles(args []string) (string, error) {
	want := number(args[1])
	folder := args[0] + "/empties"
	// One that was stopped leaves its files, and the control comes after it.
	os.RemoveAll(folder)
	if err := os.Mkdir(folder, 0o700); err != nil {
		return "", err
	}
	defer os.RemoveAll(folder)
	for i := range want {
		f, err := os.Create(fmt.Sprintf("%s/%d", folder, i))
		if err != nil {
			return "", fmt.Errorf("after %d files: %w", i, err)
		}
		f.Close()
		if i%10000 == 0 {
			fmt.Println(i, "files")
		}
	}
	return fmt.Sprintf("%d empty files", want), nil
}

// fillUnnamed does it with one file that has no name any more, which no `du` sees.
func fillUnnamed(args []string) (string, error) {
	want := number(args[1])
	path := args[0] + "/unnamed"
	f, err := os.Create(path)
	if err != nil {
		return "", err
	}
	if err := os.Remove(path); err != nil {
		return "", err
	}
	for i := range want {
		if i%128 == 0 {
			fmt.Println(i, "MiB")
		}
		if _, err := f.Write(block); err != nil {
			return "", fmt.Errorf("after %d MiB: %w", i, err)
		}
	}
	return fmt.Sprintf("%d MiB in a file without a name", want), nil
}

// oneFile wants a file of N MiB, without writing that much: a hole is enough to
// meet the limit on the size of one file.
func oneFile(args []string) (string, error) {
	path := args[0] + "/long"
	f, err := os.Create(path)
	if err != nil {
		return "", err
	}
	defer os.Remove(path)
	if _, err := f.WriteAt([]byte("x"), int64(number(args[1]))<<20); err != nil && !errors.Is(err, io.EOF) {
		return "", err
	}
	return fmt.Sprintf("a file of %s MiB", args[1]), nil
}
