// A disk that takes its time, and a clock that is ahead. For LD_PRELOAD.
//
// Every fdatasync and fsync waits up to SLOW_SYNC_US microseconds longer than it would, or at least LEAST_SYNC_US, and as long as the file SYNC_GATE is
// there. What was written but not yet synced, and what waits to be written, is then what a kill hits. The time of day is CLOCK_AHEAD_S seconds later.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

static long number(const char *name) {
    const char *text = getenv(name);
    return text ? atol(text) : 0;
}

static void take_time(void) {
    long most = number("SLOW_SYNC_US"), least = number("LEAST_SYNC_US");
    const char *gate = getenv("SYNC_GATE");
    if (most > 0) usleep((unsigned)random() % (unsigned)most);
    if (least > 0) usleep((unsigned)least);
    while (gate && access(gate, F_OK) == 0) usleep(1000);
}

int fdatasync(int file) {
    static int (*real)(int);
    if (!real) real = dlsym(RTLD_NEXT, "fdatasync");
    take_time();
    return real(file);
}

int fsync(int file) {
    static int (*real)(int);
    if (!real) real = dlsym(RTLD_NEXT, "fsync");
    take_time();
    return real(file);
}

int clock_gettime(clockid_t clock, struct timespec *time) {
    static int (*real)(clockid_t, struct timespec *);
    if (!real) real = dlsym(RTLD_NEXT, "clock_gettime");
    int status = real(clock, time);
    if (status == 0 && (clock == CLOCK_REALTIME || clock == CLOCK_BOOTTIME)) time->tv_sec += number("CLOCK_AHEAD_S");
    return status;
}
