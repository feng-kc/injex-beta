// 手写最小 C 头：供 injex bindgen 生成 fastgdi.ix。
// 窗口内真正画字的 GDI 最小面（A 系列 ASCII；TextOutW 留挂账）。
#pragma once
#define TRANSPARENT 1
#define OPAQUE 2

struct POINT { int x; int y; };
struct RECT { int left; int top; int right; int bottom; };

struct PAINTSTRUCT {
    long long hdc;
    int fErase;
    struct RECT rcPaint;
    int fRestore;
    int fIncUpdate;
    unsigned char rgbReserved[32];
};

long long BeginPaint(long long hwnd, struct PAINTSTRUCT *ps);
int EndPaint(long long hwnd, const struct PAINTSTRUCT *ps);
long long GetDC(long long hwnd);
int ReleaseDC(long long hwnd, long long hdc);
int TextOutA(long long hdc, int x, int y, const char *text, int length);
