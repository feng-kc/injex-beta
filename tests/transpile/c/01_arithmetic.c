/* C L1 转译测试：变量、算术、函数调用。 */
int add(int a, int b) {
    return a + b;
}

int main() {
    int x = 42;
    int y = 8;
    printf("%d\n", x + y);
    printf("%d\n", add(x, y));
    printf("%d\n", x * y - add(x, y));
    return 0;
}
