/* The clock of one process, set by somebody: the first 8 bytes of the file $CLOCK_FILE are how many seconds it is ahead. Only for programs that get the time from the C library, as rustc's do.
 * With $CLOCK_FILES whatever gets its name from the process has that time too, as if all of the machine had gone on. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

int clock_gettime(clockid_t which, struct timespec *now) {
    static int (*real)(clockid_t, struct timespec *);
    static volatile long *ahead;
    if (!real) {
        real = dlsym(RTLD_NEXT, "clock_gettime");
        const char *path = getenv("CLOCK_FILE");
        int file = path ? open(path, O_RDONLY | O_CLOEXEC) : -1;
        void *place = file < 0 ? MAP_FAILED : mmap(0, 8, PROT_READ, MAP_SHARED, file, 0);
        if (place != MAP_FAILED) ahead = place;
    }
    int done = real(which, now);
    if (!done && which == CLOCK_REALTIME && ahead) now->tv_sec += *ahead;
    return done;
}

static int dated(int done, const char *path) {
    struct timespec times[2];
    if (!done && getenv("CLOCK_FILES") && !clock_gettime(CLOCK_REALTIME, &times[0])) {
        times[1] = times[0];
        utimensat(AT_FDCWD, path, times, 0);
    }
    return done;
}

int rename(const char *from, const char *to) {
    return dated(renameat(AT_FDCWD, from, AT_FDCWD, to), to);
}

int linkat(int old, const char *from, int new, const char *to, int flags) {
    static int (*real)(int, const char *, int, const char *, int);
    if (!real) real = dlsym(RTLD_NEXT, "linkat");
    int done = real(old, from, new, to, flags);
    return new == AT_FDCWD ? dated(done, to) : done;
}
