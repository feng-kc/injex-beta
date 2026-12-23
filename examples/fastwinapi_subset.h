// fastwinapi 手写声明子集（供 bindgen 重复检验语义等价性，不替换手写版）。
#pragma once
#define WM_CLOSE 0x0010
#define WM_USER 0x0400
struct POINT { int x; int y; };
struct RECT { int left; int top; int right; int bottom; };
struct MSG { long long hwnd; unsigned int message; long long wparam; long long lparam; unsigned int time; struct POINT pt; };
int GetMessageA(struct MSG *msg, long long hwnd, unsigned int min, unsigned int max);
int DestroyWindow(long long hwnd);
void PostQuitMessage(int code);
