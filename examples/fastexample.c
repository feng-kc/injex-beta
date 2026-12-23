// fastexample.h 的 C 实现，供 27 号对拍 demo 编译为 fastexample.dll。
// 导出符号通过 clang -Wl,/EXPORT:... 指定，头文件保持最小面。
#include "fastexample.h"

int add_pair(int a, int b) { return a + b; }
int sub_pair(int a, int b) { return a - b; }
