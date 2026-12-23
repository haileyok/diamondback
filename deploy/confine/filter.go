package main

import (
	"fmt"
	"slices"
	"syscall"
	"unsafe"
)

// The system calls that a program may make. Everything else gets EPERM, clone3
// gets ENOSYS so that libc takes clone, whose flags can be looked at, and a call
// in another architecture's numbering ends the process.
//
// How the server's list came about: from traces of it in the conformance harness and
// at its start (deploy/measure), and from the two files that make system calls of
// our own, tools/net/shim/linux_shim.rs and crates/store/tools/shim/linux_shim.rs,
// with the calls that Rust's std makes for the store's files. The common list also
// has a few that only Go's runtime was seen to make (epoll_pwait, getsockname,
// newfstatat, fcntl..): deploy/attack puts a Go program into the server's place.

type rule struct {
	number uint32
	tests  []test // all have to hold
}

// test compares 32 bits of an argument: value&mask == want.
type test struct {
	argument   int
	high       bool
	mask, want uint32
}

func plain(numbers ...uint32) (rules []rule) {
	for _, n := range numbers {
		rules = append(rules, rule{n, nil})
	}
	return rules
}

const (
	protExec     = 4
	mapAnonymous = 0x20
	cloneThread  = 0x10000
)

// What libc's threads, memory and files need, and what both kinds of program use.
var common = slices.Concat(plain(
	0, 1, 3, 5, 7, 8, 11, 12, // read write close fstat poll lseek munmap brk
	13, 14, 15, // rt_sigaction rt_sigprocmask rt_sigreturn
	17, 18, 19, 20, // pread64 pwrite64 readv writev
	24, 25, 28, 35, 39, // sched_yield mremap madvise nanosleep getpid
	42, 44, 45, 46, 48, 49, 50, 51, 52, 54, 55, // connect sendto recvfrom sendmsg shutdown bind listen getsockname getpeername setsockopt getsockopt
	59, 60, 72, // execve exit fcntl. Landlock says which one file may be executed
	131, 186, 202, 204, 217, 218, 219, // sigaltstack gettid futex sched_getaffinity getdents64 set_tid_address restart_syscall
	228, 230, 231, 232, 233, 234, // clock_gettime clock_nanosleep exit_group epoll_wait epoll_ctl tgkill
	257, 262, 263, 267, // openat newfstatat unlinkat readlinkat
	273, 281, 288, 290, 291, // set_robust_list epoll_pwait accept4 eventfd2 epoll_create1
	318, 332, 334, // getrandom statx rseq
), []rule{
	// No code that wasn't in the program: nothing becomes executable. And no file
	// is mapped, since the watcher couldn't see one that has no name.
	{9, []test{{2, false, protExec, 0}, {3, false, mapAnonymous, mapAnonymous}}}, // mmap
	{10, []test{{2, false, protExec, 0}}},                                        // mprotect
	{56, []test{{0, false, cloneThread, cloneThread}}},                           // clone: threads, but no process
	{157, []test{{0, false, ^uint32(0), 15}}},                                    // prctl: PR_SET_NAME
	{157, []test{{0, false, ^uint32(0), 0x53564d41}}},                            // prctl: PR_SET_VMA, names for memory
	{158, []test{{0, false, ^uint32(0), 0x1002}}},                                // arch_prctl: ARCH_SET_FS
	{302, []test{{2, false, ^uint32(0), 0}, {2, true, ^uint32(0), 0}}},           // prlimit64: only to read
})

var filters = map[string][]rule{
	"server": slices.Concat(common, plain(
		40,             // sendfile
		73, 74, 75, 77, // flock fsync fdatasync ftruncate
		138,            // fstatfs: whether the disk has room for an upload
		82, 83, 84, 87, // rename mkdir rmdir unlink
		221, 277, 285, // fadvise64 sync_file_range fallocate
		258, 316, // mkdirat renameat2
		327, 437, // preadv2 openat2
		289,        // signalfd4, for std::signal
		6, 97, 328, // lstat getrlimit pwritev2: a program from Rattle's compiler deletes folders, starts and writes a panic's text with them
		// Needed by a program from Rattle's compiler, though a trace may not show them. The compiler's theorem about memory holds for a process only if no
		// filter refuses a call that its program can reach, so none of these may go again as unused. deploy/attack tries what the first four could be good for.
		33,  // dup2: crates/say opens its log once more, so that a full one can't hold it up
		79,  // getcwd: Rattle's std
		89,  // readlink: crates/say asks whether its log is a pipe
		99,  // sysinfo: Rattle's runtime, in every program. It tells the machine's uptime, load, memory and number of threads
		265, // linkat: a backup to a folder gives a file its name so, as that fails if somebody else has it already. Landlock says in which folders
	), []rule{
		{16, []test{{1, false, ^uint32(0), 0x5421}}}, // ioctl: FIONBIO
		// socket: TCP over IPv4. The protocol too: Landlock's ports don't hold for MPTCP.
		{41, []test{{0, false, ^uint32(0), 2}, {1, false, 0xf, 1}, {2, false, ^uint32(6), 0}}},
	}),
	// The relay and the egress proxy.
	"go": slices.Concat(common, plain(
		47, 91, 268, 275, 293, // recvmsg fchmod fchmodat splice pipe2
		74, 264, // fsync renameat: the proxy keeps on the disk what it has let out of what has a limit. Landlock says in which folder, and the relay has none
	), []rule{
		// socket: unix; TCP and UDP over IPv4 and IPv6. (6 and 17 are the protocols, 0 is the usual one.)
		{41, []test{{0, false, ^uint32(0), 1}}},
		{41, []test{{0, false, ^uint32(0), 2}, {2, false, ^uint32(6), 0}}},
		{41, []test{{0, false, ^uint32(0), 2}, {2, false, ^uint32(0), 17}}},
		{41, []test{{0, false, ^uint32(0), 10}, {2, false, ^uint32(6), 0}}},
		{41, []test{{0, false, ^uint32(0), 10}, {2, false, ^uint32(0), 17}}},
	}),
}

const (
	loadWord    = 0x20 // BPF_LD|BPF_W|BPF_ABS
	jumpEqual   = 0x15 // BPF_JMP|BPF_JEQ|BPF_K
	jumpAtLeast = 0x35 // BPF_JMP|BPF_JGE|BPF_K
	and         = 0x54 // BPF_ALU|BPF_AND|BPF_K
	giveBack    = 0x06 // BPF_RET|BPF_K

	allow = 0x7fff0000
	kill  = 0x80000000
	errno = 0x00050000
)

func compile(rules []rule) []syscall.SockFilter {
	op := func(code uint16, k uint32, yes, no uint8) syscall.SockFilter {
		return syscall.SockFilter{Code: code, Jt: yes, Jf: no, K: k}
	}
	program := []syscall.SockFilter{
		op(loadWord, 4, 0, 0), // arch
		op(jumpEqual, 0xc000003e, 1, 0),
		op(giveBack, kill, 0, 0),
		op(loadWord, 0, 0, 0),             // number
		op(jumpAtLeast, 0x40000000, 0, 1), // x32
		op(giveBack, kill, 0, 0),
		op(jumpEqual, 435, 0, 1), // clone3
		op(giveBack, errno|uint32(syscall.ENOSYS), 0, 0),
	}
	for _, r := range rules {
		body := []syscall.SockFilter{}
		for i, t := range r.tests {
			at := uint32(16 + 8*t.argument)
			if t.high {
				at += 4
			}
			// If it doesn't hold, go past the return to where the number is loaded again.
			rest := uint8(3*(len(r.tests)-1-i) + 1)
			body = append(body, op(loadWord, at, 0, 0), op(and, t.mask, 0, 0), op(jumpEqual, t.want, 0, rest))
		}
		body = append(body, op(giveBack, allow, 0, 0))
		if len(r.tests) > 0 {
			body = append(body, op(loadWord, 0, 0, 0))
		}
		program = append(program, op(jumpEqual, r.number, 0, uint8(len(body))))
		program = append(program, body...)
	}
	return append(program, op(giveBack, errno|uint32(syscall.EPERM), 0, 0))
}

func install(name string) error {
	rules, ok := filters[name]
	if !ok {
		return fmt.Errorf("there is no filter %q", name)
	}
	program := compile(rules)
	filter := syscall.SockFprog{Len: uint16(len(program)), Filter: &program[0]}
	// SECCOMP_SET_MODE_FILTER. For this thread, which is the one that executes the program.
	if _, _, e := syscall.RawSyscall(317, 1, 0, uintptr(unsafe.Pointer(&filter))); e != 0 {
		return e
	}
	return nil
}

func prctl(what, value uintptr) error {
	if _, _, e := syscall.RawSyscall6(syscall.SYS_PRCTL, what, value, 0, 0, 0, 0); e != 0 {
		return e
	}
	return nil
}

func setCPUs(text string) error {
	mask, err := parseCPUs(text)
	if err != nil {
		return err
	}
	if _, _, e := syscall.RawSyscall(syscall.SYS_SCHED_SETAFFINITY, 0, unsafe.Sizeof(mask), uintptr(unsafe.Pointer(&mask))); e != 0 {
		return e
	}
	return nil
}
