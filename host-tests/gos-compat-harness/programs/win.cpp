// Win32, C++ exceptions, a DLL of its own, and a child process.
#include <windows.h>
#include <stdio.h>
#include <map>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

extern "C" __declspec(dllimport) int triple(int);

static HANDLE ready;
static volatile LONG total;
static CRITICAL_SECTION lock;
static thread_local int mine = 7;

static DWORD WINAPI worker(void *p) {
    for (int i = 0; i < 1000; i++) {
        EnterCriticalSection(&lock);
        total++;
        LeaveCriticalSection(&lock);
    }
    if ((INT_PTR)p == 3) SetEvent(ready);
    return 5;
}

struct Guard {
    ~Guard() { puts("guard gone"); }
};

static void thrower(int depth) {
    Guard g;
    if (depth == 0) throw std::runtime_error("deep");
    thrower(depth - 1);
}

static LONG CALLBACK skip(EXCEPTION_POINTERS *e) {
    if (e->ExceptionRecord->ExceptionCode != 0xE0000001) return EXCEPTION_CONTINUE_SEARCH;
    printf("vectored %llu\n", (unsigned long long)e->ExceptionRecord->ExceptionInformation[0]);
    return EXCEPTION_CONTINUE_EXECUTION;
}

static void child(const wchar_t *self) {
    HANDLE r, w;
    SECURITY_ATTRIBUTES a = {sizeof a, 0, TRUE};
    CreatePipe(&r, &w, &a, 0);
    STARTUPINFOW s = {};
    s.cb = sizeof s;
    s.dwFlags = STARTF_USESTDHANDLES;
    s.hStdOutput = w;
    s.hStdError = w;
    PROCESS_INFORMATION p;
    std::wstring line = L"\"" + std::wstring(self) + L"\" child \"two words\"";
    if (!CreateProcessW(0, &line[0], 0, 0, TRUE, 0, 0, 0, &s, &p)) {
        printf("no child: %lu\n", GetLastError());
        return;
    }
    CloseHandle(w);
    std::string text;
    char b[16];
    DWORD n;
    while (ReadFile(r, b, sizeof b, &n, 0) && n) text.append(b, n);
    WaitForSingleObject(p.hProcess, INFINITE);
    GetExitCodeProcess(p.hProcess, &n);
    printf("child said %d bytes, code %lu: %s", (int)text.size(), n, text.c_str());
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "child")) {
        printf("i am %s\n", argv[2]);
        return 42;
    }
    if (argc > 1 && !strcmp(argv[1], "crash")) return *(volatile int *)8;
    if (argc > 1 && !strcmp(argv[1], "uncaught")) thrower(0);
    HANDLE out = GetStdHandle(STD_OUTPUT_HANDLE);
    DWORD n;
    const wchar_t *text = L"\x4f60\x597d\r\n";
    WriteConsoleW(out, text, lstrlenW(text), &n, 0);
    wchar_t self[260];
    GetModuleFileNameW(0, self, 260);
    printf("exe %ls\n", self);

    InitializeCriticalSection(&lock);
    ready = CreateEventW(0, 0, 0, 0);
    HANDLE t[4];
    for (int i = 0; i < 4; i++) t[i] = CreateThread(0, 0, worker, (void *)(INT_PTR)i, 0, 0);
    printf("event %lu\n", WaitForSingleObject(ready, 5000));
    printf("all %lu\n", WaitForMultipleObjects(4, t, TRUE, INFINITE));
    GetExitCodeThread(t[0], &n);
    printf("total %ld code %lu\n", total, n);
    printf("timeout %lu\n", WaitForSingleObject(ready, 30));
    std::thread([] { printf("own %d\n", ++mine); }).join();
    printf("mine %d\n", mine);

    HANDLE f = CreateFileW(L"C:\\home\\win\\Mixed.txt", GENERIC_WRITE, 0, 0, CREATE_ALWAYS, 0, 0);
    WriteFile(f, "abc\r\n", 5, &n, 0);
    CloseHandle(f);
    WIN32_FIND_DATAW d;
    HANDLE h = FindFirstFileW(L"C:\\home\\win\\*.txt", &d);
    do printf("found %ls %lu\n", d.cFileName, d.nFileSizeLow); while (FindNextFileW(h, &d));
    FindClose(h);
    printf("any case %d\n", GetFileAttributesW(L"mixed.TXT") != INVALID_FILE_ATTRIBUTES);
    f = CreateFileW(L"C:\\apps\\x.txt", GENERIC_WRITE, 0, 0, CREATE_ALWAYS, 0, 0);
    printf("denied %d %lu\n", f == INVALID_HANDLE_VALUE, GetLastError());

    try {
        thrower(2);
    } catch (const std::exception &e) {
        printf("caught %s\n", e.what());
    }
    AddVectoredExceptionHandler(1, skip);
    ULONG_PTR v = 9;
    RaiseException(0xE0000001, 0, 1, &v);
    printf("dll %d\n", triple(14));
    HMODULE m = GetModuleHandleW(L"triple.dll");
    printf("by name %d\n", ((int (*)(int))(void *)GetProcAddress(m, "triple"))(5));
    child(self);
    std::map<std::string, int> words;
    for (auto w : {"b", "a", "b"}) words[w]++;
    for (auto &[k, c] : words) printf("%s=%d\n", k.c_str(), c);
    return 0;
}
