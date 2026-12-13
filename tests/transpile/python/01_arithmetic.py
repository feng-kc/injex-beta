# Python L1 转译测试：变量、算术、函数调用。
def add(a: int, b: int) -> int:
    return a + b

def main():
    x = 42
    y = 8
    print(x + y)
    print(add(x, y))
    print(x * y - add(x, y))
