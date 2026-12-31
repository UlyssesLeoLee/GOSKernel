#include <windows.h>
#include <stdio.h>
__declspec(dllexport) int triple(int v) { return 3 * v; }
BOOL WINAPI DllMain(HINSTANCE h, DWORD why, void *p) {
    if (why == DLL_PROCESS_ATTACH) puts("dll here");
    return TRUE;
}
