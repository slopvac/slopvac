/*
 * Run one command from a small parent and report its wall time, wait status
 * and peak RSS on stdout as "<elapsed_ns> <wait_status> <ru_maxrss>".
 *
 * Usage: maxrss PROGRAM [ARG...]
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

int main(int argc, char **argv) {
    if (argc < 2) {
        fputs("usage: maxrss PROGRAM [ARG...]\n", stderr);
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
    close(setup[1]);
    /* EOF: the exec succeeded, or the child died before it could report. */
    int child_errno;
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
    if (got == (ssize_t)sizeof child_errno) {
        fprintf(stderr, "maxrss: cannot start %s: %s\n", argv[1], strerror(child_errno));
        return 2;
    }
    if (got != 0) {
        fputs("maxrss: lost the child's start-up report\n", stderr);
        return 2;
    }
    long long elapsed = (long long)(end.tv_sec - start.tv_sec) * 1000000000LL
                        + (end.tv_nsec - start.tv_nsec);
    printf("%lld %d %ld\n", elapsed, status, usage.ru_maxrss);
    return 0;
}
