// Sample only the requested process identities and the selected launchd_sim tree.
// usage 10 --tree 342 --tree browser=234 guest=555 host=444
// CPU = elapsed task ticks / elapsed Mach ticks. One fully occupied core is 100%.
// The guest is already in sim. Do not add them. Tree CPU can miss short-lived
// tasks and work after a task's last observation. Sampled peak is a lower bound.
#include <libproc.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#include <sys/resource.h>
#include <sys/sysctl.h>
#include <limits.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define MIB 1048576.0
#define LIMIT 4096
typedef struct { pid_t pid; uint64_t birth, cpu; } Task;
typedef struct {
    const char *name;
    pid_t pid;
    bool tree, lost;
    int count, first_count, missing, churn;
    uint64_t total_cpu, first, last, peak;
    Task *previous;
} Group;

static int index_of(Task *tasks, int count, pid_t pid) {
    for (int i = 0; i < count; ++i) if (tasks[i].pid == pid) return i;
    return -1;
}

static void sample(Group *g, bool initial) {
    if (g->lost) return;
    Task *tasks = calloc(g->tree ? LIMIT : 1, sizeof(Task));
    if (!tasks) exit(1);
    tasks[0].pid = g->pid;
    int n = 1, valid = 0, common = 0;
    uint64_t bytes = 0;
    for (int i = 0; i < n; ++i) {
        Task *t = &tasks[i];
        struct rusage_info_v2 info;
        if (proc_pid_rusage(t->pid, RUSAGE_INFO_V2, (rusage_info_t *)&info) != 0) {
            if (!i) g->lost = true;
            ++g->missing;
            continue;
        }
        t->birth = info.ri_proc_start_abstime;
        t->cpu = info.ri_user_time + info.ri_system_time;
        ++valid;
        bytes += info.ri_phys_footprint;
        int k = index_of(g->previous, g->count, t->pid);
        if (k >= 0 && g->previous[k].birth == t->birth) {
            ++common;
            if (t->cpu >= g->previous[k].cpu) g->total_cpu += t->cpu - g->previous[k].cpu;
            else ++g->missing;
        } else if (!initial && !i) {
            g->lost = true; // The requested PID has been reused.
            break;
        }
        if (!g->tree) continue;
        pid_t children[LIMIT];
        int count = proc_listchildpids(t->pid, children, sizeof(children));
        if (count < 0 || count >= LIMIT) ++g->missing;
        for (int j = 0; j < count && j < LIMIT; ++j) {
            if (n == LIMIT) { ++g->missing; break; }
            if (children[j] > 0 && index_of(tasks, n, children[j]) < 0)
                tasks[n++].pid = children[j];
        }
    }
    if (initial) { g->first_count = valid; g->first = bytes; }
    else g->churn += g->count + valid - 2 * common;
    if (bytes > g->peak) g->peak = bytes;
    g->last = bytes;
    free(g->previous);
    g->previous = tasks;
    g->count = 0;
    for (int i = 0; i < n; ++i) if (tasks[i].birth) tasks[g->count++] = tasks[i];
}

static int pressure(void) {
    int level = -1;
    size_t size = sizeof(level);
    return sysctlbyname("kern.memorystatus_vm_pressure_level", &level, &size, NULL, 0) ? -1 : level;
}

static void number(double n) {
    if (n >= 0 && isfinite(n)) printf("%.3f", n);
    else printf("null");
}

static host_cpu_load_info_data_t load(void) {
    host_cpu_load_info_data_t result;
    mach_msg_type_number_t n = HOST_CPU_LOAD_INFO_COUNT;
    if (host_statistics(mach_host_self(), HOST_CPU_LOAD_INFO, (host_info_t)&result, &n) != KERN_SUCCESS)
        exit(1);
    return result;
}

int main(int argc, char **argv) {
    char *end;
    if (argc < 2) return 2;
    double duration = strtod(argv[1], &end);
    if (*end || !(duration > 0 && duration <= 3600)) return 2;
    Group groups[32] = {0};
    int count = 0;
    for (int i = 2; i < argc; ++i) {
        if (count >= 32) return 2;
        Group *g = groups + count;
        g->tree = !strcmp(argv[i], "--tree");
        if (g->tree && ++i == argc) return 2;
        char *arg = argv[i], *eq = strchr(arg, '=');
        if (eq) *eq = '\0';
        g->name = g->tree && !eq ? "sim" : arg;
        if (!*g->name || g->name[strspn(g->name, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_")] ||
            !strcmp(g->name, "system") || !strcmp(g->name, "seconds")) return 2;
        for (int j = 0; j < count; ++j) if (!strcmp(groups[j].name, g->name)) return 2;
        long pid = strtol(eq ? eq+1 : arg, &end, 10);
        if (*end || pid <= 0 || pid > INT_MAX) return 2;
        g->pid = (pid_t)pid;
        ++count;
    }

    mach_timebase_info_data_t scale;
    if (mach_timebase_info(&scale) != KERN_SUCCESS) return 1;
    double seconds_per_tick = 1e-9 * scale.numer / scale.denom;
    int before = pressure(), worst = before, after = before;
    host_cpu_load_info_data_t a = load();
    uint64_t start = mach_absolute_time(), elapsed = 0;
    int intervals = (int)ceil(duration);
    for (int i = 0; i <= intervals; ++i) {
        double wait = duration * i / intervals - (mach_absolute_time()-start)*seconds_per_tick;
        if (wait > 0) {
            struct timespec ts = {(time_t)wait, (long)((wait - floor(wait))*1e9)};
            nanosleep(&ts, NULL);
        }
        elapsed = mach_absolute_time() - start;
        for (int j = 0; j < count; ++j) sample(groups+j, !i);
        after = pressure();
        if (after > worst) worst = after;
    }
    host_cpu_load_info_data_t b = load();
    double all = 0, busy = 0;
    for (int k = 0; k < CPU_STATE_MAX; ++k) {
        uint32_t delta = b.cpu_ticks[k] - a.cpu_ticks[k];
        all += delta;
        if (k != CPU_STATE_IDLE) busy += delta;
    }
    uint64_t memory = 0;
    size_t size = sizeof(memory);
    if (sysctlbyname("hw.memsize", &memory, &size, NULL, 0)) return 1;
    printf("{\"seconds\":%.6f,\"system\":{\"cores\":%ld,\"memory_mib\":%.1f,\"cpu_pct\":",
           elapsed*seconds_per_tick, sysconf(_SC_NPROCESSORS_ONLN), memory/MIB);
    number(100*busy/all);
    printf(",\"pressure_start\":"); number(before);
    printf(",\"pressure_end\":"); number(after);
    printf(",\"pressure_peak\":"); number(worst);
    printf("}");
    for (int j = 0; j < count; ++j) {
        Group *g = groups+j;
        printf(",\"%s\":", g->name);
        if (g->lost || !elapsed) printf("null");
        else printf("{\"pid\":%d,\"cpu_pct\":%.3f,\"start_mib\":%.3f,\"end_mib\":%.3f,\"peak_mib\":%.3f,"
                    "\"start_count\":%d,\"end_count\":%d,\"missing\":%d,\"churn\":%d}",
                    g->pid, 100.0*g->total_cpu/elapsed, g->first/MIB, g->last/MIB, g->peak/MIB,
                    g->first_count, g->count, g->missing, g->churn);
        free(g->previous);
    }
    puts("}");
    return 0;
}
