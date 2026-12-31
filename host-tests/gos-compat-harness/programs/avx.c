// Needs AVX.  Two threads and a signal handler use the same ymm registers.
#include <stdio.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <pthread.h>
#include <signal.h>
#endif

static volatile int hits;

static void clobber(void) {
    __asm__ volatile("vpcmpeqd %%ymm0, %%ymm0, %%ymm0\n vmovdqa %%ymm0, %%ymm7\n vmovdqa %%ymm0, %%ymm15" ::: "xmm0", "xmm7", "xmm15");
    hits++;
}

// Keep `v` in ymm7 and ymm15 for a while; `fault` runs the handler in between.
static int keeps(long long v, long long rounds, int fault) {
    long long in[4] = {v, v + 1, v + 2, v + 3}, a[4], b[4];
    __asm__ volatile(
        "vmovdqu (%1), %%ymm7\n vmovdqu (%1), %%ymm15\n"
        "test %k4, %k4\n jz 1f\n int3\n"
        "1: dec %0\n jnz 1b\n"
        "vmovdqu %%ymm7, (%2)\n vmovdqu %%ymm15, (%3)"
        : "+r"(rounds) : "r"(in), "r"(a), "r"(b), "r"(fault) : "xmm7", "xmm15", "memory", "cc");
    int good = 1;
    for (int i = 0; i < 4; i++) good &= a[i] == in[i] && b[i] == in[i];
    return good;
}

static int good[2];

static void work(int n) {
    good[n] = 1;
    for (int i = 0; i < 20; i++) good[n] &= keeps(n * 1000 + 1000, 3000000, 0);
}

#ifdef _WIN32
static DWORD WINAPI thread(void *n) { work((int)(size_t)n); return 0; }
static LONG CALLBACK handler(EXCEPTION_POINTERS *e) {
    clobber();
    e->ContextRecord->Rip++;
    return EXCEPTION_CONTINUE_EXECUTION;
}
#else
static void *thread(void *n) { work((int)(size_t)n); return 0; }
static void handler(int n) { (void)n; clobber(); }
#endif

int main(void) {
    printf("avx %d avx2 %d\n", !!__builtin_cpu_supports("avx"), !!__builtin_cpu_supports("avx2"));
#ifdef _WIN32
    HANDLE t[2];
    for (int i = 0; i < 2; i++) t[i] = CreateThread(0, 0, thread, (void *)(size_t)i, 0, 0);
    WaitForMultipleObjects(2, t, TRUE, INFINITE);
#else
    pthread_t t[2];
    for (int i = 0; i < 2; i++) pthread_create(&t[i], 0, thread, (void *)(size_t)i);
    for (int i = 0; i < 2; i++) pthread_join(t[i], 0);
#endif
    printf("threads %d %d\n", good[0], good[1]);
#ifdef _WIN32
    AddVectoredExceptionHandler(1, handler);
#else
    signal(SIGTRAP, handler);
#endif
    int kept = keeps(77, 10, 1);
    printf("handler %d kept %d\n", hits, kept);
}
