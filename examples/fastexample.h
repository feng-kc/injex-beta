// 手写最小 C 头：供 injex bindgen 实战检验。
// 含 2 个函数 + 1 个结构体 + 2 个 #define 整数常量。
#pragma once
#define SCALE 3
#define MASK 0x0F

struct Pair {
    int x;
    int y;
};

int add_pair(int a, int b);
int sub_pair(int a, int b);
