// Processes, pipes, signals and terminals on Linux.
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t hits;
static sigjmp_buf back;
static void hit(int s) { hits += s; }
static void crash(int s, siginfo_t *i, void *c) { siglongjmp(back, 1 + (i->si_addr == (void *)8)); }
static void *thread(void *p) { return (char *)p + 1; }

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "crash")) return *(volatile int *)8;
    if (argc > 1 && !strcmp(argv[1], "spin")) for (;;) hits++;
    if (argc > 1 && !strcmp(argv[1], "eat")) for (size_t n = 0;; n += 1 << 20) memset(malloc(1 << 20), 1, 1 << 20);
    int p[2], status;
    pipe(p);
    pid_t child = fork();
    if (!child) {
        close(p[0]);
        dup2(p[1], 1);
        execlp("/proc/self/exe", "posix", "crash", NULL);
        _exit(9);
    }
    close(p[1]);
    char b[64];
    printf("read %zd\n", read(p[0], b, sizeof b));
    waitpid(child, &status, 0);
    printf("child signal %d\n", WIFSIGNALED(status) ? WTERMSIG(status) : -1);
    if (!(child = fork())) exit(11);
    wait(&status);
    printf("child code %d\n", WEXITSTATUS(status));

    signal(SIGUSR1, hit);
    raise(SIGUSR1);
    printf("hits %d\n", hits);
    struct sigaction a = {.sa_sigaction = crash, .sa_flags = SA_SIGINFO};
    sigaction(SIGSEGV, &a, 0);
    int r = sigsetjmp(back, 1);
    if (!r) *(volatile int *)8 = 1;
    printf("recovered %d\n", r);

    pthread_t t;
    void *v;
    pthread_create(&t, 0, thread, (void *)4);
    pthread_join(t, &v);
    printf("thread %p\n", v);

    char *m = mmap(0, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    m[5000] = 3;
    if (!(child = fork())) {
        m[5000] = 4;
        exit(0);
    }
    wait(0);
    printf("own memory %d\n", m[5000]);

    struct pollfd f = {0, POLLIN, 0};
    struct timespec before, after;
    clock_gettime(CLOCK_MONOTONIC, &before);
    printf("poll %d\n", poll(&f, 1, 30));
    clock_gettime(CLOCK_MONOTONIC, &after);
    printf("waited %d\n", (after.tv_sec - before.tv_sec) * 1000000000 + after.tv_nsec - before.tv_nsec >= 30000000);
    int fd = open("/apps/x", O_CREAT | O_WRONLY, 0644);
    printf("denied %d\n", fd < 0 && errno == EACCES);
    struct termios raw;
    tcgetattr(0, &raw);
    cfmakeraw(&raw);
    raw.c_oflag |= OPOST;
    tcsetattr(0, TCSANOW, &raw);
    printf("key? ");
    fflush(stdout);
    char k;
    read(0, &k, 1);
    printf("%d\n", k);
    return 0;
}
