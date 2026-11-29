/*
 * Run one command from a small parent and report its wall time, wait status
 * and peak RSS on stdout as "<elapsed_ns> <wait_status> <ru_maxrss>".
 *
 * Usage: maxrss PROGRAM [ARG...]
 *
 * On Linux a child's ru_maxrss keeps the high-water mark of the process that
 * forked it, from before exec. binary_bench.py runs commands through this
 * shim so the forking parent is this program, not the Python interpreter.
 * The command's stdout and stderr go to /dev/null.
 */
#include <fcntl.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2) {
        fputs("usage: maxrss PROGRAM [ARG...]\n", stderr);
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
        int null = open("/dev/null", O_WRONLY);
        if (null < 0 || dup2(null, STDOUT_FILENO) < 0 || dup2(null, STDERR_FILENO) < 0) {
            _exit(127);
        }
        if (null > STDERR_FILENO) {
            close(null);
        }
        execvp(argv[1], argv + 1);
        _exit(127);
    }
    int status;
    struct rusage usage;
    if (wait4(pid, &status, 0, &usage) < 0) {
        perror("maxrss: wait4");
        return 2;
    }
    clock_gettime(CLOCK_MONOTONIC, &end);
    long long elapsed = (long long)(end.tv_sec - start.tv_sec) * 1000000000LL
                        + (end.tv_nsec - start.tv_nsec);
    printf("%lld %d %ld\n", elapsed, status, usage.ru_maxrss);
    return 0;
}
