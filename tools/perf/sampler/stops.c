// A sampling profiler for a program that nothing can be put into: what Rattle's compiler makes is static, has no libc, and no frame pointers.
//
//	stops SAMPLES PROGRAM [ARGUMENTS]
//
// The program runs with this process's PID, and a child of it traces it. All its threads have to be on one core, as the driver puts them. A few thousand
// times a second the child looks for threads that are running, and stops one for a moment: so each sample stands for about the same time on the CPU. It writes down where the thread was, the system call if it was in one, and each word of the stack that could be an address of the
// program. ../stops.py works out from those who called whom.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/ptrace.h>
#include <sys/uio.h>
#include <sys/user.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum { THREADS = 256, WORDS = 8192, KEPT = 200 };

struct sample {
	uint64_t when; // CLOCK_MONOTONIC in ns
	uint32_t thread, words;
	int64_t call; // the system call's number, or -1
	uint64_t at;  // relative to where the program was loaded, as the next ones
	struct {
		uint32_t place, value; // the word's place above the stack pointer in words
	} stack[KEPT];
};

struct thread {
	pid_t id;
	int stat;
};

static struct thread threads[THREADS];
static int count;
static pid_t program;

static void fail(const char *what) {
	perror(what);
	_exit(1);
}

static void add(pid_t id) {
	for (int i = 0; i < count; i++)
		if (threads[i].id == id) return;
	if (count == THREADS) fail("too many threads");
	char path[64];
	snprintf(path, sizeof path, "/proc/%d/task/%d/stat", program, id);
	int file = open(path, O_RDONLY | O_CLOEXEC);
	if (file >= 0) threads[count++] = (struct thread){id, file};
}

static void drop(pid_t id) {
	for (int i = 0; i < count; i++)
		if (threads[i].id == id) {
			close(threads[i].stat);
			threads[i] = threads[--count];
			return;
		}
}

// Lets a thread go on that stopped, and says whether it stopped because it was asked to.
static int go_on(pid_t id, int status, int keep) {
	if (WIFEXITED(status) || WIFSIGNALED(status)) {
		drop(id);
		if (id == program) _exit(0);
		return 0;
	}
	add(id);
	int event = status >> 16, signal = WSTOPSIG(status);
	if (event == PTRACE_EVENT_STOP && signal == SIGTRAP) {
		if (keep) return 1;
		signal = 0;
	} else if (event) {
		signal = 0;
	}
	ptrace(PTRACE_CONT, id, 0, signal);
	return 0;
}

// Whether a thread is on the CPU or waits for it.
static int is_ready(const struct thread *thread) {
	char text[128];
	ssize_t size = pread(thread->stat, text, sizeof text - 1, 0);
	if (size <= 0) return 0;
	text[size] = 0;
	const char *end = strrchr(text, ')');
	return end && end[2] == 'R';
}

static uint64_t base, first, last; // the program's code

static void find_code(void) {
	char path[64], line[512];
	snprintf(path, sizeof path, "/proc/%d/maps", program);
	FILE *maps = fopen(path, "r");
	if (!maps) fail("maps");
	base = first = last = 0;
	while (fgets(line, sizeof line, maps)) {
		uint64_t low, high, offset;
		char rights[5];
		if (sscanf(line, "%lx-%lx %4s %lx", &low, &high, rights, &offset) != 4 || !strchr(line, '/')) continue;
		if (!base) base = low - offset;
		if (rights[2] == 'x') {
			if (!first) first = low;
			last = high;
		}
	}
	fclose(maps);
}

static void look(pid_t id, uint64_t *stack, FILE *out) {
	struct user_regs_struct registers;
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	struct sample sample = {.when = now.tv_sec * 1000000000ull + now.tv_nsec, .thread = (uint32_t)id};
	if (ptrace(PTRACE_GETREGS, id, 0, &registers)) return;
	sample.call = (int64_t)registers.orig_rax;
	sample.at = registers.rip - base;
	struct iovec to = {stack, WORDS * 8}, from = {(void *)registers.rsp, WORDS * 8};
	// Near the top of a stack there is less to read.
	ssize_t size = -1;
	for (; from.iov_len >= 512; from.iov_len /= 2)
		if ((size = process_vm_readv(program, &to, 1, &from, 1, 0)) > 0) break;
	for (ssize_t word = 0; word < size / 8 && sample.words < KEPT; word++)
		if (stack[word] >= first && stack[word] < last) {
			sample.stack[sample.words].place = (uint32_t)word;
			sample.stack[sample.words++].value = (uint32_t)(stack[word] - base);
		}
	fwrite(&sample, 32 + 8 * sample.words, 1, out);
	fflush(out);
}

static void trace(const char *path, int ready) {
	FILE *out = fopen(path, "we");
	if (!out) fail(path);
	if (ptrace(PTRACE_SEIZE, program, 0, PTRACE_O_TRACECLONE | PTRACE_O_TRACEEXEC)) fail("ptrace");
	add(program);
	if (write(ready, "", 1) != 1) fail("write");
	close(ready);
	static uint64_t stack[WORDS];
	int has_started = 0;
	for (;;) {
		struct timespec pause = {0, 200000};
		nanosleep(&pause, 0);
		int status;
		for (pid_t id; (id = waitpid(-1, &status, __WALL | WNOHANG)) > 0;) {
			if (status >> 16 == PTRACE_EVENT_EXEC) has_started = 1;
			go_on(id, status, 0);
		}
		if (!has_started) continue;
		if (has_started == 1) find_code(), has_started = 2;
		int asked = 0;
		for (int i = 0; i < count; i++) asked += is_ready(&threads[i]) && !ptrace(PTRACE_INTERRUPT, threads[i].id, 0, 0);
		// The first that stops is the one that was on the CPU. The others stop when they get there, and only go on.
		pid_t id = 0;
		while (asked && !id) {
			pid_t one = waitpid(-1, &status, __WALL);
			if (one < 0) fail("waitpid");
			if (go_on(one, status, 1)) id = one;
			else if (WIFEXITED(status) || WIFSIGNALED(status)) asked--;
		}
		if (id) {
			look(id, stack, out);
			ptrace(PTRACE_CONT, id, 0, 0);
		}
	}
}

int main(int size, char **words) {
	if (size < 3) return fprintf(stderr, "stops SAMPLES PROGRAM [ARGUMENTS]\n"), 2;
	int go[2], ready[2];
	char byte = 0;
	program = getpid();
	if (pipe2(go, O_CLOEXEC) || pipe2(ready, O_CLOEXEC)) fail("pipe");
	pid_t tracer = fork();
	if (tracer < 0) fail("fork");
	if (!tracer) {
		// With the driver, off the core that the servers are measured on. It ends when the program does.
		cpu_set_t cpus;
		CPU_ZERO(&cpus);
		for (int i = 6; i < 12; i++) CPU_SET(i, &cpus);
		sched_setaffinity(0, sizeof cpus, &cpus);
		prctl(PR_SET_PDEATHSIG, SIGKILL);
		if (read(go[0], &byte, 1) != 1) fail("read");
		trace(words[1], ready[1]);
	}
	close(ready[1]);
	// The kernel lets a process trace only its children, unless they ask for it.
	if (prctl(PR_SET_PTRACER, tracer) && errno != EINVAL) fail("prctl");
	if (write(go[1], &byte, 1) != 1 || read(ready[0], &byte, 1) != 1) fail("no tracer");
	execv(words[2], words + 2);
	fail(words[2]);
}
