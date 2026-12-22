// For LD_PRELOAD: time is as many seconds ahead as the file $CLOCK_AHEAD says, a number of 8 bytes that may change at any time: the clock, and what has passed since the machine began
// (CLOCK_BOOTTIME, by which the server waits). A second number of 8 bytes behind that is by how much somebody has set the clock alone, forwards or back. Without it that is 0.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <time.h>

static int (*real)(clockid_t, struct timespec *);
static volatile long *ahead;

__attribute__((constructor)) static void begin(void) {
	real = (int (*)(clockid_t, struct timespec *))dlsym(RTLD_NEXT, "clock_gettime");
	const char *name = getenv("CLOCK_AHEAD");
	int file = name ? open(name, O_RDONLY) : -1;
	void *map = file < 0 ? MAP_FAILED : mmap(NULL, 2 * sizeof *ahead, PROT_READ, MAP_SHARED, file, 0);
	if (map != MAP_FAILED)
		ahead = map;
}

int clock_gettime(clockid_t which, struct timespec *time) {
	if (!real)
		begin();
	int status = real(which, time);
	int is_clock = which == CLOCK_REALTIME || which == CLOCK_REALTIME_COARSE;
	if (!status && ahead && (is_clock || which == CLOCK_BOOTTIME))
		time->tv_sec += ahead[0] + (is_clock ? ahead[1] : 0);
	return status;
}
