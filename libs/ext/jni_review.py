"""从 jni.h 的 bindgen 产物执行手写复核：升级被调用 JNI 槽位为 fn(...) 并追加零构造器。
输入：injex bindgen libs/ext/jni.h 生成的 .ix；输出：libs/ext/jni.ix。
"""
import sys

src = open(sys.argv[1], encoding="utf-8").read()
invoke = {
    "DestroyJavaVM": "fn(*mut JavaVMSlot) -> i32",
    "AttachCurrentThread": "fn(*mut JavaVMSlot, *mut JNIEnvSlot, *mut u8) -> i32",
    "DetachCurrentThread": "fn(*mut JavaVMSlot) -> i32",
    "GetEnv": "fn(*mut JavaVMSlot, *mut JNIEnvSlot, i32) -> i32",
}
native = {
    6: "fn(*mut JNIEnvObject, *const u8) -> i64",   # FindClass
    23: "fn(*mut JNIEnvObject, i64) -> i32",        # DeleteLocalRef (void)
    31: "fn(*mut JNIEnvObject, i64) -> i64",        # GetObjectClass
    33: "fn(*mut JNIEnvObject, i64, *const u8, *const u8) -> i64",  # GetMethodID
    61: "fn(*mut JNIEnvObject, i64, i64, i64) -> i32",  # CallVoidMethod (void, x64 variadic)
    144: "fn(*mut JNIEnvObject, i64, *const u8, *const u8) -> i64",  # GetStaticFieldID
    145: "fn(*mut JNIEnvObject, i64, i64) -> i64",  # GetStaticObjectField
    167: "fn(*mut JNIEnvObject, *const u8) -> i64", # NewStringUTF
}
lines = src.splitlines()
out = []
for l in lines:
    if l.startswith("struct JNIInvokeInterface"):
        for k, v in invoke.items():
            assert f"{k}: i64" in l, k
            l = l.replace(f"{k}: i64", f"{k}: {v}")
    elif l.startswith("struct JNINativeInterface"):
        for idx, ty in native.items():
            assert f"slot{idx}: i64" in l, idx
            l = l.replace(f"slot{idx}: i64", f"slot{idx}: {ty}")
    out.append(l)
out.insert(1, "// 手写复核：JNIInvokeInterface/JNINativeInterface 被调用槽位升级为 fn(...) 签名；槽位偏移依据 D:/Java25/include/jni.h。")

stubs = {
    "DestroyJavaVM": ("fn _jni_stub_destroy(v: *mut JavaVMSlot) -> i32 { return 0; }", "_jni_stub_destroy"),
    "AttachCurrentThread": ("fn _jni_stub_attach(v: *mut JavaVMSlot, e: *mut JNIEnvSlot, a: *mut u8) -> i32 { return 0; }", "_jni_stub_attach"),
    "DetachCurrentThread": ("fn _jni_stub_detach(v: *mut JavaVMSlot) -> i32 { return 0; }", "_jni_stub_detach"),
    "GetEnv": ("fn _jni_stub_getenv(v: *mut JavaVMSlot, e: *mut JNIEnvSlot, ver: i32) -> i32 { return 0; }", "_jni_stub_getenv"),
}
nstubs = {
    6: ("fn _jni_stub_findclass(e: *mut JNIEnvObject, n: *const u8) -> i64 { return 0i64; }", "_jni_stub_findclass"),
    23: ("fn _jni_stub_delref(e: *mut JNIEnvObject, o: i64) -> i32 { return 0; }", "_jni_stub_delref"),
    31: ("fn _jni_stub_getobjcls(e: *mut JNIEnvObject, o: i64) -> i64 { return 0i64; }", "_jni_stub_getobjcls"),
    33: ("fn _jni_stub_getmethodid(e: *mut JNIEnvObject, c: i64, n: *const u8, s: *const u8) -> i64 { return 0i64; }", "_jni_stub_getmethodid"),
    61: ("fn _jni_stub_callvoid(e: *mut JNIEnvObject, o: i64, m: i64, a: i64) -> i32 { return 0; }", "_jni_stub_callvoid"),
    144: ("fn _jni_stub_getsfid(e: *mut JNIEnvObject, c: i64, n: *const u8, s: *const u8) -> i64 { return 0i64; }", "_jni_stub_getsfid"),
    145: ("fn _jni_stub_getsof(e: *mut JNIEnvObject, c: i64, f: i64) -> i64 { return 0i64; }", "_jni_stub_getsof"),
    167: ("fn _jni_stub_newstrutf(e: *mut JNIEnvObject, v: *const u8) -> i64 { return 0i64; }", "_jni_stub_newstrutf"),
}
add = ["// 手写复核：占位 stub 与槽位零构造器（被调用槽位由 JVM 运行时覆写）"]
for _, (d, _) in stubs.items():
    add.append(d)
for _, (d, _) in nstubs.items():
    add.append(d)
inames = ["slot0", "slot1", "slot2", "DestroyJavaVM", "AttachCurrentThread", "DetachCurrentThread", "GetEnv", "AttachCurrentThreadAsDaemon"]
fields = [f"{n}: {stubs[n][1] if n in stubs else '0i64'}" for n in inames]
add.append("fn zero_java_vm() -> JavaVMSlot { return JavaVMSlot { vmobj: JavaVMObject { functions: JNIInvokeInterface { " + ", ".join(fields) + " } } } ; }")
fields = [f"slot{i}: {nstubs[i][1] if i in nstubs else '0i64'}" for i in range(168)]
add.append("fn zero_jni_env() -> JNIEnvSlot { return JNIEnvSlot { envobj: JNIEnvObject { functions: JNINativeInterface { " + ", ".join(fields) + " } } } ; }")
open(sys.argv[2], "w", encoding="utf-8").write("\n".join(out).rstrip() + "\n\n" + "\n".join(add) + "\n")
