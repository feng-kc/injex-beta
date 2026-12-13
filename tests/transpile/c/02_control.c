/* C L1 转译测试：if / else、while、比较运算。 */
int main() {
    int i = 0;
    while (i < 3) {
        printf("%d\n", i);
        i = i + 1;
    }
    if (i >= 3) {
        printf("done\n");
    } else {
        printf("pending\n");
    }
    return 0;
}
