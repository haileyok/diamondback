// Makes system calls as a program of Rattle's compiler does, and says which are refused. It goes into the server's place, behind all of its walls:
//
//     try-calls $(tools/rattle/check-calls.py --list PROGRAM)
//
// docs/MEMORY-SAFETY.md says why none may be refused. deploy/confine/filter.go is ours and can be read, but Docker's own filter lies over it. The arguments are
// those that the compiler's theorem asks for (`is_usual_use` in its compiler/backend/refinement/linux/specs/Executable.antt), and otherwise harmless ones. A call
// that is let through may fail in any way but with EPERM or ENOSYS, which is what the filters give. The status is 0 if none is refused.

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <linux/openat2.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>

static char room[8192] __attribute__((aligned(64)));
static long zero[16], one[2] = {1};
static struct iovec buffer = {room, 16};
static int tcp, queue, event;
#define NOWHERE "/data/try-calls-has-no-such-file"
#define QUICK (SOCK_NONBLOCK | SOCK_CLOEXEC)

// A thread of ours has these flags, no TLS and a stack. All that it does is `exit`.
static long spawn(void) {
	static char stack[4096] __attribute__((aligned(16)));
	static volatile unsigned tid;
	register long tls __asm__("r8") = 0;
	register volatile unsigned *child __asm__("r10") = &tid;
	long got;
	tid = 1;
	__asm__ volatile("syscall; test %%rax, %%rax; jnz 1f; xor %%edi, %%edi; mov $60, %%eax; syscall; hlt; 1:"
	                 : "=a"(got) : "a"(SYS_clone), "D"(0x50f00L), "S"(stack + sizeof stack), "d"(&tid), "r"(child), "r"(tls) : "rcx", "r11", "memory");
	if (got < 0) return errno = -got, -1;
	usleep(20000);
	return got;
}

// Without this, a filter that lets `exit_group` through can't be told from one that ends the process for it.
static long leave(void) {
	int status = 0;
	pid_t child = fork(); // the server's filter allows threads and no processes: then nobody is there to look
	if (child < 0) return fprintf(stderr, "exit_group: no child to try it in, so it is what ends this program\n"), 0;
	if (child == 0) syscall(SYS_exit_group, 7), _exit(9);
	waitpid(child, &status, 0);
	return WIFEXITED(status) && WEXITSTATUS(status) == 7 ? 0 : (errno = EPERM, -1);
}

static long both(long first, int error, long second) { return first < 0 && (errno = error) ? -1 : second; }
#define BOTH(a, b) ({ long a_ = (a); int e_ = errno; both(a_, e_, (b)); })
#define CALL(name, ...) syscall(SYS_##name, ##__VA_ARGS__)

static int refused, tried;
#define TRY(wanted, call) \
	if (!strcmp(name, wanted)) { \
		known = 1, errno = 0; \
		long got = (call); \
		int error = got < 0 ? errno : 0, no = error == EPERM || error == ENOSYS; \
		tried++, refused += no; \
		printf("%-22s %s%s%s\n", wanted, no ? "REFUSED: " : "goes through", error && !no ? ": " : "", error ? strerror(error) : ""); \
	}

int main(int count, char **names) {
	tcp = socket(AF_INET, SOCK_STREAM | QUICK, 0), queue = epoll_create1(0), event = syscall(SYS_eventfd2, 1, O_NONBLOCK);
	struct epoll_event wanted = {EPOLLIN, {0}};
	struct pollfd entry = {event, POLLIN, 0};
	struct open_how how = {O_RDONLY | O_CLOEXEC | O_NOCTTY, 0, 0};
	struct sockaddr_in nobody = {AF_INET, htons(9), {htonl(INADDR_LOOPBACK)}, {0}};
	struct msghdr message = {&nobody, sizeof nobody, &buffer, 1, 0, 0, 0};
	unsigned long set = 1UL << (SIGTERM - 1);
	void *pages = mmap(0, 16384, 3, 0x22, -1, 0);
	for (int i = 1; i < count; i++) {
		char *name = names[i];
		int known = 0;
		// What the compiler's runtime makes, with every value that the theorem names.
		TRY("sysinfo", CALL(sysinfo, room))
		TRY("getrlimit", CALL(getrlimit, 3, room))
		TRY("rt_sigprocmask", CALL(rt_sigprocmask, 3, zero, 0, 8) < 0 && errno == EINVAL ? 0 : -1)
		TRY("rt_sigaction", CALL(rt_sigaction, SIGPIPE, 0, room, 8))
		TRY("restart_syscall", CALL(restart_syscall))
		TRY("exit_group", leave())
		TRY("mmap", BOTH(CALL(mmap, 0, 4096, 3, 0x22, -1, 0), CALL(mmap, 0, 4096, 3, 0x20022, -1, 0)))
		TRY("madvise", BOTH(CALL(madvise, pages, 4096, 14), BOTH(CALL(madvise, pages, 4096, 15), CALL(madvise, pages, 4096, 4))))
		TRY("munmap", CALL(munmap, (char *)pages + 12288, 4096))
		TRY("mremap", CALL(mremap, (char *)pages + 8192, 4096, 8192, 1))
		TRY("clone", spawn())
		TRY("exit", spawn())
		TRY("futex", BOTH(CALL(futex, room + 4096, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0), CALL(futex, one, FUTEX_WAIT_PRIVATE, 0, 0, 0, 0)))
		TRY("sched_yield", CALL(sched_yield))
		TRY("pwritev2", CALL(pwritev2, 2, &buffer, 0, -1L, -1L, 0))
		// What the program makes.
		TRY("accept4", CALL(accept4, tcp, 0, 0, QUICK))
		TRY("bind", CALL(bind, tcp, room + 1024, 0))
		TRY("clock_gettime", CALL(clock_gettime, 0, room))
		TRY("close", CALL(close, -1))
		TRY("connect", CALL(connect, tcp, room + 1024, 0))
		TRY("dup2", CALL(dup2, 2, 2))
		TRY("epoll_create1", CALL(epoll_create1, EPOLL_CLOEXEC))
		TRY("epoll_ctl_add", CALL(epoll_ctl, queue, EPOLL_CTL_ADD, event, &wanted))
		TRY("epoll_ctl_mod", CALL(epoll_ctl, queue, EPOLL_CTL_MOD, event, &wanted))
		TRY("epoll_ctl_del", CALL(epoll_ctl, queue, EPOLL_CTL_DEL, event, 0))
		TRY("epoll_wait", CALL(epoll_wait, queue, room, 1, 0))
		TRY("eventfd2", CALL(eventfd2, 0, QUICK))
		TRY("fcntl_getfd", CALL(fcntl, 0, F_GETFD))
		TRY("fdatasync", CALL(fdatasync, event))
		TRY("flock", CALL(flock, event, LOCK_EX | LOCK_NB))
		TRY("fstat", CALL(fstat, 2, room))
		TRY("fstatfs", CALL(fstatfs, event, room))
		TRY("fsync", CALL(fsync, event))
		TRY("getcwd", CALL(getcwd, room, 4096))
		TRY("getdents64", CALL(getdents64, event, room, 4096))
		TRY("getrandom", CALL(getrandom, room, 16, 0))
		TRY("getsockopt_error", CALL(getsockopt, tcp, SOL_SOCKET, SO_ERROR, room, (*(int *)(room + 64) = 4, room + 64)))
		TRY("getsockopt_tcp_info", CALL(getsockopt, tcp, IPPROTO_TCP, TCP_INFO, room, (*(int *)(room + 512) = 512, room + 512)))
		TRY("ioctl_fionbio", CALL(ioctl, tcp, 0x5421, one))
		TRY("listen", CALL(listen, event, 1))
		TRY("lstat", CALL(lstat, NOWHERE, room))
		TRY("mkdir", CALL(mkdir, NOWHERE "/x", 0700))
		TRY("nanosleep", CALL(nanosleep, zero, room))
		TRY("newfstatat", CALL(newfstatat, AT_FDCWD, NOWHERE, room, AT_SYMLINK_NOFOLLOW))
		TRY("openat", CALL(openat, AT_FDCWD, NOWHERE, O_RDONLY | O_CLOEXEC | O_NOCTTY, 0))
		TRY("openat2", CALL(openat2, AT_FDCWD, NOWHERE, &how, sizeof how))
		TRY("poll", CALL(poll, &entry, 1, 0))
		TRY("pread64", CALL(pread64, event, room, 8, 0))
		TRY("preadv2", CALL(preadv2, event, &buffer, 1, 0, 0, 8))
		TRY("prlimit64", CALL(prlimit64, 0, 7, 0, room))
		TRY("pwrite64", CALL(pwrite64, event, room, 8, 0))
		TRY("read", CALL(read, event, room, 8))
		TRY("readlink", CALL(readlink, "/proc/self/fd/2", room, 4096))
		TRY("recvfrom_no_address", CALL(recvfrom, tcp, room, 16, 0, 0, 0))
		TRY("renameat2", CALL(renameat2, AT_FDCWD, NOWHERE, AT_FDCWD, NOWHERE "2", 1))
		TRY("rt_sigprocmask_block", CALL(rt_sigprocmask, SIG_BLOCK, &set, 0, 8))
		TRY("sched_getaffinity", CALL(sched_getaffinity, 0, 128, room))
		TRY("sendfile", CALL(sendfile, tcp, event, 0, 1))
		TRY("sendmsg", CALL(sendmsg, tcp, &message, MSG_NOSIGNAL))
		TRY("sendto", CALL(sendto, tcp, room, 1, MSG_NOSIGNAL, 0, 0))
		TRY("setsockopt_linger", CALL(setsockopt, tcp, SOL_SOCKET, SO_LINGER, zero, 8))
		TRY("setsockopt_nodelay", CALL(setsockopt, tcp, IPPROTO_TCP, TCP_NODELAY, one, 4))
		TRY("setsockopt_rcvbuf", CALL(setsockopt, tcp, SOL_SOCKET, SO_RCVBUF, one, 4))
		TRY("setsockopt_reuseaddr", CALL(setsockopt, tcp, SOL_SOCKET, SO_REUSEADDR, one, 4))
		TRY("setsockopt_sndbuf", CALL(setsockopt, tcp, SOL_SOCKET, SO_SNDBUF, one, 4))
		TRY("shutdown", CALL(shutdown, tcp, SHUT_RDWR))
		TRY("signalfd4", CALL(signalfd4, -1, &set, 8, QUICK))
		TRY("socket", CALL(socket, AF_INET, SOCK_STREAM | QUICK, 0))
		TRY("statx", CALL(statx, AT_FDCWD, NOWHERE, 0, 0xfff, room))
		TRY("sync_file_range", CALL(sync_file_range, event, 0, 0, 1))
		TRY("unlinkat", CALL(unlinkat, AT_FDCWD, NOWHERE, 0))
		TRY("write", CALL(write, event, one, 8))
		if (!known) printf("%-22s REFUSED: this program can't make it\n", name), refused++;
	}
	printf("\nverdict: %s calls=%d refused=%d\n", refused || !tried ? "refused" : "allowed", tried, refused);
	return refused || !tried;
}
