/* Root launcher for the portable Nuvio GTK4 bundle.
 *
 * Starts bin\nuvio-gtk4.exe next to itself with the same arguments and working directory.
 * The real executable must stay in bin\ so the GTK runtime prefix (parent of the directory
 * holding libgdk_pixbuf-2.0-0.dll) resolves to the bundle root; this launcher only gives the
 * folder a double-clickable icon at the top level.
 */
#include <windows.h>
#include <wchar.h>

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE previous, PWSTR command_line, int show) {
    (void)instance;
    (void)previous;
    (void)show;

    wchar_t self[MAX_PATH * 4];
    DWORD len = GetModuleFileNameW(NULL, self, (DWORD)(sizeof(self) / sizeof(self[0])));
    if (len == 0 || len >= sizeof(self) / sizeof(self[0])) return 1;
    wchar_t *slash = wcsrchr(self, L'\\');
    if (!slash) return 1;
    *slash = L'\0';

    wchar_t dir[MAX_PATH * 4 + 16];
    wchar_t target[MAX_PATH * 4 + 32];
    if (swprintf(dir, sizeof(dir) / sizeof(dir[0]), L"%ls\\bin", self) < 0) return 1;
    if (swprintf(target, sizeof(target) / sizeof(target[0]), L"%ls\\nuvio-gtk4.exe", dir) < 0) return 1;

    wchar_t command[MAX_PATH * 8 + 8192];
    if (swprintf(command, sizeof(command) / sizeof(command[0]), L"\"%ls\" %ls",
                 target, command_line ? command_line : L"") < 0) {
        return 1;
    }

    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    ZeroMemory(&si, sizeof(si));
    si.cb = sizeof(si);
    ZeroMemory(&pi, sizeof(pi));
    if (!CreateProcessW(target, command, NULL, NULL, FALSE, 0, NULL, dir, &si, &pi)) return 1;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return 0;
}
