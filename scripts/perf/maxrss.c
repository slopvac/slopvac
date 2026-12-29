/*
 * Run one command from a small parent and report its wall time, wait status
 * and peak RSS on stdout as "<elapsed_ns> <wait_status> <ru_maxrss>".
 *
 * Usage: maxrss [--io] PROGRAM [ARG...]
 *
 * With --io the shim also prints a second line, "io <read_chars> <write_chars>": the
 * bytes the command and every descendant it waited for read and wrote through read and
 * write calls. Linux only. The kernel adds a reaped child's counters to its parent's
 * /proc/self/io, so the shim reads its own before the fork and after the wait. The
 * kernel counts the bytes the first read returned before the second read, so the shim
 * takes them off the difference, and its own reads of /proc do not count.
 *
 * PROGRAM is a path; the shim runs it with execv and never searches PATH or
 * falls back to /bin/sh. The command's stdout and stderr go to /dev/null.
 *
 * On Linux a child's ru_maxrss keeps the high-water mark of the process that
 * forked it, from before exec. binary_bench.py runs commands through this
 * shim so the forking parent is this program, not the Python interpreter.
 *
 * If the child cannot redirect its output or exec PROGRAM, it sends errno
 * back through a close-on-exec pipe, and the shim exits 2 with a message on
 * stderr. When the pipe closes with no report, either the exec succeeded or
 * the child died before it could report, for example from a signal; the shim
 * then exits 0 and prints the child's wait status and usage as they are.
 */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static void report_errno(int fd) {
    int err = errno;
    ssize_t written;
    do {
        written = write(fd, &err, sizeof err);
    } while (written < 0 && errno == EINTR);
    _exit(127);
}

static int close_on_exec(int fd) {
    int flags = fcntl(fd, F_GETFD);
    return flags < 0 ? -1 : fcntl(fd, F_SETFD, flags | FD_CLOEXEC);
}

/*
 * Read rchar and wchar from /proc/self/io with read(2) only, so the bytes this read
 * adds to rchar are the bytes it returns: *cost.
 */
static int read_io(long long *read_chars, long long *write_chars, long long *cost) {
    int fd = open("/proc/self/io", O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return -1;
    }
    char text[512];
    size_t used = 0;
    ssize_t got;
    do {
        got = read(fd, text + used, sizeof text - 1 - used);
        if (got > 0) {
            used += (size_t)got;
        }
    } while ((got > 0 && used < sizeof text - 1) || (got < 0 && errno == EINTR));
    close(fd);
    text[used] = '\0';
    *cost = (long long)used;
    const char *rchar = strstr(text, "rchar: ");
    const char *wchar = strstr(text, "wchar: ");
    if (got < 0 || rchar == NULL || wchar == NULL ||
        sscanf(rchar, "rchar: %lld", read_chars) != 1 ||
        sscanf(wchar, "wchar: %lld", write_chars) != 1) {
        return -1;
    }
    return 0;
}

/* The command's counts: the read after the wait less the one before the fork. */
static int print_io(const long long base[3]) {
    long long read_chars = 0, write_chars = 0, cost = 0;
    if (read_io(&read_chars, &write_chars, &cost) < 0) {
        return -1;
    }
    printf("io %lld %lld\n", read_chars - base[0] - base[2], write_chars - base[1]);
    return 0;
}

/* True, with a message, when the start-up pipe reported an error or broke. */
static int start_failed(ssize_t got, int child_errno, const char *program) {
    if (got == (ssize_t)sizeof child_errno) {
        fprintf(stderr, "maxrss: cannot start %s: %s\n", program, strerror(child_errno));
        return 1;
    }
    if (got != 0) {
        fputs("maxrss: lost the child's start-up report\n", stderr);
        return 1;
    }
    return 0;
}

static void run_child(const int setup[2], char **argv) {
    close(setup[0]);
    int null = open("/dev/null", O_WRONLY);
    if (null < 0 || dup2(null, STDOUT_FILENO) < 0 || dup2(null, STDERR_FILENO) < 0) {
        report_errno(setup[1]);
    }
    if (null > STDERR_FILENO) {
        close(null);
    }
    execv(argv[1], argv + 1);
    report_errno(setup[1]);
}

int main(int argc, char **argv) {
    int want_io = argc > 1 && strcmp(argv[1], "--io") == 0;
    if (want_io) {
        argc--;
        argv++;
    }
    if (argc < 2) {
        fputs("usage: maxrss [--io] PROGRAM [ARG...]\n", stderr);
        return 2;
    }
    long long base[3] = {0, 0, 0};
    if (want_io && read_io(&base[0], &base[1], &base[2]) < 0) {
        fputs("maxrss: cannot read /proc/self/io\n", stderr);
        return 2;
    }
    int setup[2];
    if (pipe(setup) < 0 || close_on_exec(setup[0]) < 0 || close_on_exec(setup[1]) < 0) {
        perror("maxrss: pipe");
        return 2;
    }
    struct timespec start, end;
    clock_gettime(CLOCK_MONOTONIC, &start);
    pid_t pid = fork();
    if (pid < 0) {
        perror("maxrss: fork");
        return 2;
    }
    if (pid == 0) {
        run_child(setup, argv);
    }
    close(setup[1]);
    /* EOF: the exec succeeded, or the child died before it could report. */
    int child_errno = 0;
    ssize_t got;
    do {
        got = read(setup[0], &child_errno, sizeof child_errno);
    } while (got < 0 && errno == EINTR);
    close(setup[0]);
    int status;
    struct rusage usage;
    pid_t waited;
    do {
        waited = wait4(pid, &status, 0, &usage);
    } while (waited < 0 && errno == EINTR);
    if (waited < 0) {
        perror("maxrss: wait4");
        return 2;
    }
    clock_gettime(CLOCK_MONOTONIC, &end);
    if (start_failed(got, child_errno, argv[1])) {
        return 2;
    }
    long long elapsed = (long long)(end.tv_sec - start.tv_sec) * 1000000000LL
                        + (end.tv_nsec - start.tv_nsec);
    printf("%lld %d %ld\n", elapsed, status, usage.ru_maxrss);
    if (want_io && print_io(base) < 0) {
        fputs("maxrss: cannot read /proc/self/io\n", stderr);
        return 2;
    }
    return 0;
}
