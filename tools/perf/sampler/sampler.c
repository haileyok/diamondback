// A sampling profiler for one process, for where perf isn't allowed. run.sh profile puts it into our server with LD_PRELOAD.
//
// Each thread has a timer of its own on its CPU time, and gets a SIGPROF from it: one timer for the whole process wouldn't do, as its signals go to
// any thread that takes them, such as the one that waits for a SIGTERM. The kernel looks at these timers at its ticks, 1000 times a second, so a thread
// that is running at a tick gets one signal, if its timer is much shorter than that. So each sample stands for 1 ms of CPU time.
//
// The handler writes down where the thread is and who called that, by the frame pointers. A signal waits until a system call ends, so time in the kernel
// shows at the call's return address in libc. The file is shared memory, so nothing has to be written at the end. profile.py reads it.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

enum { DEPTH = 61, SAMPLES = 1 << 20 };

struct sample {
	uint64_t when; // CLOCK_MONOTONIC in ns
	uint32_t thread, depth;
	uint64_t at[DEPTH + 1]; // the innermost first
};

static struct sample *samples;
static atomic_uint used;

static void on_signal(int signal, siginfo_t *info, void *context) {
	(void)signal, (void)info;
	unsigned slot = atomic_fetch_add(&used, 1);
	if (slot >= SAMPLES) return;
	struct sample *s = &samples[slot];
	greg_t *registers = ((ucontext_t *)context)->uc_mcontext.gregs;
	uint64_t stack = registers[REG_RSP], frame = registers[REG_RBP];
	uint32_t depth = 0;
	s->at[depth++] = registers[REG_RIP];
	// Each frame has to lie above the last one, and not too far up, or it isn't one.
	while (depth < DEPTH && frame > stack && frame - stack < 1 << 18 && frame % 8 == 0) {
		s->at[depth++] = ((uint64_t *)frame)[1];
		stack = frame;
		frame = ((uint64_t *)frame)[0];
	}
	s->thread = (uint32_t)syscall(SYS_gettid);
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	s->when = now.tv_sec * 1000000000ull + now.tv_nsec;
	atomic_thread_fence(memory_order_release);
	s->depth = depth; // Last: 0 says that there is no sample here.
}

static void watch(void) {
	timer_t timer;
	struct sigevent event = {.sigev_notify = SIGEV_THREAD_ID, .sigev_signo = SIGPROF};
	event._sigev_un._tid = (int)syscall(SYS_gettid);
	struct itimerspec every = {.it_interval = {0, 20000}, .it_value = {0, 20000}};
	if (timer_create(CLOCK_THREAD_CPUTIME_ID, &event, &timer) || timer_settime(timer, 0, &every, 0)) abort();
}

__attribute__((constructor)) static void start(void) {
	const char *path = getenv("SAMPLES");
	if (!path) return;
	unsetenv("LD_PRELOAD");
	unsetenv("SAMPLES");
	int file = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
	if (file < 0 || ftruncate(file, sizeof(struct sample) * (off_t)SAMPLES)) abort();
	samples = mmap(0, sizeof(struct sample) * (size_t)SAMPLES, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
	if (samples == MAP_FAILED) abort();
	close(file);
	struct sigaction action = {.sa_sigaction = on_signal, .sa_flags = SA_SIGINFO | SA_RESTART};
	if (sigaction(SIGPROF, &action, 0)) abort();
	watch();
}

struct thread {
	void *(*run)(void *);
	void *with;
};

static void *run(void *data) {
	struct thread thread = *(struct thread *)data;
	free(data);
	watch();
	return thread.run(thread.with);
}

// Comes before libc's, so that every thread gets a timer.
int pthread_create(pthread_t *id, const pthread_attr_t *attributes, void *(*what)(void *), void *with) {
	static int (*create)(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *);
	if (!create) create = dlsym(RTLD_NEXT, "pthread_create");
	if (!samples) return create(id, attributes, what, with);
	struct thread *thread = malloc(sizeof *thread);
	*thread = (struct thread){what, with};
	return create(id, attributes, run, thread);
}
