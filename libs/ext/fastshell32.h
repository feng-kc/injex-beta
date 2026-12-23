// 手写最小 C 头：供 injex bindgen 生成 fastshell32.ix。
// ShellExecuteA 打开文件/URL；SHELLEXECUTEINFOA / ShellExecuteExA 为声明面
// （SHDocVw 相关 COM 入口本轮只做声明，不链接、不调用）。
#pragma once
#define SW_HIDE 0
#define SW_SHOWNORMAL 1
#define SW_SHOW 5

struct SHELLEXECUTEINFOA {
    unsigned long cbSize;
    unsigned long fMask;
    long long hwnd;
    const char *lpVerb;
    const char *lpFile;
    const char *lpParameters;
    const char *lpDirectory;
    int nShow;
    long long hInstApp;
};

long long ShellExecuteA(long long hwnd, const char *operation, const char *file, const char *parameters, const char *directory, int show_cmd);
int ShellExecuteExA(struct SHELLEXECUTEINFOA *info);
