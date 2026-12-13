/*
 * 一次性可行性探针：macOS CI 上验证 task_for_pid + mach_vm_read_overwrite。
 * 比较三种 spawn 方式，只打印结论，不改变 CI 成败。
 *
 *   clang -O0 -o /tmp/tfp_probe tests/macos/task_for_pid_probe.c
 *   /tmp/tfp_probe
 */

#include <errno.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ptrace.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static void probe_task(const char *label, pid_t pid) {
    mach_port_t task = MACH_PORT_NULL;
    kern_return_t kr = task_for_pid(mach_task_self(), (int)pid, &task);
    printf("%s task_for_pid pid=%d kr=%d (%s)\n", label, pid, kr, mach_error_string(kr));
    if (kr != KERN_SUCCESS) {
        return;
    }

    mach_vm_address_t address = 0;
    mach_vm_size_t size = 0;
    vm_region_basic_info_data_64_t info;
    mach_msg_type_number_t count = VM_REGION_BASIC_INFO_COUNT_64;
    mach_port_t object = MACH_PORT_NULL;
    kr = mach_vm_region(task, &address, &size, VM_REGION_BASIC_INFO_64,
                        (vm_region_info_t)&info, &count, &object);
    printf("%s mach_vm_region kr=%d (%s)\n", label, kr, mach_error_string(kr));
    if (kr != KERN_SUCCESS) {
        return;
    }

    mach_vm_size_t want = size < 16 ? size : 16;
    unsigned char buf[16] = {0};
    mach_vm_size_t out = 0;
    kr = mach_vm_read_overwrite(task, address, want, (mach_vm_address_t)buf, &out);
    printf("%s mach_vm_read_overwrite kr=%d (%s) bytes=%llu\n", label, kr,
           mach_error_string(kr), (unsigned long long)out);

    /* write → readback 端到端：只在 PLAIN 上做一次，避免重复改动目标进程。
       遍历 region 找一个带 VM_PROT_WRITE 的区域，写已知 magic 后读回比对，
       最后恢复原字节，尽量不影响子进程。 */
    if (strcmp(label, "PLAIN") == 0) {
        mach_vm_address_t cur = 0;
        int wrote = 0;
        for (int i = 0; i < 64 && !wrote; ++i) {
            mach_vm_size_t rsize = 0;
            vm_region_basic_info_data_64_t rinfo;
            mach_msg_type_number_t rcount = VM_REGION_BASIC_INFO_COUNT_64;
            mach_port_t robject = MACH_PORT_NULL;
            kern_return_t rkr = mach_vm_region(task, &cur, &rsize, VM_REGION_BASIC_INFO_64,
                                               (vm_region_info_t)&rinfo, &rcount, &robject);
            if (rkr != KERN_SUCCESS) break;
            if ((rinfo.protection & VM_PROT_WRITE) && rsize >= 8) {
                unsigned char magic[8] = {0x49, 0x6e, 0x6a, 0x65, 0x78, 0x52, 0x57, 0x21};
                unsigned char orig[8] = {0};
                mach_vm_size_t rout = 0;
                if (mach_vm_read_overwrite(task, cur, 8, (mach_vm_address_t)orig, &rout) == KERN_SUCCESS
                    && rout == 8
                    && mach_vm_write(task, cur, (vm_offset_t)magic, 8) == KERN_SUCCESS) {
                    unsigned char back[8] = {0};
                    mach_vm_size_t bout = 0;
                    kern_return_t bkr = mach_vm_read_overwrite(task, cur, 8, (mach_vm_address_t)back, &bout);
                    int same = (bkr == KERN_SUCCESS && bout == 8 && memcmp(back, magic, 8) == 0);
                    printf("PLAIN write_readback kr=%d same=%d\n", bkr, same);
                    /* 恢复原字节，避免遗留改动 */
                    mach_vm_write(task, cur, (vm_offset_t)orig, 8);
                    wrote = 1;
                }
            }
            cur += rsize;
        }
        if (!wrote) printf("PLAIN write_readback kr=-1 same=0 (no writable region)\n");
    }
}

static void kill_wait(pid_t pid) {
    kill(pid, SIGKILL);
    int status = 0;
    waitpid(pid, &status, 0);
}

int main(void) {
    char *const argv[] = {"sleep", "30", NULL};

    /* 1) 普通 spawn：子进程与父进程无 trace 关系。 */
    pid_t plain = 0;
    if (posix_spawn(&plain, "/bin/sleep", NULL, NULL, argv, environ) == 0) {
        usleep(100000);
        probe_task("PLAIN", plain);
        kill_wait(plain);
    } else {
        printf("PLAIN posix_spawn failed: %s\n", strerror(errno));
    }

    /* 2) START_SUSPENDED spawn：启动暂停，便于父进程建立关系。 */
    posix_spawnattr_t attr;
    posix_spawnattr_init(&attr);
    short flags = 0;
    posix_spawnattr_getflags(&attr, &flags);
    posix_spawnattr_setflags(&attr, flags | POSIX_SPAWN_START_SUSPENDED);
    pid_t suspended = 0;
    if (posix_spawn(&suspended, "/bin/sleep", NULL, &attr, argv, environ) == 0) {
        probe_task("SUSPENDED", suspended);
        kill_wait(suspended);
    } else {
        printf("SUSPENDED posix_spawn failed: %s\n", strerror(errno));
    }
    posix_spawnattr_destroy(&attr);

    /* 3) 子进程 PT_TRACE_ME：父进程在 exec 时成为 tracer（调试器语义）。 */
    pid_t traced = fork();
    if (traced == 0) {
        ptrace(PT_TRACE_ME, 0, (caddr_t)0, 0);
        execl("/bin/sleep", "sleep", "30", NULL);
        _exit(127);
    }
    int status = 0;
    waitpid(traced, &status, 0); /* exec 时的 SIGTRAP 停止 */
    ptrace(PT_CONTINUE, traced, (caddr_t)1, 0);
    usleep(100000);
    probe_task("TRACED", traced);
    kill_wait(traced);

    return 0;
}
