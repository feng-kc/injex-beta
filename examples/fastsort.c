// fastsort.h 的 C 实现，供 31 号 demo 编译为 fastsort.dll。
// 导出符号通过 clang -Wl,/EXPORT:... 指定。
#include "fastsort.h"

int sort_two(int a, int b, DWORD order, CompareFn cmp) {
    int c = cmp(a, b);
    if (order == SORT_ASC) {
        return (c <= 0) ? a : b; // 升序取较小者
    }
    return (c <= 0) ? b : a;     // 降序取较大者
}
