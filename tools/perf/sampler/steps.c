// Counts the instructions that a program runs, function by function, one step at a time.
//
//	steps NAMES OUT PROGRAM [ARGUMENTS]
//
// The program runs with this process's PID, and a child of it traces it. At first it runs freely. After SIGUSR1 to the child, whose PID is in OUT.pid, each thread goes on one
// instruction at a time, and SIGUSR2 ends that and writes OUT. NAMES has a line for each function: its address and its length in hex. OUT has lines
// "f INDEX OWN WITH-CALLEES CALLS", "e CALLER CALLEE WITH-CALLEES CALLS" and "s NUMBER FUNCTION COUNT" for system calls, and "a ADDRESS COUNT" for each instruction.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <signal.h>
#include <stddef.h>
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

enum { THREADS = 256, DEEP = 512, EDGES = 1 << 20 };
struct frame { int32_t function; uint64_t entered; };
struct thread { pid_t id; int depth, last; uint64_t rip, steps; int fresh; struct frame stack[DEEP]; };
static struct thread threads[THREADS];
static int count;
static pid_t program;
static uint64_t base, first, last;
static int32_t *owner;           // of each byte of the code
static uint8_t *code;
static uint32_t *hits;
static uint64_t *own, *whole, *calls, *starts;
static int functions;
static struct edge { int32_t from, to; uint64_t whole, calls; } edges[EDGES];
static struct { int32_t function; uint32_t number; uint64_t count; } syscalls[4096];
static int kinds;
static volatile sig_atomic_t wanted, stop_wanted;
static void begin(int s) { (void)s; wanted = 1; }
static void finish(int s) { (void)s; stop_wanted = 1; }
static void fail(const char *what) { perror(what); _exit(1); }

static struct thread *find(pid_t id) {
	for (int i = 0; i < count; i++) if (threads[i].id == id) return &threads[i];
	if (count == THREADS) fail("too many threads");
	threads[count] = (struct thread){.id = id, .fresh = 1};
	return &threads[count++];
}
static void drop(pid_t id) {
	for (int i = 0; i < count; i++) if (threads[i].id == id) { threads[i] = threads[--count]; return; }
}
static struct edge *edge(int32_t from, int32_t to) {
	uint32_t at = ((uint32_t)from * 2654435761u ^ (uint32_t)to * 40503u) % EDGES;
	while (edges[at].calls && (edges[at].from != from || edges[at].to != to)) at = (at + 1) % EDGES;
	edges[at].from = from, edges[at].to = to;
	return &edges[at];
}
static void leave(struct thread *t) {
	struct frame *f = &t->stack[--t->depth];
	uint64_t spent = t->steps - f->entered;
	int again = 0;
	for (int i = 0; i < t->depth; i++) again |= t->stack[i].function == f->function;
	if (!again) whole[f->function] += spent;
	if (t->depth) edge(t->stack[t->depth - 1].function, f->function)->whole += spent;
}
static void enter(struct thread *t, int32_t function) {
	if (t->depth == DEEP) return;
	if (t->depth) edge(t->stack[t->depth - 1].function, function)->calls++;
	calls[function]++;
	t->stack[t->depth++] = (struct frame){function, t->steps};
}
static void step(struct thread *t) {
	errno = 0;
	uint64_t rip = (uint64_t)ptrace(PTRACE_PEEKUSER, t->id, offsetof(struct user_regs_struct, rip), 0);
	if (errno) return;
	int32_t now = rip >= first && rip < last ? owner[rip - first] : 0;
	if (t->fresh) { t->fresh = 0; t->depth = 0; enter(t, now); }
	else {
		// The instruction at t->rip has just run.
		int32_t before = t->rip >= first && t->rip < last ? owner[t->rip - first] : 0;
		const uint8_t *text = t->rip >= first && t->rip < last ? &code[t->rip - first] : (const uint8_t *)"\0\0\0";
		int is_call = text[0] == 0xe8 || (text[0] == 0xff && (text[1] >> 3 & 7) == 2) || (text[0] == 0x41 && text[1] == 0xff && (text[2] >> 3 & 7) == 2);
		if (now != before || (is_call && rip == starts[now] + first)) {
			if (rip - first == starts[now] || is_call) {
				if (!is_call && t->depth) leave(t); // a jump at the end
				enter(t, now);
			} else {
				int i = t->depth - 1;
				while (i >= 0 && t->stack[i].function != now) i--;
				if (i >= 0) while (t->depth - 1 > i) leave(t);
				else { while (t->depth) leave(t); enter(t, now); }
			}
		} else if (text[0] == 0xc3 && t->depth > 1 && t->stack[t->depth - 2].function == now) leave(t);
	}
	t->rip = rip;
	t->steps++;
	own[now]++;
	if (rip >= first && rip < last) {
		hits[rip - first]++;
		if (code[rip - first] == 0x0f && code[rip - first + 1] == 0x05) {
			uint32_t number = (uint32_t)ptrace(PTRACE_PEEKUSER, t->id, offsetof(struct user_regs_struct, rax), 0);
			int32_t by = t->depth > 1 ? t->stack[t->depth - 2].function : now;
			int i = 0;
			while (i < kinds && (syscalls[i].function != by || syscalls[i].number != number)) i++;
			if (i == kinds && kinds < 4096) kinds++, syscalls[i].function = by, syscalls[i].number = number;
			syscalls[i].count++;
		}
	}
}
static void find_code(void) {
	char path[64], line[512];
	snprintf(path, sizeof path, "/proc/%d/maps", program);
	FILE *maps = fopen(path, "r");
	if (!maps) fail("maps");
	while (fgets(line, sizeof line, maps)) {
		uint64_t low, high, offset; char rights[5];
		if (sscanf(line, "%lx-%lx %4s %lx", &low, &high, rights, &offset) != 4 || !strchr(line, '/')) continue;
		if (!base) base = low - offset;
		if (rights[2] == 'x') { if (!first) first = low; last = high; }
	}
	fclose(maps);
}
static void load(const char *names) {
	uint64_t size = last - first;
	owner = calloc(size, 4), code = calloc(size + 16, 1), hits = calloc(size, 4);
	struct iovec to = {code, size}, from = {(void *)first, size};
	if (process_vm_readv(program, &to, 1, &from, 1, 0) != (ssize_t)size) fail("code");
	FILE *file = fopen(names, "r");
	if (!file) fail(names);
	uint64_t at, length;
	functions = 1;
	starts = calloc(1 << 20, 8);
	while (fscanf(file, "%lx %lx%*[^\n]", &at, &length) == 2) {
		at += base;
		for (uint64_t i = at; i < at + length; i++) if (i >= first && i < last) owner[i - first] = functions;
		starts[functions++] = at - first;
	}
	fclose(file);
	own = calloc(functions, 8), whole = calloc(functions, 8), calls = calloc(functions, 8);
}
static void write_out(const char *path) {
	for (int i = 0; i < count; i++) while (threads[i].depth) leave(&threads[i]);
	char other[4096]; snprintf(other, sizeof other, "%s.new", path);
	FILE *out = fopen(other, "w");
	if (!out) fail(path);
	for (int i = 0; i < functions; i++) if (calls[i]) fprintf(out, "f %d %lu %lu %lu\n", i, own[i], whole[i], calls[i]);
	for (int i = 0; i < EDGES; i++) if (edges[i].calls) fprintf(out, "e %d %d %lu %lu\n", edges[i].from, edges[i].to, edges[i].whole, edges[i].calls);
	for (int i = 0; i < kinds; i++) fprintf(out, "s %u %d %lu\n", syscalls[i].number, syscalls[i].function, syscalls[i].count);
	for (uint64_t i = 0; i < last - first; i++) if (hits[i]) fprintf(out, "a %lx %u\n", i + first - base, hits[i]);
	fclose(out);
	rename(other, path);
	memset(own, 0, functions * 8), memset(whole, 0, functions * 8), memset(calls, 0, functions * 8);
	memset(edges, 0, sizeof edges), memset(hits, 0, (last - first) * 4);
	kinds = 0;
}
static void trace(char **words, int ready) {
	char path[4096]; snprintf(path, sizeof path, "%s.pid", words[2]);
	FILE *file = fopen(path, "w"); if (!file) fail(path);
	fprintf(file, "%d\n", getpid()); fclose(file);
	struct sigaction a = {.sa_handler = begin}; sigaction(SIGUSR1, &a, 0);
	a.sa_handler = finish; sigaction(SIGUSR2, &a, 0);
	if (ptrace(PTRACE_SEIZE, program, 0, PTRACE_O_TRACECLONE | PTRACE_O_TRACEEXEC)) fail("ptrace");
	find(program);
	if (write(ready, "", 1) != 1) fail("write");
	close(ready);
	int stepping = 0;
	// On the core of the traced threads, so that a step needn't wake another one.
	char *core = getenv("CORE_OF");
	if (core) { cpu_set_t cpus; CPU_ZERO(&cpus); CPU_SET(atoi(core), &cpus); sched_setaffinity(0, sizeof cpus, &cpus); }
	for (;;) {
		if (wanted) {
			wanted = 0;
			if (!owner) { find_code(); load(words[1]); }
			for (int i = 0; i < count; i++) threads[i].fresh = 1, threads[i].depth = 0, threads[i].steps = 0, ptrace(PTRACE_INTERRUPT, threads[i].id, 0, 0);
			stepping = 1;
		}
		if (stop_wanted) { stop_wanted = 0; if (stepping) { stepping = 0; write_out(words[2]);} }
		int status;
		pid_t id = waitpid(-1, &status, __WALL);
		if (id < 0) { if (errno == EINTR) continue; fail("waitpid"); }
		if (WIFEXITED(status) || WIFSIGNALED(status)) { drop(id); if (id == program) _exit(0); continue; }
		struct thread *t = find(id);
		int event = status >> 16, signal = WSTOPSIG(status);
		if (event) signal = 0;
		else if (signal == SIGTRAP) signal = 0;
		if (stepping && signal == 0) step(t);
		ptrace(stepping ? PTRACE_SINGLESTEP : PTRACE_CONT, id, 0, signal);
	}
}
int main(int size, char **words) {
	if (size < 4) return fprintf(stderr, "steps NAMES OUT PROGRAM [ARGUMENTS]\n"), 2;
	int go[2], ready[2]; char byte = 0;
	program = getpid();
	if (pipe2(go, O_CLOEXEC) || pipe2(ready, O_CLOEXEC)) fail("pipe");
	pid_t tracer = fork();
	if (tracer < 0) fail("fork");
	if (!tracer) {
		prctl(PR_SET_PDEATHSIG, SIGKILL);
		if (read(go[0], &byte, 1) != 1) fail("read");
		trace(words, ready[1]);
	}
	close(ready[1]);
	if (prctl(PR_SET_PTRACER, tracer) && errno != EINVAL) fail("prctl");
	if (write(go[1], &byte, 1) != 1 || read(ready[0], &byte, 1) != 1) fail("no tracer");
	execv(words[3], words + 3);
	fail(words[3]);
}
