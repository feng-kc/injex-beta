// 手写最小 C 头：供 injex bindgen 扩展验收（typedef + enum + 函数指针 typedef）。
#pragma once
typedef unsigned int u32;
typedef u32 DWORD;

enum SortOrder {
    SORT_ASC = 0,
    SORT_DESC = 1,
};

typedef int (*CompareFn)(int a, int b);

int sort_two(int a, int b, DWORD order, CompareFn cmp);
