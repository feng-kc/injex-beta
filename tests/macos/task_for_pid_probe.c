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
